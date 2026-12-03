//! `termdenctl remote`: drive termden from a paired phone.
//!
//! The phone and this process both dial out to a tether relay (no open ports,
//! any network) and talk over an end-to-end encrypted `tether_link::Link`:
//! the relay only sees a session code and message sizes. Each message from
//! the phone is one control-socket line from `ALLOWED`; the reply is the
//! control output. Pairing pins the phone's identity key with a single-use
//! token from `remote pair`; anything else is refused in the handshake.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use termden_core::state::state_dir;
use tether_link::relay::{self, Role};
use tether_link::{Client, Endpoint, HostKeys, Identity, SessionInvite, SignedPreKey};

const APP: &str = "termden";
/// rivy-heart, running tether-relay.
const DEFAULT_RELAY: &str = "144.225.242.173:443";
/// What a phone may run. No layout, reload, update, theme or naming commands:
/// the phone drives tiles, it does not rearrange the desktop.
const ALLOWED: &[&str] = &[
    "ping",
    "state",
    "stats",
    "screen",
    "history",
    "send",
    "key",
    "add",
    "close",
    "restart",
    "activate",
    "mail-send",
];
const MAX_FRAME: usize = 1 << 20;
const TOKEN_LIFETIME: u64 = 10 * 60;
/// The relay pings a waiting host every 15 s; silence this long means the link is dead.
const RELAY_SILENCE: Duration = Duration::from_secs(45);

const USAGE: &str = "\
usage: termdenctl remote <command>
  pair             print a QR code for the termden phone app (valid 10 minutes, once)
  serve            connect this PC to the relay and serve paired phones (keep it running)
  devices          list paired phones
  revoke <name>    unpair a phone (also drops its live connection)
  relay [host:port] show or set the relay (default: rivy-heart)";

#[derive(Serialize, Deserialize)]
struct Store {
    relay: String,
    code: String,
    registration_id: u32,
    identity: (String, String),
    prekey: (String, String),
    #[serde(default)]
    devices: Vec<Device>,
    #[serde(default)]
    tokens: Vec<Token>,
}

#[derive(Serialize, Deserialize)]
struct Device {
    name: String,
    key: String,
    added: u64,
}

#[derive(Serialize, Deserialize)]
struct Token {
    token: String,
    expires: u64,
}

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("pair") => pair(),
        Some("serve") => serve(),
        Some("devices") => {
            for d in Store::load()?.devices {
                println!("{}\tpaired {}", d.name, ago(d.added));
            }
            Ok(())
        }
        Some("revoke") => {
            let name = args.get(1).ok_or("usage: remote revoke <name>")?;
            let mut store = Store::load()?;
            let before = store.devices.len();
            store.devices.retain(|d| &d.name != name);
            if store.devices.len() == before {
                return Err(format!("no paired phone named {name}"));
            }
            store.save()
        }
        Some("relay") => {
            let mut store = Store::load()?;
            match args.get(1) {
                Some(addr) if addr.contains(':') => {
                    store.relay = addr.clone();
                    store.save()
                }
                Some(_) => Err("expected host:port".into()),
                None => {
                    println!("{}", store.relay);
                    Ok(())
                }
            }
        }
        _ => Err(USAGE.into()),
    }
}

fn pair() -> Result<(), String> {
    let mut store = Store::load()?;
    let token = hex(&random::<16>());
    let now = now();
    store.tokens.retain(|t| t.expires > now);
    store.tokens.push(Token {
        token: token.clone(),
        expires: now + TOKEN_LIFETIME,
    });
    store.save()?;
    let mut invite = SessionInvite::new(host_name(), store.relay.clone(), store.keys()?.bundle());
    invite.code = store.code.clone();
    let text = format!("{}.{token}", invite.encode());
    let qr = qrcode::QrCode::new(text.as_bytes()).map_err(|e| e.to_string())?;
    let art = qr
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .build();
    println!("{art}\n\nScan this in the termden app, or paste:\n\n{text}\n");
    println!("Valid for 10 minutes, for one phone. `termdenctl remote serve` must be running.");
    Ok(())
}

fn serve() -> Result<(), String> {
    let mut backoff = 1;
    let mut announced = false;
    println!("termden remote: serving paired phones (ctrl-c stops)");
    loop {
        let store = Store::load()?;
        let keys = store.keys()?;
        let mut stream = match relay::dial(&store.relay, Role::Host, &store.code) {
            Ok(stream) => stream,
            Err(e) => {
                eprintln!("relay {}: {e}; retrying in {backoff}s", store.relay);
                std::thread::sleep(Duration::from_secs(backoff));
                backoff = (backoff * 2).min(30);
                continue;
            }
        };
        if !announced {
            announced = true;
            let paired = match store.devices.len() {
                0 => "no phone paired yet: run `termdenctl remote pair` in another terminal".into(),
                n => format!("{n} paired phone(s), see `termdenctl remote devices`"),
            };
            println!("connected to relay {}; waiting for phones ({paired})", store.relay);
        }
        backoff = 1;
        if wait_paired(&mut stream) {
            // Serve this phone on its own thread and dial again for the next one.
            std::thread::spawn(move || session(stream, &keys));
        }
    }
}

/// True once the relay paired a phone; false when the link went quiet or closed.
fn wait_paired(stream: &mut TcpStream) -> bool {
    if stream.set_read_timeout(Some(RELAY_SILENCE)).is_err() {
        return false;
    }
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(1) if byte[0] == relay::PAIRED => return true,
            Ok(1) => {}
            _ => return false,
        }
    }
}

fn session(stream: TcpStream, keys: &HostKeys) {
    let name = host_name();
    let local = Endpoint {
        app: APP,
        name: &name,
        max_frame: MAX_FRAME,
    };
    let admit = |client: &Client| {
        let Ok(mut store) = Store::load() else {
            return false;
        };
        let admitted = store.admit(client, now());
        admitted && store.save().is_ok()
    };
    let (link, client) = match tether_link::accept(stream, keys, local, admit) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("phone refused: {e}");
            return;
        }
    };
    let key = hex(&client.identity_key);
    println!("{} connected", client.name);
    while let Ok(message) = link.recv() {
        // Re-read per message, so `remote revoke` cuts a live phone off.
        if !Store::load().is_ok_and(|s| s.devices.iter().any(|d| d.key == key)) {
            break;
        }
        let line = String::from_utf8_lossy(&message);
        let reply = match check(&line) {
            Ok(()) => crate::request(&line).unwrap_or_else(|e| format!("error: {e}")),
            Err(e) => format!("error: {e}"),
        };
        if link.send(reply.as_bytes()).is_err() {
            break;
        }
    }
    link.shutdown();
    println!("{} disconnected", client.name);
}

/// One control line from `ALLOWED`; a newline would smuggle a second command.
fn check(line: &str) -> Result<(), String> {
    let verb = line.split_whitespace().next().unwrap_or("");
    if line.contains('\n') {
        return Err("one line per message".into());
    }
    if !ALLOWED.contains(&verb) {
        return Err(format!("`{verb}` is not available from a phone"));
    }
    Ok(())
}

impl Store {
    fn path() -> PathBuf {
        state_dir().join("remote.json")
    }

    /// The saved store, or a fresh identity and relay code on first use.
    fn load() -> Result<Self, String> {
        match fs::read_to_string(Self::path()) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|e| format!("{}: {e}", Self::path().display()))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let keys = HostKeys::reusable(Identity::generate());
                let (dh, sign) = keys.identity.secret_bytes();
                let store = Store {
                    relay: DEFAULT_RELAY.into(),
                    // `td-` + 28 hex: the relay allows 32 characters.
                    code: format!("td-{}", hex(&random::<14>())),
                    registration_id: keys.registration_id,
                    identity: (hex(&dh), hex(&sign)),
                    prekey: (
                        hex(&keys.signed_prekey.secret.to_bytes()),
                        hex(&keys.signed_prekey.signature),
                    ),
                    devices: Vec::new(),
                    tokens: Vec::new(),
                };
                // `serve` and `pair` may both get here on first use: the first
                // to link the file wins, the other reads its keys.
                let tmp = store.write_tmp()?;
                let linked = fs::hard_link(&tmp, Self::path());
                let _ = fs::remove_file(&tmp);
                match linked {
                    Ok(()) => Ok(store),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => Self::load(),
                    Err(e) => Err(e.to_string()),
                }
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// shortcut: concurrent saves (two phones pairing in the same instant, or
    /// `pair` during an admit) are last-writer-wins; add a lock file if that bites.
    fn save(&self) -> Result<(), String> {
        let tmp = self.write_tmp()?;
        fs::rename(&tmp, Self::path()).map_err(|e| e.to_string())
    }

    /// Owner-only: it holds this PC's private keys. Per-process name, so
    /// concurrent writers never share a temp file.
    fn write_tmp(&self) -> Result<PathBuf, String> {
        let tmp = Self::path().with_extension(format!("json.{}.tmp", std::process::id()));
        let _ = fs::create_dir_all(state_dir());
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        file.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
        Ok(tmp)
    }

    fn keys(&self) -> Result<HostKeys, String> {
        let bad = || "remote.json: corrupt keys".to_string();
        let identity = Identity::from_secret_bytes(
            unhex(&self.identity.0).ok_or_else(bad)?,
            unhex(&self.identity.1).ok_or_else(bad)?,
        );
        let signed_prekey = SignedPreKey::from_parts(
            1,
            unhex(&self.prekey.0).ok_or_else(bad)?,
            unhex(&self.prekey.1).ok_or_else(bad)?,
        );
        Ok(HostKeys {
            identity,
            signed_prekey,
            one_time_prekey: None,
            registration_id: self.registration_id,
        })
    }

    /// A pinned phone, or a new one presenting a live token (which it uses up).
    fn admit(&mut self, client: &Client, now: u64) -> bool {
        let key = hex(&client.identity_key);
        if self.devices.iter().any(|d| d.key == key) {
            return true;
        }
        self.tokens.retain(|t| t.expires > now);
        let presented = String::from_utf8_lossy(&client.payload);
        let Some(i) = self.tokens.iter().position(|t| t.token == presented) else {
            return false;
        };
        self.tokens.remove(i);
        // Names identify phones for `revoke`, so keep them unique.
        let mut name = client.name.trim().chars().take(40).collect::<String>();
        if name.is_empty() {
            name = "phone".into();
        }
        let base = name.clone();
        for n in 2.. {
            if !self.devices.iter().any(|d| d.name == name) {
                break;
            }
            name = format!("{base}-{n}");
        }
        self.devices.push(Device {
            name,
            key,
            added: now,
        });
        true
    }
}

fn host_name() -> String {
    fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "termden".into())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn ago(then: u64) -> String {
    match now().saturating_sub(then) / 86_400 {
        0 => "today".into(),
        1 => "yesterday".into(),
        days => format!("{days} days ago"),
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("/dev/urandom is readable");
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let bytes: Vec<u8> = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    bytes.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store {
            relay: DEFAULT_RELAY.into(),
            code: "td-test".into(),
            registration_id: 1,
            identity: (String::new(), String::new()),
            prekey: (String::new(), String::new()),
            devices: Vec::new(),
            tokens: vec![Token {
                token: "t1".into(),
                expires: 100,
            }],
        }
    }

    fn client(key: u8, token: &str) -> Client {
        Client {
            name: "Pixel".into(),
            app: APP.into(),
            identity_key: [key; 32],
            signing_key: [0; 32],
            payload: token.as_bytes().to_vec(),
            safety: String::new(),
        }
    }

    #[test]
    fn a_token_pairs_one_phone_once_and_then_the_key_is_enough() {
        let mut s = store();
        assert!(!s.admit(&client(1, "wrong"), 50));
        assert!(s.admit(&client(1, "t1"), 50));
        assert!(s.admit(&client(1, ""), 60), "pinned key needs no token");
        assert!(!s.admit(&client(2, "t1"), 60), "token is used up");
        assert_eq!(s.devices.len(), 1);
    }

    #[test]
    fn expired_tokens_are_refused_and_names_stay_unique() {
        let mut s = store();
        assert!(!s.admit(&client(1, "t1"), 100));
        s.tokens = vec![
            Token {
                token: "a".into(),
                expires: 900,
            },
            Token {
                token: "b".into(),
                expires: 900,
            },
        ];
        assert!(s.admit(&client(1, "a"), 0) && s.admit(&client(2, "b"), 0));
        let names: Vec<_> = s.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Pixel", "Pixel-2"]);
    }

    #[test]
    fn only_allowlisted_single_lines_pass() {
        assert!(check("screen 3").is_ok());
        assert!(check("send 3 hello there").is_ok());
        assert!(check("reload").is_err());
        assert!(check("focus 3").is_err());
        assert!(check("screen 3\nreload").is_err());
        assert!(check("").is_err());
    }

    #[test]
    fn hex_roundtrips() {
        let bytes = random::<32>();
        assert_eq!(unhex::<32>(&hex(&bytes)), Some(bytes));
        assert_eq!(unhex::<32>("zz"), None);
    }
}
