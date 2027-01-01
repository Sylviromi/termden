//! The phone end of `termdenctl remote`, for the Android app (Kotlin, through
//! UniFFI): pairs once with a PC by the code `remote pair` shows, then runs
//! control lines over an end-to-end encrypted tether link through the relay,
//! or straight to the PC while both are on the same local network.
//! Also watches for agent alerts while the app is in the background, and
//! fetches new app builds, which Caddy serves on the relay's host.
//!
//! The pairing code is `TD1:<relay>/<CODE>/<base32(token, fingerprint)>`. The
//! PC sends its public keys first on every connection: on pairing they must
//! match the fingerprint, later the copy pinned then.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tether_link::relay::{self, Role};
use tether_link::{Endpoint, Identity, Link, LinkError, PreKeyBundle};

uniffi::setup_scaffolding!();

const APP: &str = "termden";
const MAX_FRAME: usize = 16 << 20;
/// A reply slower than this gets the link checked (`link_alive`); a dead one
/// is dropped and the next call redials.
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a frame may take to arrive while checking a link.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Long polls (`wait-state`, `conversation ... wait`): the PC holds them 25 s.
const WAIT_TIMEOUT: Duration = Duration::from_secs(40);
/// How long dialing the PC directly may take before the relay is used: on
/// another network the address leads nowhere.
const LAN_TIMEOUT: Duration = Duration::from_secs(1);
/// How often a link through the relay looks for the PC on the local network.
const LAN_EVERY: Duration = Duration::from_secs(30);
/// This build's number (`scripts/android.sh` sets it from the commit count).
const BUILD: &str = env!("TERMDEN_APP_BUILD");

/// Every failure reaches Kotlin as its message.
#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum PhoneError {
    Failed(String),
}

impl std::fmt::Display for PhoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let PhoneError::Failed(message) = self;
        f.write_str(message)
    }
}

impl From<String> for PhoneError {
    fn from(message: String) -> Self {
        PhoneError::Failed(message)
    }
}

impl From<&str> for PhoneError {
    fn from(message: &str) -> Self {
        PhoneError::Failed(message.into())
    }
}

type R<T> = Result<T, PhoneError>;

fn err(e: impl std::fmt::Display) -> PhoneError {
    PhoneError::Failed(e.to_string())
}

#[derive(uniffi::Record)]
pub struct Paired {
    pub host: String,
    pub name: String,
}

/// Bytes read and total (0: unknown) of the APK download in progress.
#[derive(uniffi::Record, Clone, Copy, Default)]
pub struct Progress {
    pub read: u64,
    pub total: u64,
}

/// A newer build on the update server: its number and what changed, for the
/// same header-button-and-popup update flow as the PC.
#[derive(uniffi::Record)]
pub struct UpdateOffer {
    pub build: u64,
    pub notes: String,
}

/// Posts an Android notification; `harness` (0: none) is opened when tapped.
#[uniffi::export(with_foreign)]
pub trait Alerts: Send + Sync {
    fn notify(&self, id: i32, title: String, text: String, harness: u64);
}

/// Kept in the app's private data dir (where and as the earlier Tauri app kept
/// it, so updating over that app keeps the pairing).
#[derive(Serialize, Deserialize)]
struct Pairing {
    relay: String,
    code: String,
    /// The PC's public keys as it sent them when pairing (pinned).
    bundle: String,
    host: String,
    name: String,
    identity: (String, String),
    /// The PC's address on its local network (its `lan`), tried before the
    /// relay.
    #[serde(default)]
    lan: Option<String>,
}

/// How the PC's keys are checked when it sends them.
enum Expect<'a> {
    Fingerprint(&'a [u8]),
    Pinned(&'a str),
}

/// Each request's replies: pieces of a large one (`true`: more follow), then
/// the last.
type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<R<(bool, Vec<u8>)>>>>>;

/// A live link. Requests go out tagged `#<id> <line>` and may overlap; one
/// reader thread hands each tagged reply to the request waiting for it.
struct Live {
    link: Arc<Link>,
    pending: Pending,
    /// Set when the reader stops: the next request dials again.
    dead: Arc<AtomicBool>,
    /// Frames received so far, to tell a slow reply from a dead link.
    heard: Arc<AtomicU64>,
    /// Late replies on this link since the last timely one.
    late: Arc<AtomicU64>,
    /// Straight to the PC on the local network, not through the relay.
    direct: bool,
}

impl Live {
    fn new(link: Link, direct: bool) -> Self {
        // Dead links show up as replies that never come (REPLY_TIMEOUT), not
        // as a quiet reader: the link idles between long polls.
        let _ = link.set_read_timeout(None);
        let live = Live { link: Arc::new(link), pending: Pending::default(), dead: Arc::default(), heard: Arc::default(), late: Arc::default(), direct };
        let (link, pending, dead, heard) = (live.link.clone(), live.pending.clone(), live.dead.clone(), live.heard.clone());
        std::thread::spawn(move || {
            let error = loop {
                let message = match link.recv() {
                    Ok(message) => message,
                    Err(e) => break format!("connection lost: {e}"),
                };
                heard.fetch_add(1, Ordering::Relaxed);
                match untag(&message) {
                    Some((id, more, reply)) => {
                        let mut pending = pending.lock().unwrap();
                        let tx = if more { pending.get(&id).cloned() } else { pending.remove(&id) };
                        if let Some(tx) = tx {
                            let _ = tx.send(Ok((more, reply.to_vec())));
                        }
                    }
                    // A PC without tagged requests refuses the first one as an
                    // unknown verb, untagged.
                    None if message.starts_with(b"error: `#") => {
                        break "termden on the PC is too old for this app: update it".into()
                    }
                    None => {
                        let text = String::from_utf8_lossy(&message);
                        break format!("unexpected reply from the PC: {}", text.chars().take(60).collect::<String>());
                    }
                }
            };
            dead.store(true, Ordering::Relaxed);
            link.shutdown();
            for (_, tx) in pending.lock().unwrap().drain() {
                let _ = tx.send(Err(PhoneError::Failed(error.clone())));
            }
        });
        live
    }
}

/// `#<id> <reply>` as the id and the reply; `#<id>+ <piece>` is a piece of
/// a large reply with more to follow.
fn untag(message: &[u8]) -> Option<(u64, bool, &[u8])> {
    let rest = message.strip_prefix(b"#")?;
    let space = rest.iter().position(|&b| b == b' ')?;
    let (id, more) = match rest[..space].strip_suffix(b"+") {
        Some(id) => (id, true),
        None => (&rest[..space], false),
    };
    Some((std::str::from_utf8(id).ok()?.parse().ok()?, more, &rest[space + 1..]))
}

/// The app's one handle on all of this.
#[derive(uniffi::Object)]
pub struct Phone {
    /// Private data dir: `pairing.json`, `muted.json`.
    dir: PathBuf,
    /// Cache dir: downloaded updates.
    cache: PathBuf,
    live: Mutex<Option<Live>>,
    next: AtomicU64,
    /// Whether the app is on screen; alerts are only posted while it is not.
    visible: AtomicBool,
    /// Harness ids whose status alerts are muted on this phone.
    muted: Mutex<HashSet<u64>>,
    progress: Mutex<Progress>,
    watching: AtomicBool,
    /// Set when the PC has no `lan` (older termden): stop asking.
    no_lan: AtomicBool,
}

#[uniffi::export]
impl Phone {
    #[uniffi::constructor]
    pub fn new(dir: String, cache: String) -> Arc<Self> {
        let dir = PathBuf::from(dir);
        let muted = fs::read(dir.join("muted.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let phone = Arc::new(Phone {
            dir,
            cache: cache.into(),
            live: Mutex::default(),
            next: AtomicU64::new(0),
            visible: AtomicBool::new(true),
            muted: Mutex::new(muted),
            progress: Mutex::default(),
            watching: AtomicBool::new(false),
            no_lan: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&phone);
        std::thread::spawn(move || lan_loop(weak));
        phone
    }

    /// Pair with the code from `termdenctl remote pair` (scanned or pasted).
    pub fn pair(&self, text: String, name: String) -> R<Paired> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let bad = || PhoneError::from("not a termden pairing code");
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
            lan: None,
        };
        fs::create_dir_all(&self.dir).map_err(err)?;
        fs::write(self.dir.join("pairing.json"), serde_json::to_vec(&pairing).map_err(err)?).map_err(err)?;
        *self.live.lock().unwrap() = Some(Live::new(link, false));
        Ok(Paired { host, name })
    }

    pub fn paired(&self) -> R<Option<Paired>> {
        Ok(self.load()?.map(|p| Paired { host: p.host, name: p.name }))
    }

    pub fn forget(&self) -> R<()> {
        if let Some(live) = self.live.lock().unwrap().take() {
            live.link.shutdown();
        }
        match fs::remove_file(self.dir.join("pairing.json")) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(err(e)),
            _ => Ok(()),
        }
    }

    /// Run one control line on the PC and return its output. Control errors
    /// (`error: ...` replies) come back as errors too. Blocks: call it off
    /// the main thread.
    pub fn call(&self, line: String) -> R<String> {
        let reply = String::from_utf8_lossy(&self.request(&line)?).into_owned();
        match reply.strip_prefix("error: ") {
            Some(message) => Err(message.into()),
            None => Ok(reply),
        }
    }

    /// `call` for a reply of raw bytes (`result-bytes`), which the PC sends
    /// behind `bytes `.
    pub fn call_bytes(&self, line: String) -> R<Vec<u8>> {
        let reply = self.request(&line)?;
        if let Some(message) = reply.strip_prefix(b"error: ") {
            return Err(String::from_utf8_lossy(message).into_owned().into());
        }
        reply.strip_prefix(b"bytes ").map(<[u8]>::to_vec).ok_or_else(|| "unexpected reply from the PC".into())
    }

    pub fn set_visible(&self, on: bool) {
        self.visible.store(on, Ordering::Relaxed);
    }

    pub fn muted(&self) -> Vec<u64> {
        self.muted.lock().unwrap().iter().copied().collect()
    }

    pub fn set_muted(&self, harness: u64, value: bool) -> R<()> {
        let mut set = self.muted.lock().unwrap();
        if value {
            set.insert(harness);
        } else {
            set.remove(&harness);
        }
        fs::create_dir_all(&self.dir).map_err(err)?;
        fs::write(self.dir.join("muted.json"), serde_json::to_vec(&*set).map_err(err)?).map_err(err)
    }

    /// The newer build the update server has for this phone, if any.
    pub fn update_available(&self) -> R<Option<UpdateOffer>> {
        Ok(self.offer()?.map(|o| UpdateOffer { build: o.build, notes: o.notes }))
    }

    /// Download the newer build and check it; returns the APK's path for
    /// Android's installer (which only accepts one signed with this app's key).
    pub fn download_update(&self) -> R<String> {
        *self.progress.lock().unwrap() = Progress::default();
        let offer = self.offer()?.ok_or("no newer build on the update server")?;
        let apk = self.fetch("termden.apk", true)?;
        if hex(&Sha256::digest(&apk)) != offer.sha256 {
            return Err("the download is corrupt; try again".into());
        }
        fs::create_dir_all(&self.cache).map_err(err)?;
        let path = self.cache.join("update.apk");
        fs::write(&path, &apk).map_err(err)?;
        Ok(path.to_string_lossy().into_owned())
    }

    pub fn download_progress(&self) -> Progress {
        *self.progress.lock().unwrap()
    }

    /// Start the alert watch (once): every 10 s, compare the agents' statuses
    /// and the user's inbox with the previous look, and post what changed
    /// while the app is not on screen.
    pub fn watch(self: Arc<Self>, alerts: Arc<dyn Alerts>) {
        if self.watching.swap(true, Ordering::Relaxed) {
            return;
        }
        std::thread::spawn(move || self.watch_loop(alerts.as_ref()));
    }
}

impl Phone {
    fn load(&self) -> R<Option<Pairing>> {
        match fs::read_to_string(self.dir.join("pairing.json")) {
            Ok(text) => serde_json::from_str(&text).map(Some).map_err(err),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err(e)),
        }
    }

    /// One request over the link; others may be in flight at the same time.
    /// A link found dead on send is redialed once; a lost reply is not
    /// retried, since the PC may already have typed the line. One late reply
    /// fails only its own request while the link still carries anything, so
    /// one slow answer does not drop the others; replies that keep coming
    /// late redial.
    fn request(&self, line: &str) -> R<Vec<u8>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::channel();
        let (link, pending, heard, late) = {
            let mut slot = self.live.lock().unwrap();
            let mut attempt = 0;
            loop {
                if slot.as_ref().is_none_or(|live| live.dead.load(Ordering::Relaxed)) {
                    let p = self.load()?.ok_or("not paired")?;
                    *slot = Some(match p.lan.as_deref().and_then(|lan| connect_lan(lan, &p).ok()) {
                        Some(link) => Live::new(link, true),
                        None => Live::new(connect(&p.relay, &p.code, Expect::Pinned(&p.bundle), &identity(&p)?, &p.name, "")?.0, false),
                    });
                }
                let live = slot.as_ref().expect("connected above");
                live.pending.lock().unwrap().insert(id, tx.clone());
                match live.link.send(format!("#{id} {line}").as_bytes()) {
                    Ok(()) => break (live.link.clone(), live.pending.clone(), live.heard.clone(), live.late.clone()),
                    Err(e) => {
                        live.pending.lock().unwrap().remove(&id);
                        live.link.shutdown();
                        *slot = None;
                        attempt += 1;
                        if attempt == 2 {
                            return Err(format!("connection lost: {e}").into());
                        }
                    }
                }
            }
        };
        let wait = if line.starts_with("wait-state") || line.ends_with(" wait") { WAIT_TIMEOUT } else { REPLY_TIMEOUT };
        // A large reply may take long in all; the timeout is for silence.
        let mut reply = Vec::new();
        let outcome = loop {
            match rx.recv_timeout(wait) {
                Ok(Ok((true, piece))) => reply.extend(piece),
                Ok(Ok((false, last))) => {
                    reply.extend(last);
                    break Ok(Ok(reply));
                }
                Ok(Err(e)) => break Ok(Err(e)),
                Err(e) => break Err(e),
            }
        };
        match outcome {
            Ok(reply) => {
                late.store(0, Ordering::Relaxed);
                reply
            }
            Err(RecvTimeoutError::Timeout) => {
                pending.lock().unwrap().remove(&id);
                // One late reply is borne; a second before any timely one means
                // the link is stuck, and a fresh one is the cure.
                if late.fetch_add(1, Ordering::Relaxed) == 0 && self.link_alive(&link, &pending, &heard) {
                    return Err("the PC took too long to answer this; try again".into());
                }
                // The reader then fails whatever else was waiting on this link.
                link.shutdown();
                Err("connection lost: the PC did not answer".into())
            }
            Err(RecvTimeoutError::Disconnected) => Err("connection lost".into()),
        }
    }

    /// Whether the link still carries frames: a `ping` goes out, and any frame
    /// arriving within PROBE_TIMEOUT (its answer, or one queued before it)
    /// shows the PC is there.
    fn link_alive(&self, link: &Link, pending: &Pending, heard: &AtomicU64) -> bool {
        let before = heard.load(Ordering::Relaxed);
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, _rx) = mpsc::channel();
        pending.lock().unwrap().insert(id, tx);
        let sent = link.send(format!("#{id} ping").as_bytes()).is_ok();
        let start = std::time::Instant::now();
        let alive = sent
            && loop {
                if heard.load(Ordering::Relaxed) != before {
                    break true;
                }
                if start.elapsed() > PROBE_TIMEOUT {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(100));
            };
        pending.lock().unwrap().remove(&id);
        alive
    }

    /// While the link goes through the relay: learn the PC's local address
    /// and, when it answers there, move to a direct link. Requests already
    /// sent finish on the old link, which closes once long polls are over.
    fn try_direct(&self) {
        let on_relay = self.live.lock().unwrap().as_ref().is_some_and(|l| !l.direct && !l.dead.load(Ordering::Relaxed));
        if !on_relay || self.no_lan.load(Ordering::Relaxed) {
            return;
        }
        let Ok(Some(mut p)) = self.load() else { return };
        let lan = match self.request("lan") {
            Ok(reply) if reply.starts_with(b"error: ") => {
                self.no_lan.store(true, Ordering::Relaxed);
                return;
            }
            Ok(reply) => Some(String::from_utf8_lossy(&reply).trim().to_string()).filter(|a| !a.is_empty()),
            Err(_) => return,
        };
        if p.lan != lan {
            p.lan = lan;
            if let Ok(json) = serde_json::to_vec(&p) {
                let _ = fs::write(self.dir.join("pairing.json"), json);
            }
        }
        let Some(link) = p.lan.as_deref().and_then(|lan| connect_lan(lan, &p).ok()) else { return };
        let old = self.live.lock().unwrap().replace(Live::new(link, true));
        if let Some(old) = old {
            std::thread::spawn(move || {
                std::thread::sleep(WAIT_TIMEOUT);
                old.link.shutdown();
            });
        }
    }

    fn watch_loop(&self, alerts: &dyn Alerts) {
        // Statuses, and the newest inbox message seen (None: the inbox was empty).
        let mut last: Option<(HashMap<u64, String>, Option<serde_json::Value>)> = None;
        let mut posted = 0i32;
        loop {
            std::thread::sleep(Duration::from_secs(10));
            if !matches!(self.load(), Ok(Some(_))) {
                last = None;
                continue;
            }
            let Some(state) = self.request("state").ok().and_then(|r| serde_json::from_slice::<serde_json::Value>(&r).ok()) else {
                continue;
            };
            let inbox = self
                .request("inbox")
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
            let hidden = !self.visible.load(Ordering::Relaxed);
            if let (Some((before, seen)), true) = (&last, hidden) {
                let muted = self.muted.lock().unwrap().clone();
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
                    alerts.notify(id as i32, title, what, id);
                }
                for message in unseen(&inbox, seen.as_ref()) {
                    let from = message["from"].as_str().unwrap_or("An agent");
                    let text = message["text"].as_str().unwrap_or("");
                    posted = posted.wrapping_add(1);
                    alerts.notify(100_000 + posted.rem_euclid(10_000), format!("Message from {from}"), text.into(), 0);
                }
            }
            last = Some((statuses, inbox.last().cloned()));
        }
    }

    fn offer(&self) -> R<Option<Offer>> {
        let newer = |o: &Offer| o.abi == std::env::consts::ARCH && o.build > BUILD.parse().unwrap_or(0);
        Ok(serde_json::from_slice::<Offer>(&self.fetch("build.json", false)?).ok().filter(newer))
    }

    /// GET from the update folder Caddy serves on the relay's host
    /// (`http://<relay host>/termden/`). Plain HTTP: the APK is checked against
    /// `build.json` here and against this app's signing key by Android. A
    /// connect timeout and a per-read timeout bound every phase.
    fn fetch(&self, name: &str, track: bool) -> R<Vec<u8>> {
        use std::io::Write;
        use std::net::ToSocketAddrs;
        let p = self.load()?.ok_or("not paired")?;
        let host = p.relay.rsplit_once(':').map_or(p.relay.as_str(), |(host, _)| host).to_string();
        let addr = (host.as_str(), 80)
            .to_socket_addrs()
            .map_err(|e| format!("could not resolve the update server: {e}"))?
            .next()
            .ok_or("could not resolve the update server")?;
        let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| format!("could not reach the update server: {e}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(20))).map_err(err)?;
        write!(stream, "GET /termden/{name} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").map_err(|e| format!("could not reach the update server: {e}"))?;

        let stalled = |e: std::io::Error| PhoneError::from(format!("update server stopped responding (no data for 20s): {e}"));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        let header_end = loop {
            let n = stream.read(&mut chunk).map_err(stalled)?;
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
            return Err(format!("update server: {status}").into());
        }
        let total: u64 = lines
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")))
            .and_then(|(_, v)| v.trim().parse().ok())
            .unwrap_or(0);
        let mut body = buf.split_off(header_end + 4);
        let report = |read: usize| {
            if track {
                *self.progress.lock().unwrap() = Progress { read: read as u64, total };
            }
        };
        report(body.len());
        while total == 0 || (body.len() as u64) < total {
            let n = stream.read(&mut chunk).map_err(stalled)?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
            report(body.len());
        }
        Ok(body)
    }
}

/// What `scripts/android.sh` uploads beside the APK.
#[derive(Deserialize)]
struct Offer {
    build: u64,
    abi: String,
    sha256: String,
    #[serde(default)]
    notes: String,
}

fn identity(p: &Pairing) -> R<Identity> {
    let key = |s: &str| -> R<[u8; 32]> {
        let bytes: Vec<u8> = (0..s.len())
            .step_by(2)
            .map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
            .collect::<Option<_>>()
            .ok_or("corrupt pairing")?;
        bytes.try_into().map_err(|_| "corrupt pairing".into())
    };
    Ok(Identity::from_secret_bytes(key(&p.identity.0)?, key(&p.identity.1)?))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Dial the PC, check the keys it sends first, then run the handshake.
/// Returns the link and the keys as received.
fn connect(relay_addr: &str, code: &str, expect: Expect, identity: &Identity, name: &str, token: &str) -> R<(Link, String)> {
    let stream = relay::dial(relay_addr, Role::Join, code).map_err(|e| match e.kind() {
        ErrorKind::ConnectionRefused => "PC offline: termden is not running there".to_string(),
        _ => format!("cannot reach the relay: {e}"),
    })?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT)).map_err(err)?;
    handshake(stream, expect, identity, name, token)
}

/// A link straight to the PC at its local address, or an error when it is
/// not there (another network, a firewall) or is not this pairing's PC.
fn connect_lan(addr: &str, p: &Pairing) -> R<Link> {
    let addr: std::net::SocketAddr = addr.parse().map_err(|_| "bad address")?;
    let stream = std::net::TcpStream::connect_timeout(&addr, LAN_TIMEOUT).map_err(err)?;
    stream.set_read_timeout(Some(PROBE_TIMEOUT)).map_err(err)?;
    let _ = stream.set_nodelay(true);
    Ok(handshake(stream, Expect::Pinned(&p.bundle), &identity(p)?, &p.name, "")?.0)
}

/// Every LAN_EVERY, while the phone is around, `try_direct`.
fn lan_loop(phone: Weak<Phone>) {
    loop {
        std::thread::sleep(LAN_EVERY);
        match phone.upgrade() {
            Some(phone) => phone.try_direct(),
            None => return,
        }
    }
}

/// The PC's keys, checked, then the link handshake.
fn handshake(mut stream: std::net::TcpStream, expect: Expect, identity: &Identity, name: &str, token: &str) -> R<(Link, String)> {
    let local = Endpoint { app: APP, name, max_frame: MAX_FRAME };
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
    let parsed: PreKeyBundle = serde_json::from_slice(&bundle).map_err(|_| "PC sent malformed keys")?;
    let link = tether_link::join(stream, &parsed, identity, local, token.as_bytes()).map_err(|e| match e {
        LinkError::Refused if token.is_empty() => "this phone is no longer paired".to_string(),
        LinkError::Refused => "pairing refused: the code expired or was already used".to_string(),
        e => e.to_string(),
    })?;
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

#[cfg(test)]
mod tests {
    #[test]
    fn unbase32_matches_rfc4648() {
        assert_eq!(super::unbase32("MZXW6YTBOI").unwrap(), b"foobar");
        assert_eq!(super::unbase32("mzxw"), None);
    }

    #[test]
    fn untag_splits_id_and_reply() {
        assert_eq!(super::untag(b"#12 pong"), Some((12, false, &b"pong"[..])));
        assert_eq!(super::untag(b"#3 "), Some((3, false, &b""[..])));
        assert_eq!(super::untag(b"#7+ \x89PNG"), Some((7, true, &b"\x89PNG"[..])));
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
