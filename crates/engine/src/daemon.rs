//! `termdend` (`termden --daemon`): runs the `Engine` and serves the control
//! socket. It is the termden binary itself, so installs and in-app updates
//! that swap `termden` update the daemon too. One line in,
//! one reply out, as before; `watch` keeps the connection open and streams
//! the state (one JSON line per change) to the window. Verbs the engine does
//! not know go to the window's own socket (`gui_socket`).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use termden_core::AppState;
use termden_core::state::{control_socket, state_dir};

use crate::engine::{Engine, Mode};
use crate::verbs::Peer;

const TICK: Duration = Duration::from_millis(120);

enum Request {
    Line(String, Peer, Sender<Option<String>>),
    Watch(Sender<String>),
}

/// The window's socket, for the verbs only it answers (panes, theme...).
pub fn gui_socket() -> PathBuf {
    control_socket().with_extension("gui")
}

fn lock_path() -> PathBuf {
    control_socket().with_extension("lock")
}

/// Where the termden binaries live: next to our own.
fn bin(name: &str) -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(name))
}

/// One line to a socket, one line back.
pub fn request(socket: &std::path::Path, line: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    writeln!(stream, "{line}").map_err(|e| e.to_string())?;
    let mut reply = Vec::new();
    std::io::Read::read_to_end(&mut stream, &mut reply).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&reply)
        .trim_end_matches('\n')
        .to_string())
}

/// Pid of the running daemon, if its lock is held.
fn running() -> Option<i32> {
    let file = fs::File::open(lock_path()).ok()?;
    // SAFETY: flock on an fd we own; a held lock makes this fail.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        return None;
    }
    fs::read_to_string(lock_path()).ok()?.trim().parse().ok()
}

/// The program a process runs; a replaced binary reads as `... (deleted)`.
fn exe_of(pid: i32) -> Option<PathBuf> {
    let path = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let text = path.to_string_lossy();
    Some(PathBuf::from(
        text.strip_suffix(" (deleted)").unwrap_or(&text),
    ))
}

/// Make sure a daemon of this build serves the socket: start one when none
/// runs, replace one whose binary was rebuilt since. Returns once it answers.
pub fn ensure() -> Result<(), String> {
    let exe = bin("termden").ok_or("cannot find termden")?;
    if let Some(pid) = running() {
        // A rebuilt or updated binary reads as `... (deleted)` here.
        let current = fs::read_link(format!("/proc/{pid}/exe")).ok();
        if current.as_deref() == Some(exe.as_path()) {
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
    }
    let _ = fs::create_dir_all(state_dir());
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir().join("termdend.log"))
        .map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--daemon")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // SAFETY: setsid is async-signal-safe; it detaches the daemon from the
    // terminal or window that started it.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", exe.display()))?;
    std::thread::spawn(move || child.wait());
    for _ in 0..100 {
        if request(&control_socket(), "ping").is_ok_and(|r| r == "pong") {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("termdend did not come up (see termdend.log in the state dir)".into())
}

/// The window, or anyone else? The window is the termden binary next to
/// ours; agents only have termdenctl, so they cannot rearrange tiles.
fn peer(stream: &UnixStream) -> Option<Peer> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED fills a ucred of the size we pass.
    let ok = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    } == 0;
    // SAFETY: getuid cannot fail.
    if !ok || cred.uid != unsafe { libc::getuid() } {
        return None;
    }
    let window = bin("termden");
    Some(match exe_of(cred.pid) {
        Some(exe) if Some(&exe) == window.as_ref() => Peer::Window,
        _ => Peer::Other,
    })
}

/// Run the daemon until killed.
pub fn run() -> Result<(), String> {
    let socket = control_socket();
    if let Some(dir) = socket.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path())
        .map_err(|e| e.to_string())?;
    // SAFETY: flock on an fd we own, held until this process exits.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("termdend is already running".into());
    }
    lock.set_len(0)
        .and_then(|()| (&lock).write_all(std::process::id().to_string().as_bytes()))
        .map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    // Warm the PATH probe (an interactive shell) before the first spawn.
    std::thread::spawn(|| {
        crate::pty::user_path();
    });

    let state = AppState::load().unwrap_or_else(crate::actions::first_run);
    let mut engine = Engine::new(Mode::Live, state);
    let verb = if std::env::var_os("TERMDEN_RELOADED").is_some() {
        "updated"
    } else {
        "started"
    };
    engine.activity.retain(|e| e.name != "Termden");
    engine.log("Termden", verb.into(), 0);
    start_phone_server();

    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || serve(stream, tx));
        }
    });
    println!("termdend: serving {}", socket.display());
    main_loop(engine, rx);
    Ok(())
}

fn main_loop(mut engine: Engine, rx: Receiver<Request>) {
    let mut watchers: Vec<Sender<String>> = Vec::new();
    let mut pushed = 0;
    let mut next_tick = Instant::now();
    loop {
        match rx.recv_timeout(next_tick.saturating_duration_since(Instant::now())) {
            Ok(Request::Line(line, peer, reply)) => {
                let _ = reply.send(engine.command(&line, peer));
            }
            Ok(Request::Watch(watcher)) => {
                let state = serde_json::to_string(&engine.snapshot()).unwrap_or_default();
                if watcher.send(state).is_ok() {
                    watchers.push(watcher);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                engine.on_tick();
                next_tick = Instant::now() + TICK;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if engine.version != pushed && !watchers.is_empty() {
            let state = serde_json::to_string(&engine.snapshot()).unwrap_or_default();
            watchers.retain(|w| w.send(state.clone()).is_ok());
        }
        pushed = engine.version;
    }
}

fn serve(stream: UnixStream, tx: Sender<Request>) {
    let Some(peer) = peer(&stream) else {
        return;
    };
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let line = line.trim().to_string();
    let mut stream = stream;
    if line == "watch" {
        let (watch_tx, watch_rx) = channel();
        if tx.send(Request::Watch(watch_tx)).is_err() {
            return;
        }
        while let Ok(state) = watch_rx.recv() {
            if writeln!(stream, "{state}").is_err() {
                return;
            }
        }
        return;
    }
    let (reply_tx, reply_rx) = channel();
    if tx
        .send(Request::Line(line.clone(), peer, reply_tx))
        .is_err()
    {
        return;
    }
    let Ok(reply) = reply_rx.recv() else {
        return;
    };
    let out = match reply {
        Some(state) if line == "state" => with_window(state),
        Some(out) => out,
        None => request(&gui_socket(), &line)
            .unwrap_or_else(|_| "error: the termden window is not open".into()),
    };
    let _ = writeln!(stream, "{out}");
}

/// `state` plus what only the window knows (size, title bar, zoom, theme),
/// when it is open.
fn with_window(state: String) -> String {
    let Ok(mut state) = serde_json::from_str::<serde_json::Value>(&state) else {
        return state;
    };
    if let Some(window) = request(&gui_socket(), "window-state")
        .ok()
        .and_then(|w| serde_json::from_str::<serde_json::Value>(&w).ok())
        && let (Some(state), Some(window)) = (state.as_object_mut(), window.as_object())
    {
        for (key, value) in window {
            state.insert(key.clone(), value.clone());
        }
    }
    state.to_string()
}

/// Paired phones reconnect on their own: keep their server up (`remote
/// start` is a no-op when it runs, and replaces one from an older build).
/// Not for test instances.
fn start_phone_server() {
    let paired = state_dir().join("remote.json").exists();
    if !paired || std::env::var_os("TERMDEN_CONTROL_SOCKET").is_some() {
        return;
    }
    let child = bin("termdenctl").and_then(|ctl| {
        Command::new(ctl)
            .args(["remote", "start"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    });
    if let Some(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}
