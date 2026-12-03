//! The phone end of `termdenctl remote`: pairs once with a PC by its invite
//! and token, then runs control lines over an end-to-end encrypted tether
//! link through the relay. The UI (`../ui`) only calls `pair`, `call`,
//! `paired` and `forget`.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tether_link::relay::{self, Role};
use tether_link::{Endpoint, Identity, Link, LinkError, SessionInvite};

const APP: &str = "termden";
const MAX_FRAME: usize = 16 << 20;
/// A reply slower than this means the link is dead; the next call redials.
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

/// Kept in the app's private data dir.
#[derive(Serialize, Deserialize)]
struct Pairing {
    invite: String,
    name: String,
    identity: (String, String),
}

#[derive(Default)]
struct Conn(Mutex<Option<Link>>);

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

fn connect(invite: &SessionInvite, identity: &Identity, name: &str, token: &str) -> R<Link> {
    let local = Endpoint { app: APP, name, max_frame: MAX_FRAME };
    let stream = relay::dial(&invite.host_addr, Role::Join, &invite.code).map_err(|e| match e.kind() {
        ErrorKind::ConnectionRefused => "PC offline: run `termdenctl remote serve` on it".to_string(),
        _ => format!("cannot reach the relay: {e}"),
    })?;
    let link = tether_link::join(stream, &invite.bundle, identity, local, token.as_bytes()).map_err(|e| match e {
        LinkError::Refused if token.is_empty() => "this phone is no longer paired".to_string(),
        LinkError::Refused => "pairing refused: the code expired or was already used".to_string(),
        e => e.to_string(),
    })?;
    link.set_read_timeout(Some(REPLY_TIMEOUT)).map_err(|e| e.to_string())?;
    Ok(link)
}

/// Pair with the text from `termdenctl remote pair` (`<invite>.<token>`).
#[tauri::command(async)]
fn pair(app: AppHandle, conn: State<Conn>, text: String, name: String) -> R<Paired> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let (invite_text, token) = text.rsplit_once('.').ok_or("not a termden pairing code")?;
    let invite = SessionInvite::decode(invite_text).map_err(|e| e.to_string())?;
    let name = match name.trim() {
        "" => "phone".to_string(),
        n => n.to_string(),
    };
    let id = Identity::generate();
    let link = connect(&invite, &id, &name, token)?;
    let (dh, sign) = id.secret_bytes();
    let pairing = Pairing { invite: invite_text.into(), name: name.clone(), identity: (hex(&dh), hex(&sign)) };
    fs::write(file(&app)?, serde_json::to_vec(&pairing).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let host = link.remote_name().to_string();
    *conn.0.lock().unwrap() = Some(link);
    Ok(Paired { host, name })
}

#[tauri::command(async)]
fn paired(app: AppHandle) -> R<Option<Paired>> {
    Ok(load(&app)?.and_then(|p| {
        let invite = SessionInvite::decode(&p.invite).ok()?;
        Some(Paired { host: invite.host_name, name: p.name })
    }))
}

#[tauri::command(async)]
fn forget(app: AppHandle, conn: State<Conn>) -> R<()> {
    if let Some(link) = conn.0.lock().unwrap().take() {
        link.shutdown();
    }
    match fs::remove_file(file(&app)?) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Run one control line on the PC and return its output. Calls are serialized
/// on the one link. A link found dead on send is redialed once; a lost reply
/// is not retried, since the PC may already have typed the line.
#[tauri::command(async)]
fn call(app: AppHandle, conn: State<Conn>, line: String) -> R<String> {
    let mut slot = conn.0.lock().unwrap();
    for attempt in 0..2 {
        if slot.is_none() {
            let p = load(&app)?.ok_or("not paired")?;
            let invite = SessionInvite::decode(&p.invite).map_err(|e| e.to_string())?;
            *slot = Some(connect(&invite, &identity(&p)?, &p.name, "")?);
        }
        let link = slot.as_ref().expect("connected above");
        let result = match link.send(line.as_bytes()) {
            Err(e) if attempt == 0 => Err((e, true)),
            Err(e) => Err((e, false)),
            Ok(()) => link.recv().map_err(|e| (e, false)),
        };
        match result {
            Ok(reply) => return Ok(String::from_utf8_lossy(&reply).into_owned()),
            Err((e, retry)) => {
                link.shutdown();
                *slot = None;
                if !retry {
                    return Err(format!("connection lost: {e}"));
                }
            }
        }
    }
    unreachable!("the second attempt returns")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default().manage(Conn::default());
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    builder
        .invoke_handler(tauri::generate_handler![pair, paired, forget, call])
        .run(tauri::generate_context!())
        .expect("error while running termden mobile");
}
