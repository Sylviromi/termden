//! `termdenctl remote`: drive termden from a paired phone.
//!
//! The phone and this process both dial out to a tether relay (no open ports,
//! any network) and talk over an end-to-end encrypted `tether_link::Link`:
//! the relay only sees a session code and message sizes. A phone on the same
//! local network dials this process directly instead (`serve_lan`), with the
//! same handshake, so images and files skip the trip to the relay. Each message from
//! the phone is one control-socket line from `ALLOWED`; the reply is the
//! control output. Pairing pins the phone's identity key with a single-use
//! token from `remote pair`; anything else is refused in the handshake.
//!
//! `serve` runs in the background: `pair` and termden's startup launch it
//! (`start`), and a lock on `remote.lock` keeps it to one per user.

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use termden_core::HarnessKind;
use termden_core::state::state_dir;
use tether_link::relay::{self, Role};
use tether_link::{Client, Endpoint, HostKeys, Identity, SignedPreKey};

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
    "unload",
    "remove-workspace",
    "mail-send",
    "inbox",
    // Served by `answer` itself:
    "conversation",
    "wait-state",
    "prompt",
    "image",
    "models",
    "model",
    "upload",
    "pc-theme",
    "pc-version",
    "pc-update",
    "pc-update-status",
    "results",
    "result-file",
    "result-bytes",
    "share",
    "lan",
];
/// Matches the phone's, so an `upload` line fits.
const MAX_FRAME: usize = 16 << 20;
/// Largest file the phone may attach: base64 of it stays well under MAX_FRAME.
const MAX_UPLOAD: usize = 10 << 20;
/// Where phones on the local network dial this process directly.
const LAN_PORT: u16 = 47319;
/// Whether `serve_lan` listens, so `lan` only offers a port that answers.
static LAN_UP: AtomicBool = AtomicBool::new(false);
const TOKEN_LIFETIME: u64 = 10 * 60;
/// The relay pings a waiting host every 15 s; silence this long means the link is dead.
const RELAY_SILENCE: Duration = Duration::from_secs(45);
/// How long `wait-state` and `conversation ... wait` hold a request with
/// nothing new; well under RELAY_SILENCE, and under the phone's reply timeout.
const LONG_POLL: Duration = Duration::from_secs(25);

const USAGE: &str = "\
usage: termdenctl remote <command>
  pair             QR code for the termden phone app (valid 10 minutes, once);
                   also starts the background server
  status           is the server running, and which phones are paired
  start | stop     start or stop the background server (termden starts it on
                   launch once a phone is paired)
  serve            run the server in the foreground (what `start` launches)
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
        Some("start") => start(),
        Some("stop") => match running() {
            Some(pid) => {
                // SAFETY: plain kill(2) on a pid read from our own lock file.
                unsafe { libc::kill(pid, libc::SIGTERM) };
                println!("stopped the remote server (pid {pid})");
                Ok(())
            }
            None => Err("the remote server is not running".into()),
        },
        Some("status") => {
            let store = Store::load()?;
            match running() {
                Some(pid) => println!("serving on relay {} (pid {pid})", store.relay),
                None => println!("not running: `termdenctl remote start`"),
            }
            for d in &store.devices {
                println!("  {}\tpaired {}", d.name, ago(d.added));
            }
            if store.devices.is_empty() {
                println!("  no phone paired yet: `termdenctl remote pair`");
            }
            Ok(())
        }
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
    let token = random::<16>();
    let now = now();
    store.tokens.retain(|t| t.expires > now);
    store.tokens.push(Token {
        token: hex(&token),
        expires: now + TOKEN_LIFETIME,
    });
    store.save()?;
    let text = pairing_text(&store, &token)?;
    // Low error correction and the alphanumeric mode keep it terminal-sized.
    let qr = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L)
        .map_err(|e| e.to_string())?;
    let art = qr_art(&qr);
    let (cols, rows) = (
        art.lines().map(|l| l.chars().count()).max().unwrap_or(0),
        art.lines().count(),
    );
    match terminal_size() {
        Some((w, h)) if cols > w || rows > h => println!(
            "The QR code needs {cols}x{rows} characters, this terminal is {w}x{h}: enlarge it, or paste the text below."
        ),
        _ => println!("{art}"),
    }
    println!("Scan it in the termden app, or paste:\n\n{text}\n");
    println!("Valid for 10 minutes, for one phone.");
    start()
}

/// Half blocks, light modules drawn so it reads on a dark terminal, with a
/// 2-module border: the spec's 4 only makes the code bigger, phone scanners
/// read 2 fine.
fn qr_art(qr: &qrcode::QrCode) -> String {
    const PAD: usize = 2;
    let (w, colors) = (qr.width(), qr.to_colors());
    let size = w + 2 * PAD;
    // None: outside the code, left as terminal background.
    let light = |x: usize, y: usize| {
        (y < size).then(|| {
            let inside = (PAD..w + PAD).contains(&x) && (PAD..w + PAD).contains(&y);
            !inside || colors[(y - PAD) * w + x - PAD] == qrcode::Color::Light
        })
    };
    let mut art = String::new();
    for y in (0..size).step_by(2) {
        for x in 0..size {
            art.push(
                match (light(x, y) == Some(true), light(x, y + 1) == Some(true)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                },
            );
        }
        art.push('\n');
    }
    art
}

/// The PC's public keys, as sent to the phone before every handshake.
fn bundle_json(store: &Store) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&store.keys()?.bundle()).map_err(|e| e.to_string())
}

/// What the QR holds: `TD1:<relay>/<CODE>/<base32(token, fingerprint)>`, all in
/// the QR alphanumeric set so it encodes small. The keys themselves are not in
/// it: `session` sends them first and the phone checks them against the
/// fingerprint (the first 16 bytes of their SHA-256).
fn pairing_text(store: &Store, token: &[u8; 16]) -> Result<String, String> {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(bundle_json(store)?);
    let mut secret = token.to_vec();
    secret.extend_from_slice(&digest[..16]);
    Ok(format!(
        "TD1:{}/{}/{}",
        store.relay,
        store.code.to_uppercase(),
        base32(&secret)
    ))
}

/// RFC 4648 base32 without padding: uppercase letters and digits only.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    for chunk in bytes.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = u64::from_be_bytes([0, 0, 0, buf[0], buf[1], buf[2], buf[3], buf[4]]);
        for i in 0..(chunk.len() * 8).div_ceil(5) {
            out.push(ALPHABET[(n >> (35 - 5 * i) & 31) as usize] as char);
        }
    }
    out
}

fn terminal_size() -> Option<(usize, usize)> {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ fills a winsize; failure leaves us with None.
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } == 0;
    (ok && size.ws_col > 0).then_some((size.ws_col as usize, size.ws_row as usize))
}

fn lock_path() -> PathBuf {
    state_dir().join("remote.lock")
}

/// Pid of the running server, if its lock is held.
fn running() -> Option<i32> {
    let file = fs::File::open(lock_path()).ok()?;
    // SAFETY: flock on an fd we own; a held lock makes this fail.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        return None;
    }
    fs::read_to_string(lock_path()).ok()?.trim().parse().ok()
}

/// Launch `serve` detached (own session, output to `remote.log`), unless one
/// runs. One running an older build (its binary was replaced since) is
/// replaced, so termden's restart after an update updates it too.
pub fn start() -> Result<(), String> {
    if let Some(pid) = running() {
        let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
        if exe.is_some() && exe == std::env::current_exe().ok() {
            println!("The remote server is running (pid {pid}).");
            return Ok(());
        }
        // SAFETY: plain kill(2) on a pid read from our own lock file.
        unsafe { libc::kill(pid, libc::SIGTERM) };
        for _ in 0..50 {
            if running().is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("Replaced the remote server of an older build (pid {pid}).");
    }
    let _ = fs::create_dir_all(state_dir());
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir().join("remote.log"))
        .map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.args(["remote", "serve"])
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // SAFETY: setsid is async-signal-safe; it detaches from this terminal so
    // closing it does not hang the server up.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map_err(|e| e.to_string())?;
    println!(
        "Started the remote server in the background; it stays up until `termdenctl remote stop`."
    );
    Ok(())
}

fn serve() -> Result<(), String> {
    let _ = fs::create_dir_all(state_dir());
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path())
        .map_err(|e| e.to_string())?;
    // SAFETY: flock on an fd we own, held until this process exits.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        println!("termden remote: already running");
        return Ok(());
    }
    lock.set_len(0)
        .and_then(|()| (&lock).write_all(std::process::id().to_string().as_bytes()))
        .map_err(|e| e.to_string())?;
    std::thread::spawn(serve_lan);
    let mut backoff = 1;
    let mut announced = false;
    println!(
        "{} termden remote: serving paired phones (ctrl-c stops)",
        stamp()
    );
    loop {
        let store = Store::load()?;
        let keys = store.keys()?;
        let mut stream = match relay::dial(&store.relay, Role::Host, &store.code) {
            Ok(stream) => stream,
            Err(e) => {
                eprintln!(
                    "{} relay {}: {e}; retrying in {backoff}s",
                    stamp(),
                    store.relay
                );
                std::thread::sleep(Duration::from_secs(backoff));
                backoff = (backoff * 2).min(30);
                continue;
            }
        };
        if !announced {
            announced = true;
            let paired = match store.devices.len() {
                0 => "no phone paired yet: run `termdenctl remote pair`".into(),
                n => format!("{n} paired phone(s), see `termdenctl remote devices`"),
            };
            println!(
                "connected to relay {}; waiting for phones ({paired})",
                store.relay
            );
        }
        backoff = 1;
        if wait_paired(&mut stream) {
            // Serve this phone on its own thread and dial again for the next one.
            std::thread::spawn(move || session(stream, &keys));
        }
    }
}

/// Phones on the same network dial here instead of through the relay (they
/// learn the address with `lan`); the handshake and admission are the same.
fn serve_lan() {
    let listener = match TcpListener::bind(("0.0.0.0", LAN_PORT)) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("{} direct link off: port {LAN_PORT}: {e}", stamp());
            return;
        }
    };
    LAN_UP.store(true, Ordering::Relaxed);
    for stream in listener.incoming().flatten() {
        // A PC on a public address is reached through the relay alone.
        if !stream.peer_addr().is_ok_and(|a| is_local(a.ip())) {
            continue;
        }
        // A phone that left the network goes quiet without closing.
        if stream.set_read_timeout(Some(RELAY_SILENCE)).is_err() {
            continue;
        }
        let Ok(keys) = Store::load().and_then(|s| s.keys()) else {
            continue;
        };
        std::thread::spawn(move || session(stream, &keys));
    }
}

/// A private, link-local or loopback address.
fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => is_local(IpAddr::V4(v4)),
            // fc00::/7 unique local, fe80::/10 link-local.
            None => {
                ip.is_loopback()
                    || ip.segments()[0] & 0xfe00 == 0xfc00
                    || ip.segments()[0] & 0xffc0 == 0xfe80
            }
        },
    }
}

/// This PC's address and port on its local network for a phone there to
/// dial, or empty when it has none (or `serve_lan` could not listen).
fn lan() -> Result<String, String> {
    // Connecting a UDP socket sends nothing; it picks the outgoing interface.
    let ip = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("8.8.8.8:80").and_then(|()| s.local_addr()))
        .map(|a| a.ip());
    Ok(match ip {
        Ok(ip) if LAN_UP.load(Ordering::Relaxed) && is_local(ip) && !ip.is_loopback() => {
            format!("{ip}:{LAN_PORT}")
        }
        _ => String::new(),
    })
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

fn session(mut stream: TcpStream, keys: &HostKeys) {
    // The phone checks these against its pairing (QR fingerprint, then pinned).
    let bundle = serde_json::to_vec(&keys.bundle()).expect("bundle serializes");
    let sent = stream
        .write_all(&(bundle.len() as u32).to_be_bytes())
        .and_then(|()| stream.write_all(&bundle));
    if sent.is_err() {
        return;
    }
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
            eprintln!("{} phone refused: {e}", stamp());
            return;
        }
    };
    let key = hex(&client.identity_key);
    let link = Arc::new(link);
    println!("{} {} connected", stamp(), client.name);
    while let Ok(message) = link.recv() {
        // Re-read per message, so `remote revoke` cuts a live phone off.
        if !Store::load().is_ok_and(|s| s.devices.iter().any(|d| d.key == key)) {
            break;
        }
        let line = String::from_utf8_lossy(&message).into_owned();
        // `#<id> <line>`: answered on its own thread, the reply tagged the same,
        // so a slow request or a long poll holds up nothing else. The phone
        // waits for each typing reply before sending the next, which keeps
        // typed lines in order. Untagged lines are older apps: one at a time.
        if let Some((id, line)) = line.strip_prefix('#').and_then(|r| r.split_once(' ')) {
            let (link, phone, id, line) = (
                link.clone(),
                client.name.clone(),
                id.to_string(),
                line.to_string(),
            );
            std::thread::spawn(move || {
                let started = Instant::now();
                let reply = answer(&line);
                log_action(&phone, &line, &reply);
                log_slow(&phone, &line, started, reply.len());
                // Only phones that ask `result-bytes` read `#<id>+` pieces.
                let pieces = if verb(&line) == "result-bytes" {
                    reply.chunks(PIECE).collect()
                } else {
                    vec![reply.as_slice()]
                };
                let last = pieces.len().saturating_sub(1);
                let sent = pieces.iter().enumerate().all(|(n, piece)| {
                    let more = if n < last { "+" } else { "" };
                    link.send(&[format!("#{id}{more} ").as_bytes(), piece].concat())
                        .is_ok()
                });
                if !sent {
                    println!("{} {phone}: reply lost ({})", stamp(), verb(&line));
                    link.shutdown();
                }
            });
            continue;
        }
        let reply = answer(&line);
        log_action(&client.name, &line, &reply);
        if link.send(&reply).is_err() {
            println!("{} {}: reply lost ({})", stamp(), client.name, verb(&line));
            break;
        }
    }
    link.shutdown();
    println!("{} {} disconnected", stamp(), client.name);
}

/// Local `HH:MM:SS` for remote.log lines.
fn stamp() -> String {
    // SAFETY: localtime_r only writes the tm we pass it.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

/// A request's verb, the only part of a line safe to log for any request.
fn verb(line: &str) -> &str {
    line.split_whitespace().next().unwrap_or("")
}

/// Requests that took long enough to near the phone's reply timeout (20 s;
/// long polls are meant to wait, up to 25 s, and are left out).
fn log_slow(phone: &str, line: &str, started: Instant, bytes: usize) {
    let took = started.elapsed();
    let long_poll = line.starts_with("wait-state") || line.ends_with(" wait");
    if took > Duration::from_secs(5) && !long_poll {
        println!(
            "{} {phone}: slow {} took {} ms, {} KiB",
            stamp(),
            verb(line),
            took.as_millis(),
            bytes >> 10
        );
    }
}

/// Actions (not the polling) and every error go to `remote.log`. Typed text
/// is logged by length only.
fn log_action(phone: &str, line: &str, reply: &[u8]) {
    const POLLS: [&str; 13] = [
        "ping",
        "pc-version",
        "pc-update-status",
        "state",
        "wait-state",
        "prompt",
        "screen",
        "history",
        "conversation",
        "image",
        "inbox",
        "result-bytes",
        "lan",
    ];
    let reply = String::from_utf8_lossy(reply);
    let mut words = line.split_whitespace();
    let verb = words.next().unwrap_or("");
    if POLLS.contains(&verb) && !reply.starts_with("error: ") {
        return;
    }
    let shown = match verb {
        "send" | "upload" => format!(
            "{verb} {} ({} chars)",
            words.next().unwrap_or("?"),
            line.len()
        ),
        _ => line.chars().take(80).collect(),
    };
    let reply: String = reply
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(120)
        .collect();
    println!("{phone}: {shown} -> {reply}");
}

/// The reply to one phone request. A few are served here, off termden's UI
/// thread and without a round trip through the app; the rest go to the
/// control socket.
fn answer(line: &str) -> Vec<u8> {
    if let Err(e) = check(line) {
        return format!("error: {e}").into_bytes();
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    // Raw bytes behind `bytes `, so a file starting `error: ` is no error.
    if let ["result-bytes", id, i, size] = words.as_slice() {
        return match result_bytes(id, i, size) {
            Ok(bytes) => [b"bytes ".as_slice(), &bytes].concat(),
            Err(e) => format!("error: {e}").into_bytes(),
        };
    }
    if let ["send" | "key" | "upload", h, ..] = words.as_slice() {
        // So the agent hears its user is away from the PC: see `PHONE_NOTE`.
        let _ = crate::request(&format!("phone-input {h}"));
    }
    let local = match words.as_slice() {
        ["screen", h, "ansi"] => Some(capture(h, None)),
        ["history", h, lines, "ansi"] => Some(capture(h, Some(lines))),
        ["conversation", h] => Some(conversation(h, None, None)),
        ["conversation", h, n] => Some(conversation(h, Some(n), None)),
        ["conversation", h, n, etag] => Some(conversation(h, Some(n), Some(etag))),
        ["conversation", h, n, etag, "wait"] => Some(wait_conversation(h, n, etag)),
        ["wait-state", etag] => Some(wait_state(etag)),
        ["prompt", h] => Some(prompt(h)),
        ["image", h, key] => Some(image(h, key)),
        ["models", h] => Some(models(h)),
        ["model", h, choice] => Some(switch_model(h, choice)),
        ["upload", h, name, data] => Some(upload(h, name, data)),
        // Read-only: the phone may follow the PC's theme, never set it.
        ["pc-theme"] => Some(Ok(termden_core::Config::load().theme.0)),
        // The phone compares it with its own release and asks for an update.
        ["stats"] => Some(stats()),
        ["pc-version"] => Some(Ok(env!("CARGO_PKG_VERSION").to_string())),
        // Install and restart into the latest release, for a phone away from
        // the PC; the window does it (see `update remote`).
        ["pc-update"] => Some(crate::request("update remote")),
        ["pc-update-status"] => Some(crate::request("update status")),
        ["results"] => Some(results()),
        ["result-file", id, i] => Some(result_file(id, i, false)),
        ["result-file", id, i, "preview"] => Some(result_file(id, i, true)),
        // `wait` gives the phone its longer reply timeout, for the copy.
        ["share", id, hours, "wait"] => Some(share(id, hours)),
        ["lan"] => Some(lan()),
        _ => None,
    };
    local
        .unwrap_or_else(|| crate::request(line))
        .unwrap_or_else(|e| format!("error: {e}"))
        .into_bytes()
}

/// A pane with its colours (SGR escapes), from tmux: the visible screen, or
/// the last `lines` of scrollback and screen.
fn capture(harness: &str, lines: Option<&str>) -> Result<String, String> {
    let id: u64 = harness.parse().map_err(|_| "harness id expected")?;
    let socket = std::env::var("TERMDEN_TMUX_SOCKET").unwrap_or_else(|_| "termden".into());
    let mut cmd = Command::new("tmux");
    cmd.args([
        "-L",
        &socket,
        "capture-pane",
        "-p",
        "-e",
        "-t",
        &format!("td-{id}"),
    ]);
    if let Some(lines) = lines {
        let lines: u32 = lines.parse().map_err(|_| "line count expected")?;
        cmd.args(["-J", "-S", &format!("-{lines}")]);
    }
    let out = cmd.output().map_err(|e| format!("tmux: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// The agent's conversation as JSON turns (see `termden_core::conversation`),
/// images replaced by keys for `image`, so each crosses the link once. Given
/// the `etag` of the phone's copy (`-` for none), the reply is `same` or the
/// new etag, a newline and the JSON.
fn conversation(harness: &str, limit: Option<&str>, etag: Option<&str>) -> Result<String, String> {
    let mut turns = turns(harness, limit)?;
    for turn in &mut turns {
        for url in &mut turn.images {
            *url = hash(url);
        }
    }
    let json = serde_json::to_string(&turns).map_err(|e| e.to_string())?;
    Ok(match etag {
        None => json,
        Some(old) if old == hash(&json) => "same".into(),
        Some(_) => format!("{}\n{json}", hash(&json)),
    })
}

/// `conversation` once it differs from the phone's copy, or `same` after
/// LONG_POLL. shortcut: re-reads the transcript every second while waiting;
/// watch the file's size and mtime instead if that shows up in the PC's load.
fn wait_conversation(harness: &str, limit: &str, etag: &str) -> Result<String, String> {
    let deadline = Instant::now() + LONG_POLL;
    loop {
        let reply = conversation(harness, Some(limit), Some(etag))?;
        if reply != "same" || Instant::now() >= deadline {
            return Ok(reply);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// What the phone shows of the state (`active`, `workspaces`), once it differs
/// from the phone's copy (`etag`, `-` for none): the new etag, a newline and
/// the JSON; `same` after LONG_POLL. Held on the daemon's `watch` stream, so a
/// change is pushed the moment it happens instead of found by polling.
fn wait_state(etag: &str) -> Result<String, String> {
    let path = termden_core::state::control_socket();
    let mut stream =
        UnixStream::connect(&path).map_err(|e| format!("termden is not running ({e})"))?;
    writeln!(stream, "watch").map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let deadline = Instant::now() + LONG_POLL;
    let mut line = String::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok("same".into());
        }
        reader
            .get_ref()
            .set_read_timeout(Some(left))
            .map_err(|e| e.to_string())?;
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return Err("the termden daemon stopped".into()),
            Ok(_) => {
                let state: serde_json::Value =
                    serde_json::from_str(&line).map_err(|e| e.to_string())?;
                let json = serde_json::json!({ "active": state["active"], "workspaces": state["workspaces"] }).to_string();
                let tag = hash(&json);
                if tag != etag {
                    return Ok(format!("{tag}\n{json}"));
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Ok("same".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// The question or permission prompt waiting on a tile, as JSON
/// `{question, choices: [{label, lines}]}` (`null`: none), each choice with
/// the control lines that pick it (see `termden_core::prompt`).
fn prompt(harness: &str) -> Result<String, String> {
    let (id, _, status) = harness_info(harness)?;
    let screen = crate::request(&format!("screen {id}"))?;
    let found = termden_core::prompt::prompt(id, &screen, status == "needs-input");
    serde_json::to_string(&found).map_err(|e| e.to_string())
}

/// An image of the conversation, as a data URL, by its key.
fn image(harness: &str, key: &str) -> Result<String, String> {
    turns(harness, Some("400"))?
        .into_iter()
        .flat_map(|turn| turn.images)
        .find(|url| hash(url) == key)
        .ok_or_else(|| "image no longer in the conversation".into())
}

/// Save a file the phone attaches (name and bytes base64) in the harness's
/// runtime dir; the reply is its path, which the phone puts in the message
/// for the agent to read.
fn upload(harness: &str, name: &str, data: &str) -> Result<String, String> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let (id, _, _) = harness_info(harness)?;
    let name = b64.decode(name).map_err(|_| "bad file name")?;
    let name = String::from_utf8_lossy(&name);
    // The base name only, so the phone can't write outside `uploads`.
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let name = if name.is_empty() || name.starts_with('.') {
        "attachment"
    } else {
        name
    };
    if data.len() > MAX_UPLOAD / 3 * 4 + 4 {
        return Err(format!("file over {} MiB", MAX_UPLOAD >> 20));
    }
    let bytes = b64.decode(data).map_err(|_| "bad file data")?;
    let dir = termden_core::state::runtime_dir().join(format!("harness/{id}/uploads"));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Never overwrite an earlier attachment of the same name.
    let mut path = dir.join(name);
    for n in 2.. {
        if !path.exists() {
            break;
        }
        path = dir.join(format!("{n}-{name}"));
    }
    fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

/// The window's stats pane data; with the window closed (termden running as
/// a background service), at least the plan limits, worked out here.
fn stats() -> Result<String, String> {
    let reply = crate::request("stats")?;
    if !reply.starts_with("error: the termden window is not open") {
        return Ok(reply);
    }
    let state: serde_json::Value =
        serde_json::from_str(&crate::request("state")?).map_err(|e| e.to_string())?;
    let harnesses: Vec<(u32, String)> = state["workspaces"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|ws| ws["harnesses"].as_array().into_iter().flatten())
        .filter_map(|h| Some((h["id"].as_u64()? as u32, h["kind"].as_str()?.to_string())))
        .collect();
    let json = |name: &str, limits: &[termden_core::stats::Limit], note: Option<String>| {
        serde_json::json!({
            "name": name,
            "note": note,
            "limits": limits.iter().map(|l| serde_json::json!({
                "label": l.label, "used_percent": l.used_percent, "resets_at": l.resets_at,
            })).collect::<Vec<_>>(),
        })
    };
    let mut plans = Vec::new();
    // Claude's limits: the newest status line of any Claude tile, as the window does.
    let claude = harnesses
        .iter()
        .filter(|(_, kind)| kind == "claude-code")
        .filter_map(|(id, _)| termden_core::stats::claude_status(termden_core::HarnessId::new(*id)))
        .filter(|status| !status.limits.is_empty())
        .max_by_key(|status| status.at);
    if let Some(status) = claude {
        plans.push(json("Claude", &status.limits, None));
    }
    if harnesses.iter().any(|(_, kind)| kind == "open-code")
        || termden_core::stats::opencode_go_signed_in()
    {
        match go_limits_cached() {
            Ok(limits) => plans.push(json("opencode Go", &limits, None)),
            Err(note) => plans.push(json("opencode Go", &[], Some(note))),
        }
    }
    Ok(
        serde_json::json!({ "mode": "live", "open": false, "plans": plans, "workspaces": [] })
            .to_string(),
    )
}

/// `opencode_go_limits` starts a process and may hit the network: once a minute.
fn go_limits_cached() -> Result<Vec<termden_core::stats::Limit>, String> {
    type Limits = Result<Vec<termden_core::stats::Limit>, String>;
    // (when the last read started, its answer): the phone gets the last
    // answer at once and a stale one is read again in the background, since
    // the read may take longer than the phone waits for `stats`.
    static CACHE: std::sync::Mutex<(Option<Instant>, Option<Limits>)> =
        std::sync::Mutex::new((None, None));
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache
        .0
        .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
    {
        cache.0 = Some(Instant::now());
        std::thread::spawn(|| {
            let limits = termden_core::stats::opencode_go_limits();
            CACHE.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(limits);
        });
    }
    cache
        .1
        .clone()
        .unwrap_or_else(|| Err("reading the opencode Go limits".into()))
}

/// Result sets agents showed the user, newest first, from the engine's
/// state: `[{id, from, title, description, time, items: [{caption,
/// description, name, kind}]}]`.
fn results() -> Result<String, String> {
    let sets: Vec<serde_json::Value> = showcases()?
        .iter()
        .rev()
        .map(|s| {
            let items: Vec<_> = s
                .items
                .iter()
                .map(|item| {
                    serde_json::json!({
                        "caption": item.caption,
                        "description": item.description,
                        "name": file_name(&item.path),
                        "kind": media_kind(&item.path),
                    })
                })
                .collect();
            serde_json::json!({
                "id": s.id,
                "from": s.from_name,
                "title": s.title,
                "description": s.description,
                "time": s.time,
                "items": items,
            })
        })
        .collect();
    serde_json::to_string(&sets).map_err(|e| e.to_string())
}

fn showcases() -> Result<Vec<termden_core::Showcase>, String> {
    let state: termden_core::AppState =
        serde_json::from_str(&crate::request("snapshot")?).map_err(|e| e.to_string())?;
    Ok(state.showcases)
}

fn showcase(id: &str) -> Result<termden_core::Showcase, String> {
    let id: u64 = id.parse().map_err(|_| "bad result id")?;
    showcases()?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| "that result set is gone".into())
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What the phone and the share page can show a file as.
fn media_kind(path: &std::path::Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => "image",
        "mp4" | "m4v" | "webm" | "mov" => "video",
        "mp3" | "ogg" | "oga" | "wav" | "m4a" | "flac" => "audio",
        _ => "file",
    }
}

/// Longest side of an image preview: sharp on a phone, a few hundred KiB.
const PREVIEW_PX: u32 = 1600;
/// Longest side of a thumbnail in the phone's list of sets, some 30 KiB.
const THUMB_PX: u32 = 480;
/// Largest piece a `result-bytes` reply goes out in, so other replies on the
/// link (typing, polls) pass between the pieces of a large file.
const PIECE: usize = 64 << 10;

/// A large image shrunk to `px` (JPEG, or PNG if it has transparency),
/// or None when that would not make it smaller. An alpha channel with every
/// pixel opaque (most screenshots and renders) is not transparency: as PNG
/// those previews came out about 9 times larger.
fn shrink(bytes: &[u8], px: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > px {
        img.thumbnail(px, px)
    } else {
        img
    };
    let mut out = Vec::new();
    if img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p[3] < 255) {
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .ok()?;
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
            .encode_image(&img.to_rgb8())
            .ok()?;
    }
    (out.len() < bytes.len()).then_some(out)
}

/// One file of a result set, base64, for phones before `result-bytes`.
fn result_file(id: &str, index: &str, preview: bool) -> Result<String, String> {
    use base64::Engine;
    let size = if preview { "preview" } else { "full" };
    Ok(base64::engine::general_purpose::STANDARD.encode(result_bytes(id, index, size)?))
}

/// One file of a result set as it is, or (`thumb`, `preview`) a large image
/// shrunk so the link carries it in a moment.
fn result_bytes(id: &str, index: &str, size: &str) -> Result<Vec<u8>, String> {
    let px = match size {
        "thumb" => Some(THUMB_PX),
        "preview" => Some(PREVIEW_PX),
        "full" => None,
        _ => return Err("size is thumb, preview or full".into()),
    };
    let set = showcase(id)?;
    let item = index
        .parse::<usize>()
        .ok()
        .and_then(|i| set.items.get(i))
        .ok_or("no such file in the set")?;
    let size = fs::metadata(&item.path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "the file is no longer on the PC".to_string(),
            _ => e.to_string(),
        })?
        .len() as usize;
    if size > MAX_UPLOAD {
        return Err(format!(
            "file over {} MiB: share it instead",
            MAX_UPLOAD >> 20
        ));
    }
    let bytes = fs::read(&item.path).map_err(|e| e.to_string())?;
    Ok(match px {
        Some(px) if media_kind(&item.path) == "image" => shrink(&bytes, px).unwrap_or(bytes),
        _ => bytes,
    })
}

/// The share server's upload endpoint (scripts/share-server).
const SHARE_UPLOAD: &str = "https://share.rivynaut.com/upload";
/// Largest set a link may carry: under Cloudflare's 100 MB request limit, and
/// the upload must finish within the phone's 40 s reply timeout.
const MAX_SHARE: u64 = 90 << 20;

/// Upload a result set to the share server, signed with this PC's relay
/// identity, as a static page under a random path that the server deletes
/// after `hours`. The reply is its link.
fn share(id: &str, hours: &str) -> Result<String, String> {
    use sha2::Digest;
    use std::io::{Read, Write};
    let hours: u64 = match hours.parse() {
        Ok(h @ (1 | 24 | 168)) => h,
        _ => return Err("a link lasts 1, 24 or 168 hours".into()),
    };
    let set = showcase(id)?;
    // Files deleted since the agent showed them are left out.
    let mut shared = Vec::new();
    let mut files = Vec::new();
    for (i, item) in set.items.iter().enumerate() {
        let meta = match fs::metadata(&item.path) {
            Ok(meta) if meta.is_file() => meta,
            _ => continue,
        };
        let ext = item
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin");
        let name = format!("{i}.{}", ext.to_lowercase());
        files.push((name.clone(), meta.len()));
        shared.push((item, name));
    }
    if shared.is_empty() {
        return Err("none of its files are on the PC anymore".into());
    }
    let page = share_page(&set, &shared, hours);
    files.push(("index.html".into(), page.len() as u64));
    if files.iter().map(|(_, size)| size).sum::<u64>() > MAX_SHARE {
        return Err(format!("set over {} MiB", MAX_SHARE >> 20));
    }
    let identity = Store::load()?.keys()?.identity;
    let body = std::env::temp_dir().join(format!("termden-share-{}", hex(&random::<16>())));
    let sent = (|| {
        let mut out = fs::File::create(&body).map_err(|e| e.to_string())?;
        let manifest = serde_json::to_string(&files).map_err(|e| e.to_string())?;
        writeln!(out, "{manifest}").map_err(|e| e.to_string())?;
        for ((item, _), (_, size)) in shared.iter().zip(&files) {
            let copied = fs::File::open(&item.path)
                .and_then(|f| std::io::copy(&mut f.take(*size), &mut out))
                .map_err(|e| format!("{}: {e}", item.path.display()))?;
            if copied != *size {
                return Err(format!("{} changed while sharing", item.path.display()));
            }
        }
        out.write_all(page.as_bytes()).map_err(|e| e.to_string())?;
        drop(out);
        let mut sha = sha2::Sha256::new();
        std::io::copy(
            &mut fs::File::open(&body).map_err(|e| e.to_string())?,
            &mut sha,
        )
        .map_err(|e| e.to_string())?;
        let time = now();
        let sig = identity
            .sign(format!("termden-share\n{hours}\n{time}\n{}", hex(&sha.finalize())).as_bytes());
        let out = Command::new("curl")
            .args([
                "-sS",
                "--fail-with-body",
                "--max-time",
                "38",
                "--connect-timeout",
                "10",
            ])
            .args(["-H", "Content-Type: application/octet-stream"])
            .args([
                "-H",
                &format!("X-Termden-Key: {}", hex(&identity.signing_public())),
            ])
            .args(["-H", &format!("X-Termden-Time: {time}")])
            .args(["-H", &format!("X-Termden-Sig: {}", hex(&sig))])
            .arg("--data-binary")
            .arg(format!("@{}", body.display()))
            .arg(format!("{SHARE_UPLOAD}?hours={hours}"))
            .output()
            .map_err(|e| format!("curl: {e}"))?;
        let reply = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && reply.starts_with("https://") {
            Ok(reply)
        } else if !reply.is_empty() {
            // A proxy in front may answer with a whole HTML page.
            let first: String = reply
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(200)
                .collect();
            Err(format!("share server: {first}"))
        } else {
            Err(format!(
                "could not reach the share server: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    })();
    let _ = fs::remove_file(&body);
    sent
}

/// Material Symbols "download", inline so the page needs nothing else.
const DOWNLOAD_ICON: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M5 20h14v-2H5v2zM19 9h-4V3H9v6H5l7 7 7-7z\"/></svg>";

/// The shared set as one static page: images, videos and audio inline, and
/// a download button for every file.
fn share_page(
    set: &termden_core::Showcase,
    items: &[(&termden_core::ShowItem, String)],
    hours: u64,
) -> String {
    let esc = |t: &str| {
        t.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let mut body = String::new();
    for (item, name) in items {
        let media = match media_kind(&item.path) {
            "image" => format!(
                "<a href=\"{name}\"><img src=\"{name}\" alt=\"{}\"></a>",
                esc(&item.caption)
            ),
            "video" => {
                format!("<video src=\"{name}\" controls playsinline preload=\"metadata\"></video>")
            }
            "audio" => format!("<audio src=\"{name}\" controls></audio>"),
            // A plain file is only its caption and the download button.
            _ => String::new(),
        };
        let caption = if item.caption.is_empty() {
            file_name(&item.path)
        } else {
            item.caption.clone()
        };
        body.push_str(&format!(
            "<figure>{media}<figcaption><div><b>{}</b>{}</div>\
             <a class=\"dl\" href=\"{name}\" download=\"{}\">{DOWNLOAD_ICON}Download</a></figcaption></figure>\n",
            esc(&caption),
            if item.description.is_empty() {
                String::new()
            } else {
                format!("<span>{}</span>", esc(&item.description))
            },
            esc(&file_name(&item.path)),
        ));
    }
    let lasts = match hours {
        1 => "1 hour",
        24 => "1 day",
        _ => "1 week",
    };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<meta name=\"robots\" content=\"noindex\"><title>{title}</title><style>\
body{{margin:0;background:#11111b;color:#cdd6f4;font:15px/1.5 system-ui,sans-serif}}main{{max-width:880px;margin:0 auto;padding:24px 16px 48px}}\
h1{{font-size:22px;margin:0 0 4px}}.meta{{color:#a6adc8;font-size:13px;margin-bottom:16px}}p{{color:#bac2de}}\
figure{{margin:0 0 20px;background:#1e1e2e;border-radius:16px;overflow:hidden}}img,video{{display:block;width:100%;height:auto;background:#181825}}audio{{width:100%;padding:12px;box-sizing:border-box}}\
figcaption{{padding:10px 14px 12px;display:flex;align-items:center;gap:12px}}figcaption div{{flex:1;min-width:0;overflow-wrap:anywhere}}figcaption span{{display:block;color:#a6adc8;font-size:13px}}\
.dl{{flex:none;display:inline-flex;align-items:center;gap:6px;padding:7px 12px;border:1px solid #45475a;border-radius:10px;color:#89b4fa;text-decoration:none;font-size:14px}}.dl:hover{{background:#313244}}.dl svg{{width:18px;height:18px;fill:currentColor}}\
</style></head><body><main><h1>{title}</h1><div class=\"meta\">Shared by {from} from termden, link lasts {lasts}</div>{desc}{body}</main></body></html>\n",
        title = esc(&set.title),
        from = esc(&set.from_name),
        desc = if set.description.is_empty() {
            String::new()
        } else {
            format!("<p>{}</p>", esc(&set.description))
        },
    )
}

fn hash(text: &str) -> String {
    use std::hash::{Hash, Hasher};
    // DefaultHasher::new() has fixed keys, so keys survive a `remote` restart.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// A harness's id, kind and status, from the daemon's state.
fn harness_info(harness: &str) -> Result<(u32, HarnessKind, String), String> {
    let id: u32 = harness.parse().map_err(|_| "harness id expected")?;
    let state: serde_json::Value =
        serde_json::from_str(&crate::request("state")?).map_err(|e| e.to_string())?;
    let h = state["workspaces"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|ws| ws["harnesses"].as_array().into_iter().flatten())
        .find(|h| h["id"] == id)
        .ok_or("unknown harness")?;
    let kind = serde_json::from_value(h["kind"].clone()).map_err(|e| e.to_string())?;
    Ok((id, kind, h["status"].as_str().unwrap_or("").to_string()))
}

const CLAUDE_MODELS: [(&str, &str); 3] =
    [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];

fn opencode_cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
}

fn opencode_catalogue() -> Option<serde_json::Value> {
    let text = fs::read_to_string(opencode_cache_dir()?.join("opencode/models.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// opencode's model catalogue (models.dev, cached by opencode): the display
/// names its model picker filters on, for `provider/model`.
fn opencode_names(model: &str) -> Option<(String, String)> {
    let (provider, id) = model.split_once('/')?;
    let catalogue = opencode_catalogue()?;
    let provider = &catalogue[provider];
    Some((
        provider["models"][id]["name"].as_str()?.to_string(),
        provider["name"].as_str()?.to_string(),
    ))
}

/// Providers opencode actually has credentials for, from its own
/// `auth.json`, so the phone offers models it can really switch to.
fn opencode_providers() -> Vec<String> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let Some(data) = data else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(data.join("opencode/auth.json")) else {
        return Vec::new();
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.as_object().map(|o| o.keys().cloned().collect()))
        .unwrap_or_default()
}

/// Every model of every authenticated provider, from the cached catalogue:
/// the real list its own `/models` picker offers, not just what was used
/// before.
fn opencode_available(providers: &[String]) -> Vec<serde_json::Value> {
    let Some(catalogue) = opencode_catalogue() else {
        return Vec::new();
    };
    let mut options = Vec::new();
    for provider_id in providers {
        let provider = &catalogue[provider_id];
        let Some(name) = provider["name"].as_str() else {
            continue;
        };
        let Some(models) = provider["models"].as_object() else {
            continue;
        };
        for (model_id, model) in models {
            let Some(label) = model["name"].as_str() else {
                continue;
            };
            options.push(serde_json::json!({
                "id": format!("{provider_id}/{model_id}"),
                "label": label,
                "detail": name,
            }));
        }
    }
    options.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    options
}

/// The model a tile runs and the ones it can switch to, as JSON
/// `{current, options: [{id, label, detail}]}`.
fn models(harness: &str) -> Result<String, String> {
    let (id, kind, _) = harness_info(harness)?;
    let (current, options) = match kind {
        HarnessKind::ClaudeCode => {
            let status =
                termden_core::state::runtime_dir().join(format!("harness/{id}/status.json"));
            let current = fs::read_to_string(status)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .and_then(|s| s["model"]["display_name"].as_str().map(str::to_string));
            let options: Vec<_> = CLAUDE_MODELS
                .iter()
                .map(|(id, label)| serde_json::json!({ "id": id, "label": label }))
                .collect();
            (current, options)
        }
        HarnessKind::OpenCode => {
            let (current, recent) =
                termden_core::conversation::opencode_models(termden_core::HarnessId::new(id), 8);
            let current = current.map(|m| opencode_names(&m).map_or(m, |(name, _)| name));
            let options = opencode_available(&opencode_providers());
            // No auth.json or an unreadable catalogue: fall back to the
            // models actually used before, better than an empty list.
            let options = if options.is_empty() {
                recent
                    .iter()
                    .filter_map(|model| {
                        let (name, provider) = opencode_names(model)?;
                        Some(serde_json::json!({ "id": model, "label": name, "detail": provider }))
                    })
                    .collect()
            } else {
                options
            };
            (current, options)
        }
        _ => return Err("only Claude and opencode tiles have a model".into()),
    };
    Ok(serde_json::json!({ "current": current, "options": options }).to_string())
}

/// Switch a tile's model by typing what a user would: `/model <alias>` in
/// Claude; in opencode, its model picker, filtered to the one entry.
/// shortcut: opencode's picker filter is fuzzy; name plus provider picked the
/// right entry in testing. Use an opencode API for this if one appears.
fn switch_model(harness: &str, choice: &str) -> Result<String, String> {
    let (id, kind, status) = harness_info(harness)?;
    if status == "working" {
        return Err("the agent is working; switch when it is idle".into());
    }
    let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
    match kind {
        HarnessKind::ClaudeCode => {
            if !CLAUDE_MODELS.iter().any(|(alias, _)| *alias == choice) {
                return Err(format!("unknown model {choice}"));
            }
            crate::request(&format!("send {id} /model {choice}"))?;
            pause(200);
            crate::request(&format!("key {id} enter"))?;
        }
        HarnessKind::OpenCode => {
            let (name, provider) = opencode_names(choice).ok_or("unknown model")?;
            crate::request(&format!("send {id} /models"))?;
            pause(200);
            crate::request(&format!("key {id} enter"))?;
            pause(1500);
            crate::request(&format!("send {id} {name} {provider}"))?;
            pause(1000);
            crate::request(&format!("key {id} enter"))?;
        }
        _ => return Err("only Claude and opencode tiles have a model".into()),
    }
    Ok("ok".into())
}

fn turns(
    harness: &str,
    limit: Option<&str>,
) -> Result<Vec<termden_core::conversation::Turn>, String> {
    let (id, kind, _) = harness_info(harness)?;
    let limit = limit.and_then(|n| n.parse().ok()).unwrap_or(80);
    Ok(termden_core::conversation::conversation(
        termden_core::HarnessId::new(id),
        kind,
        limit,
    ))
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
    fn base32_matches_rfc4648() {
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(b"f"), "MY");
    }

    #[test]
    fn pairing_qr_is_alphanumeric_and_small() {
        let keys = HostKeys::reusable(Identity::generate());
        let (dh, sign) = keys.identity.secret_bytes();
        let mut s = store();
        s.code = format!("td-{}", hex(&[0xab; 14]));
        s.identity = (hex(&dh), hex(&sign));
        s.prekey = (
            hex(&keys.signed_prekey.secret.to_bytes()),
            hex(&keys.signed_prekey.signature),
        );
        let text = pairing_text(&s, &[7; 16]).unwrap();
        assert!(
            text.chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase() || ":/.-".contains(c)),
            "{text}"
        );
        let qr = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L)
            .unwrap();
        assert!(qr.width() <= 37, "QR is {} modules wide", qr.width());
    }

    #[test]
    fn share_page_escapes_and_picks_tags() {
        let set = termden_core::Showcase {
            id: 1,
            from: termden_core::HarnessId::new(1),
            from_name: "Juno".into(),
            title: "<b>A & B</b>".into(),
            description: String::new(),
            time: "15:00".into(),
            shared_at: 0,
            items: vec![
                termden_core::ShowItem {
                    path: "/x/a.PNG".into(),
                    caption: "\"cap\"".into(),
                    description: String::new(),
                },
                termden_core::ShowItem {
                    path: "/x/notes.txt".into(),
                    caption: String::new(),
                    description: String::new(),
                },
            ],
        };
        let items = [
            (&set.items[0], "0.png".to_string()),
            (&set.items[1], "1.txt".to_string()),
        ];
        let page = share_page(&set, &items, 24);
        assert!(page.contains("&lt;b&gt;A &amp; B&lt;/b&gt;") && !page.contains("<b>A"));
        assert!(page.contains("<img src=\"0.png\" alt=\"&quot;cap&quot;\">"));
        assert!(page.contains("download=\"notes.txt\"") && page.contains("lasts 1 day"));
        assert!(page.contains("<a class=\"dl\" href=\"0.png\" download=\"a.PNG\">"));
        assert!(share("1", "5").unwrap_err().contains("1, 24 or 168"));
    }

    #[test]
    fn only_local_addresses_count_as_local() {
        for ip in [
            "192.168.1.5",
            "10.0.0.2",
            "172.20.1.1",
            "fe80::1",
            "fd00::5",
            "::ffff:192.168.0.9",
        ] {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:1.1.1.1"] {
            assert!(!is_local(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn shrink_fits_large_images_and_keeps_alpha_as_png() {
        let encode = |img: image::DynamicImage| {
            let mut out = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        let noisy = |x: u32, y: u32| ((x * 7919 + y * 104_729) % 251) as u8;
        let rgb = image::RgbImage::from_fn(3200, 1800, |x, y| image::Rgb([noisy(x, y), 0, 0]));
        let small =
            image::load_from_memory(&shrink(&encode(rgb.into()), PREVIEW_PX).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (1600, 900));
        let rgba =
            image::RgbaImage::from_fn(2000, 1000, |x, y| image::Rgba([noisy(x, y), 0, 0, 128]));
        let small = shrink(&encode(rgba.into()), PREVIEW_PX).unwrap();
        assert_eq!(
            image::guess_format(&small).unwrap(),
            image::ImageFormat::Png
        );
        let opaque =
            image::RgbaImage::from_fn(2000, 1000, |x, y| image::Rgba([noisy(x, y), 0, 0, 255]));
        let small = shrink(&encode(opaque.into()), PREVIEW_PX).unwrap();
        assert_eq!(
            image::guess_format(&small).unwrap(),
            image::ImageFormat::Jpeg
        );
        assert!(shrink(b"not an image", PREVIEW_PX).is_none());
    }

    #[test]
    fn hex_roundtrips() {
        let bytes = random::<32>();
        assert_eq!(unhex::<32>(&hex(&bytes)), Some(bytes));
        assert_eq!(unhex::<32>("zz"), None);
    }
}
