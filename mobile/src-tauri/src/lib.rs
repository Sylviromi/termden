//! The phone end of `termdenctl remote`: pairs once with a PC by the code
//! `remote pair` shows, then runs control lines over an end-to-end encrypted
//! tether link through the relay. The UI (`../ui`) only calls `pair`, `call`,
//! `paired` and `forget`.
//!
//! The pairing code is `TD1:<relay>/<CODE>/<base32(token, fingerprint)>`. The
//! PC sends its public keys first on every connection: on pairing they must
//! match the fingerprint, later the copy pinned then.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::sync::Mutex;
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
    *conn.0.lock().unwrap() = Some(link);
    Ok(Paired { host, name })
}

#[tauri::command(async)]
fn paired(app: AppHandle) -> R<Option<Paired>> {
    Ok(load(&app)?.map(|p| Paired { host: p.host, name: p.name }))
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
            let (link, _) = connect(&p.relay, &p.code, Expect::Pinned(&p.bundle), &identity(&p)?, &p.name, "")?;
            *slot = Some(link);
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

#[cfg(test)]
mod tests {
    #[test]
    fn unbase32_matches_rfc4648() {
        assert_eq!(super::unbase32("MZXW6YTBOI").unwrap(), b"foobar");
        assert_eq!(super::unbase32("mzxw"), None);
    }
}
