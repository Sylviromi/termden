//! The phone end of `termdenctl remote`: pairs once with a PC by the code
//! `remote pair` shows, then runs control lines over an end-to-end encrypted
//! tether link through the relay. The UI (`../ui`) calls `pair`, `call`,
//! `paired`, `forget`, and `update_available` / `update` for new app builds,
//! which Caddy serves on the relay's host.
//!
//! The pairing code is `TD1:<relay>/<CODE>/<base32(token, fingerprint)>`. The
//! PC sends its public keys first on every connection: on pairing they must
//! match the fingerprint, later the copy pinned then.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tether_link::relay::{self, Role};
use sha2::{Digest, Sha256};
use tether_link::{Endpoint, Identity, Link, LinkError, PreKeyBundle};

const APP: &str = "termden";
const MAX_FRAME: usize = 16 << 20;
/// A reply slower than this means the link is dead; the next call redials.
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// Long polls (`wait-state`, `conversation ... wait`): the PC holds them 25 s.
const WAIT_TIMEOUT: Duration = Duration::from_secs(40);

/// Kept in the app's private data dir.
#[derive(Serialize, Deserialize)]
struct Pairing {
    relay: String,
    code: String,
    /// The PC's public keys as it sent them when pairing (pinned).
    bundle: String,
    host: String,
    name: String,
    identity: (String, String),
}

/// How the PC's keys are checked when it sends them.
enum Expect<'a> {
    Fingerprint(&'a [u8]),
    Pinned(&'a str),
}

/// The link to the PC. Requests go out tagged `#<id> <line>` and may overlap;
/// one reader thread hands each tagged reply to the request waiting for it.
#[derive(Default)]
struct Conn {
    live: Mutex<Option<Live>>,
    next: AtomicU64,
}

type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<R<Vec<u8>>>>>>;

struct Live {
    link: Arc<Link>,
    pending: Pending,
    /// Set when the reader stops: the next request dials again.
    dead: Arc<AtomicBool>,
}

impl Live {
    fn new(link: Link) -> Self {
        // Dead links show up as replies that never come (REPLY_TIMEOUT), not
        // as a quiet reader: the link idles between long polls.
        let _ = link.set_read_timeout(None);
        let live = Live { link: Arc::new(link), pending: Pending::default(), dead: Arc::default() };
        let (link, pending, dead) = (live.link.clone(), live.pending.clone(), live.dead.clone());
        std::thread::spawn(move || {
            let error = loop {
                let message = match link.recv() {
                    Ok(message) => message,
                    Err(e) => break format!("connection lost: {e}"),
                };
                match untag(&message) {
                    Some((id, reply)) => {
                        if let Some(tx) = pending.lock().unwrap().remove(&id) {
                            let _ = tx.send(Ok(reply.to_vec()));
                        }
                    }
                    None => break "termden on the PC is too old for this app: update it".into(),
                }
            };
            dead.store(true, Ordering::Relaxed);
            link.shutdown();
            for (_, tx) in pending.lock().unwrap().drain() {
                let _ = tx.send(Err(error.clone()));
            }
        });
        live
    }
}

/// `#<id> <reply>` as the id and the reply.
fn untag(message: &[u8]) -> Option<(u64, &[u8])> {
    let rest = message.strip_prefix(b"#")?;
    let space = rest.iter().position(|&b| b == b' ')?;
    Some((std::str::from_utf8(&rest[..space]).ok()?.parse().ok()?, &rest[space + 1..]))
}

#[derive(Serialize)]
struct Paired {
    host: String,
    name: String,
}

type R<T> = Result<T, String>;

fn file(app: &AppHandle) -> R<PathBuf> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("pairing.json"))
}

fn load(app: &AppHandle) -> R<Option<Pairing>> {
    match fs::read_to_string(file(app)?) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| e.to_string()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn identity(p: &Pairing) -> R<Identity> {
    let key = |s: &str| -> R<[u8; 32]> {
        let bytes: Vec<u8> = (0..s.len())
            .step_by(2)
            .map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
            .collect::<Option<_>>()
            .ok_or("corrupt pairing")?;
        bytes.try_into().map_err(|_| "corrupt pairing".to_string())
    };
    Ok(Identity::from_secret_bytes(key(&p.identity.0)?, key(&p.identity.1)?))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Dial the PC, check the keys it sends first, then run the handshake.
/// Returns the link and the keys as received.
fn connect(relay_addr: &str, code: &str, expect: Expect, identity: &Identity, name: &str, token: &str) -> R<(Link, String)> {
    let local = Endpoint { app: APP, name, max_frame: MAX_FRAME };
    let mut stream = relay::dial(relay_addr, Role::Join, code).map_err(|e| match e.kind() {
        ErrorKind::ConnectionRefused => "PC offline: termden is not running there".to_string(),
        _ => format!("cannot reach the relay: {e}"),
    })?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT)).map_err(|e| e.to_string())?;
    let mut len = [0u8; 4];
    stream.read_exact(&mut len).map_err(|e| format!("PC did not answer: {e}"))?;
    let len = u32::from_be_bytes(len) as usize;
    if len > 4096 {
        return Err("PC sent malformed keys".into());
    }
    let mut bundle = vec![0u8; len];
    stream.read_exact(&mut bundle).map_err(|e| format!("PC did not answer: {e}"))?;
    let trusted = match expect {
        Expect::Fingerprint(fp) => Sha256::digest(&bundle)[..16] == *fp,
        Expect::Pinned(pinned) => bundle == pinned.as_bytes(),
    };
    if !trusted {
        return Err("the PC's keys do not match this pairing; pair again".into());
    }
    let parsed: PreKeyBundle = serde_json::from_slice(&bundle).map_err(|_| "PC sent malformed keys".to_string())?;
    let link = tether_link::join(stream, &parsed, identity, local, token.as_bytes()).map_err(|e| match e {
        LinkError::Refused if token.is_empty() => "this phone is no longer paired".to_string(),
        LinkError::Refused => "pairing refused: the code expired or was already used".to_string(),
        e => e.to_string(),
    })?;
    link.set_read_timeout(Some(REPLY_TIMEOUT)).map_err(|e| e.to_string())?;
    Ok((link, String::from_utf8_lossy(&bundle).into_owned()))
}

/// RFC 4648 base32 without padding.
fn unbase32(text: &str) -> Option<Vec<u8>> {
    let (mut bits, mut acc, mut out) = (0u32, 0u64, Vec::new());
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        acc = (acc << 5) | u64::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Pair with the code from `termdenctl remote pair` (scanned or pasted).
#[tauri::command(async)]
fn pair(app: AppHandle, conn: State<Conn>, text: String, name: String) -> R<Paired> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let bad = || "not a termden pairing code".to_string();
    let rest = text.strip_prefix("TD1:").ok_or_else(bad)?;
    let mut parts = rest.split('/');
    let (Some(relay_addr), Some(code), Some(secret), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(bad());
    };
    let secret = unbase32(secret).filter(|s| s.len() == 32).ok_or_else(bad)?;
    let (token, fingerprint) = secret.split_at(16);
    let code = code.to_lowercase();
    let name = match name.trim() {
        "" => "phone".to_string(),
        n => n.to_string(),
    };
    let id = Identity::generate();
    let (link, bundle) = connect(relay_addr, &code, Expect::Fingerprint(fingerprint), &id, &name, &hex(token))?;
    let (dh, sign) = id.secret_bytes();
    let host = link.remote_name().to_string();
    let pairing = Pairing {
        relay: relay_addr.into(),
        code,
        bundle,
        host: host.clone(),
        name: name.clone(),
        identity: (hex(&dh), hex(&sign)),
    };
    fs::write(file(&app)?, serde_json::to_vec(&pairing).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    *conn.live.lock().unwrap() = Some(Live::new(link));
    Ok(Paired { host, name })
}

#[tauri::command(async)]
fn paired(app: AppHandle) -> R<Option<Paired>> {
    Ok(load(&app)?.map(|p| Paired { host: p.host, name: p.name }))
}

#[tauri::command(async)]
fn forget(app: AppHandle, conn: State<Conn>) -> R<()> {
    if let Some(live) = conn.live.lock().unwrap().take() {
        live.link.shutdown();
    }
    match fs::remove_file(file(&app)?) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Run one control line on the PC and return its output.
#[tauri::command(async)]
fn call(app: AppHandle, conn: State<Conn>, line: String) -> R<String> {
    request(&app, &conn, &line).map(|reply| String::from_utf8_lossy(&reply).into_owned())
}

/// One request over the link; others may be in flight at the same time. A
/// link found dead on send is redialed once; a lost reply is not retried,
/// since the PC may already have typed the line.
fn request(app: &AppHandle, conn: &Conn, line: &str) -> R<Vec<u8>> {
    let id = conn.next.fetch_add(1, Ordering::Relaxed) + 1;
    let (tx, rx) = mpsc::channel();
    let link = {
        let mut slot = conn.live.lock().unwrap();
        let mut attempt = 0;
        loop {
            if slot.as_ref().is_none_or(|live| live.dead.load(Ordering::Relaxed)) {
                let p = load(app)?.ok_or("not paired")?;
                let (link, _) = connect(&p.relay, &p.code, Expect::Pinned(&p.bundle), &identity(&p)?, &p.name, "")?;
                *slot = Some(Live::new(link));
            }
            let live = slot.as_ref().expect("connected above");
            live.pending.lock().unwrap().insert(id, tx.clone());
            match live.link.send(format!("#{id} {line}").as_bytes()) {
                Ok(()) => break live.link.clone(),
                Err(e) => {
                    live.pending.lock().unwrap().remove(&id);
                    live.link.shutdown();
                    *slot = None;
                    attempt += 1;
                    if attempt == 2 {
                        return Err(format!("connection lost: {e}"));
                    }
                }
            }
        }
    };
    let wait = if line.starts_with("wait-state") || line.ends_with(" wait") { WAIT_TIMEOUT } else { REPLY_TIMEOUT };
    match rx.recv_timeout(wait) {
        Ok(reply) => reply,
        Err(RecvTimeoutError::Timeout) => {
            // The reader then fails whatever else was waiting on this link.
            link.shutdown();
            Err("connection lost: the PC did not answer".into())
        }
        Err(RecvTimeoutError::Disconnected) => Err("connection lost".into()),
    }
}

/// This build's number (`scripts/android.sh` sets it from the commit count).
const BUILD: &str = env!("TERMDEN_APP_BUILD");

/// What `scripts/android.sh` uploads beside the APK.
#[derive(Deserialize)]
struct Offer {
    build: u64,
    abi: String,
    sha256: String,
}

/// Bytes read and total (0: unknown) for the APK download in progress, so
/// the UI can show real numbers instead of a static "Downloading..." and
/// tell "still going" from "stuck" apart.
#[derive(Default)]
struct DownloadProgress(Mutex<(u64, u64)>);

#[tauri::command]
fn download_progress(progress: State<DownloadProgress>) -> (u64, u64) {
    *progress.0.lock().unwrap()
}

/// GET from the update folder Caddy serves on the relay's host
/// (`http://<relay host>/termden/`). Plain HTTP: the APK is checked against
/// `build.json` here and against this app's signing key by Android.
///
/// A connect timeout and a short per-read timeout bound every phase: a dead
/// link used to look identical to a slow one for up to 120s with no
/// feedback. `progress`, when given, is updated as the body streams in.
fn fetch(app: &AppHandle, name: &str, progress: Option<&State<DownloadProgress>>) -> R<Vec<u8>> {
    use std::io::Write;
    use std::net::ToSocketAddrs;
    let p = load(app)?.ok_or("not paired")?;
    let host = p.relay.rsplit_once(':').map_or(p.relay.as_str(), |(host, _)| host).to_string();
    let addr = (host.as_str(), 80)
        .to_socket_addrs()
        .map_err(|e| format!("could not resolve the update server: {e}"))?
        .next()
        .ok_or("could not resolve the update server")?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(10))
        .map_err(|e| format!("could not reach the update server: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(20))).map_err(|e| e.to_string())?;
    write!(stream, "GET /termden/{name} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
        .map_err(|e| format!("could not reach the update server: {e}"))?;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let header_end = loop {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("update server stopped responding (no data for 20s): {e}"))?;
        if n == 0 {
            return Err("update server closed the connection before sending a reply".into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let status = lines.next().unwrap_or_default().to_string();
    if !status.starts_with("HTTP/1.1 200") {
        return Err(format!("update server: {status}"));
    }
    let total: u64 = lines
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);

    let mut body = buf.split_off(header_end + 4);
    if let Some(progress) = progress {
        *progress.0.lock().unwrap() = (body.len() as u64, total);
    }
    while total == 0 || (body.len() as u64) < total {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("update server stopped responding (no data for 20s): {e}"))?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
        if let Some(progress) = progress {
            *progress.0.lock().unwrap() = (body.len() as u64, total);
        }
    }
    Ok(body)
}

fn offer(app: &AppHandle) -> R<Option<Offer>> {
    let newer = |o: &Offer| o.abi == std::env::consts::ARCH && o.build > BUILD.parse().unwrap_or(0);
    Ok(serde_json::from_slice::<Offer>(&fetch(app, "build.json", None)?).ok().filter(newer))
}

/// The newer build the update server has for this phone, if any.
#[tauri::command(async)]
fn update_available(app: AppHandle) -> R<Option<u64>> {
    Ok(offer(&app)?.map(|o| o.build))
}

/// Download the newer build, check it, and hand it to Android's installer
/// (which only accepts an APK signed with this app's key).
#[tauri::command(async)]
fn update(app: AppHandle, progress: State<DownloadProgress>) -> R<()> {
    *progress.0.lock().unwrap() = (0, 0);
    let offer = offer(&app)?.ok_or("no newer build on the update server")?;
    let apk = fetch(&app, "termden.apk", Some(&progress))?;
    if hex(&Sha256::digest(&apk)) != offer.sha256 {
        return Err("the download is corrupt; try again".into());
    }
    let path = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("update.apk");
    fs::create_dir_all(path.parent().expect("cache dir has a parent")).map_err(|e| e.to_string())?;
    fs::write(&path, &apk).map_err(|e| e.to_string())?;
    #[cfg(mobile)]
    app.state::<Android>()
        .0
        .run_mobile_plugin::<serde_json::Value>("install", serde_json::json!({ "path": path }))
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Whether the page is on screen; alerts are only posted while it is not.
#[derive(Default)]
struct Visible(std::sync::atomic::AtomicBool);

#[tauri::command]
fn set_visible(visible: State<Visible>, on: bool) {
    visible.0.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Harness ids `watch` skips when posting status alerts (the agent finished,
/// errored or needs input); unrelated to the PC's own mail-kind muting.
#[derive(Default)]
struct Muted(Mutex<std::collections::HashSet<u64>>);

fn muted_file(app: &AppHandle) -> R<PathBuf> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("muted.json"))
}

fn load_muted(app: &AppHandle) -> std::collections::HashSet<u64> {
    muted_file(app)
        .ok()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

#[tauri::command]
fn set_muted(app: AppHandle, muted: State<Muted>, harness: u64, value: bool) -> R<()> {
    let mut set = muted.0.lock().unwrap();
    if value {
        set.insert(harness);
    } else {
        set.remove(&harness);
    }
    fs::write(muted_file(&app)?, serde_json::to_vec(&*set).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

#[tauri::command]
fn muted_list(muted: State<Muted>) -> Vec<u64> {
    muted.0.lock().unwrap().iter().copied().collect()
}

/// The harness of the alert the user tapped (0: none).
#[tauri::command(async)]
fn take_opened(app: AppHandle) -> R<u64> {
    #[cfg(mobile)]
    {
        let opened: serde_json::Value = app
            .state::<Android>()
            .0
            .run_mobile_plugin("takeOpened", serde_json::json!({}))
            .map_err(|e| e.to_string())?;
        return Ok(opened["harness"].as_u64().unwrap_or(0));
    }
    #[cfg(not(mobile))]
    {
        let _ = app;
        Ok(0)
    }
}

/// Agent alerts: every 10 s, compare the agents' statuses and the user's
/// inbox with the previous look, and post what changed while the app is not
/// on screen. TermdenService keeps the app (and this thread) running in the
/// background until it is swiped away.
fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        // Statuses, and the newest inbox message seen (None: the inbox was empty).
        let mut last: Option<(std::collections::HashMap<u64, String>, Option<serde_json::Value>)> = None;
        let mut posted = 0i32;
        loop {
            std::thread::sleep(Duration::from_secs(10));
            if !matches!(load(&app), Ok(Some(_))) {
                last = None;
                continue;
            }
            let conn = app.state::<Conn>();
            let Some(state) = request(&app, &conn, "state").ok().and_then(|r| serde_json::from_slice::<serde_json::Value>(&r).ok()) else {
                continue;
            };
            // Older termden builds have no inbox; then only statuses alert.
            let inbox = request(&app, &conn, "inbox")
                .ok()
                .and_then(|r| serde_json::from_slice::<Vec<serde_json::Value>>(&r).ok())
                .unwrap_or_default();
            let agents: Vec<&serde_json::Value> = state["workspaces"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|ws| ws["harnesses"].as_array().into_iter().flatten())
                .filter(|h| h["kind"] != "shell")
                .collect();
            let statuses = agents.iter().map(|h| (h["id"].as_u64().unwrap_or(0), h["status"].as_str().unwrap_or("").to_string())).collect();
            let hidden = !app.state::<Visible>().0.load(std::sync::atomic::Ordering::Relaxed);
            if let (Some((before, seen)), true) = (&last, hidden) {
                let muted = app.state::<Muted>().0.lock().unwrap().clone();
                for h in &agents {
                    let id = h["id"].as_u64().unwrap_or(0);
                    if muted.contains(&id) {
                        continue;
                    }
                    let name = h["name"].as_str().unwrap_or("An agent");
                    let what = h["agent_title"].as_str().or(h["title"].as_str()).unwrap_or("").to_string();
                    let was = before.get(&id).map(String::as_str);
                    let title = match (was, h["status"].as_str().unwrap_or("")) {
                        (Some(was), now) if was == now => continue,
                        (_, "needs-input") => format!("{name} needs your input"),
                        (_, "error") => format!("{name} stopped with an error"),
                        (Some("working"), "idle") => format!("{name} finished"),
                        _ => continue,
                    };
                    alert(&app, id as i32, &title, &what, id);
                }
                for message in unseen(&inbox, seen.as_ref()) {
                    let from = message["from"].as_str().unwrap_or("An agent");
                    let text = message["text"].as_str().unwrap_or("");
                    posted = posted.wrapping_add(1);
                    alert(&app, 100_000 + posted.rem_euclid(10_000), &format!("Message from {from}"), text, 0);
                }
            }
            last = Some((statuses, inbox.last().cloned()));
        }
    });
}

/// The inbox messages after `seen`, the newest one the last look had. The
/// inbox is a filter over the PC's feed, which keeps only its last 200
/// entries, so its length stops growing once full and cannot tell new
/// messages apart; the last message seen can. If even that was trimmed away,
/// only the newest few are posted.
fn unseen<'a>(inbox: &'a [serde_json::Value], seen: Option<&serde_json::Value>) -> &'a [serde_json::Value] {
    match seen {
        None => inbox,
        Some(seen) => match inbox.iter().rposition(|m| m == seen) {
            Some(i) => &inbox[i + 1..],
            None => &inbox[inbox.len().saturating_sub(3)..],
        },
    }
}

#[cfg_attr(not(mobile), allow(unused_variables))]
fn alert(app: &AppHandle, id: i32, title: &str, text: &str, harness: u64) {
    #[cfg(mobile)]
    let _ = app.state::<Android>().0.run_mobile_plugin::<serde_json::Value>(
        "notify",
        serde_json::json!({ "id": id, "title": title, "text": text, "harness": harness }),
    );
}

/// The app's Kotlin side (TermdenPlugin.kt): the package installer and alerts.
#[cfg(mobile)]
struct Android(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .manage(Conn::default())
        .manage(Visible::default())
        .manage(Muted::default())
        .manage(DownloadProgress::default());
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init()).plugin(
        tauri::plugin::Builder::<tauri::Wry, ()>::new("termden")
            .setup(|app, api| {
                app.manage(Android(api.register_android_plugin("dev.termden.mobile", "TermdenPlugin")?));
                Ok(())
            })
            .build(),
    );
    builder
        .setup(|app| {
            *app.state::<Muted>().0.lock().unwrap() = load_muted(&app.handle());
            watch(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            pair,
            paired,
            forget,
            call,
            update_available,
            update,
            set_visible,
            take_opened,
            set_muted,
            muted_list,
            download_progress
        ])
        .run(tauri::generate_context!())
        .expect("error while running termden mobile");
}

#[cfg(test)]
mod tests {
    #[test]
    fn unbase32_matches_rfc4648() {
        assert_eq!(super::unbase32("MZXW6YTBOI").unwrap(), b"foobar");
        assert_eq!(super::unbase32("mzxw"), None);
    }

    #[test]
    fn untag_splits_id_and_reply() {
        assert_eq!(super::untag(b"#12 pong"), Some((12, &b"pong"[..])));
        assert_eq!(super::untag(b"#3 "), Some((3, &b""[..])));
        assert_eq!(super::untag(b"pong"), None);
    }

    #[test]
    fn unseen_survives_a_full_feed() {
        let m = |t: &str| serde_json::json!({ "text": t });
        // The feed is full: "a" fell off as "d" came in, the length stayed 3.
        assert_eq!(super::unseen(&[m("b"), m("c"), m("d")], Some(&m("c"))), [m("d")]);
        assert_eq!(super::unseen(&[m("b")], None), [m("b")]);
        assert!(super::unseen(&[m("b"), m("c")], Some(&m("c"))).is_empty());
    }
}
