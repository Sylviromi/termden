//! `termdenctl`: talk to the running termden over its control socket.
//!
//! Built for agents developing termden from inside termden: inspect state,
//! read another tile's screen, start harnesses, reload, take screenshots.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use termden_core::state::control_socket;

mod mcp;
mod memory;
mod remote;

const USAGE: &str = "\
usage: termdenctl <command>

Harnesses are named by id or name; `self` is the harness this runs in.

  ping | state | screen [h] | history <h> [lines]
  send [--enter] <h> <text>   type into a harness (--enter submits it)
  key <h> <key>...            enter, escape, ctrl-c, up, tab, shift-tab, ...
  wait <h> [secs]             block until the harness stops producing output
                              (do this after `add`, before the first `send`)
  focus <h> | close <h> | restart <h> | rename <h> <name> | tag <h> [text] | title <h> [text]
  pronouns <h> [text]         set a harness's pronouns (empty clears)
  add <claude|opencode|pi|shell> [ws] | add-workspace <dir>
  activate <ws> | rename-workspace <ws> <name>
  mail send <h> <text>        message another agent (delivered when it is idle)
  mail read [h]               read and clear unread messages (default: self)
  mcp                         stdio MCP server with these tools (agents get it
                              pre-configured; you should not need to run it)
  session-hook <file>         Claude SessionStart hook: records the session id
                              (for the stats pane; pre-configured too)
  statusline <file>           Claude status line: saves its input (plan limits,
                              context) for the stats pane, then runs the user's
                              own statusLine command if any (pre-configured)
  remote pair|serve|devices|revoke <name>
                              drive termden from a paired phone through the
                              tether relay (end-to-end encrypted)
  log <text>                  post to the activity feed (as `self` if set)
  settings [close] | theme | reload
  screenshot [out.png] [--live]
      default: render a read-only mirror of the running app headlessly
               (never touches your desktop; same tmux sessions, same size)
      --live:  grab the real window with grim (must be visible on screen)";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let me = std::env::var("TERMDEN_HARNESS").ok();
    for arg in args.iter_mut() {
        if arg == "self" {
            match &me {
                Some(id) => *arg = id.clone(),
                None => {
                    eprintln!("termdenctl: `self` needs TERMDEN_HARNESS (run inside a tile)");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    let result = match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some("screenshot") => screenshot(&args[1..]),
        Some("wait") => wait(&args[1..]),
        Some("log") => {
            let who = me.unwrap_or_else(|| "0".into());
            request(&format!("log {who} {}", args[1..].join(" "))).map(drop)
        }
        Some("send") => send(&args[1..]),
        Some("mcp") => mcp::serve(),
        Some("memory") => memory::serve(args.get(1).map_or("", String::as_str)),
        Some("session-hook") => session_hook(args.get(1)),
        Some("statusline") => statusline(args.get(1)),
        Some("mail") => mail(&args[1..], me.as_deref()),
        Some("remote") => remote::run(&args[1..]),
        Some(_) => request(&args.join(" ")).map(|reply| println!("{reply}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("termdenctl: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Claude Code passes `{"session_id": ...}` on stdin; each new id is added as
/// a line. Print nothing: a SessionStart hook's stdout lands in the agent's
/// context.
fn session_hook(file: Option<&String>) -> Result<(), String> {
    let file = file.ok_or("usage: session-hook <file>")?;
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_str(&input).map_err(|e| e.to_string())?;
    let id = value["session_id"].as_str().ok_or("no session_id")?;
    let known = std::fs::read_to_string(file).unwrap_or_default();
    if known.lines().any(|line| line.trim() == id) {
        return Ok(());
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| e.to_string())?;
    // Older files hold a bare id without a newline.
    let sep = if known.is_empty() || known.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    writeln!(out, "{sep}{id}").map_err(|e| e.to_string())
}

/// Claude Code feeds the status line JSON with plan limits and context fill.
/// termden's `--settings` takes the status line slot, so the user's own
/// command (project, then user settings) still runs and draws the line.
fn statusline(file: Option<&String>) -> Result<(), String> {
    let file = file.ok_or("usage: statusline <file>")?;
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    // Write then rename, so the stats reader never sees half a file.
    let tmp = format!("{file}.tmp");
    std::fs::write(&tmp, &input)
        .and_then(|()| std::fs::rename(&tmp, file))
        .map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_str(&input).unwrap_or_default();
    let cwd = PathBuf::from(value["workspace"]["current_dir"].as_str().unwrap_or("."));
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".claude"));
    let command = [
        cwd.join(".claude/settings.local.json"),
        cwd.join(".claude/settings.json"),
        config.join("settings.json"),
    ]
    .iter()
    .filter_map(|path| std::fs::read_to_string(path).ok())
    .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    .find_map(|settings| settings["statusLine"]["command"].as_str().map(String::from));
    let Some(command) = command else {
        return Ok(());
    };
    let mut child = Command::new("sh")
        .args(["-c", &command])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    child.wait().map(drop).map_err(|e| e.to_string())
}

fn send(args: &[String]) -> Result<(), String> {
    let enter = args.iter().any(|a| a == "--enter");
    let args: Vec<&String> = args.iter().filter(|a| *a != "--enter").collect();
    let [harness, text @ ..] = args.as_slice() else {
        return Err("usage: send [--enter] <harness> <text>".into());
    };
    let text: Vec<&str> = text.iter().map(|t| t.as_str()).collect();
    // The protocol is one line per request; multi-line text goes line by line.
    for (index, line) in text.join(" ").split('\n').enumerate() {
        if index > 0 {
            request(&format!("key {harness} shift-enter"))?;
        }
        if !line.is_empty() {
            request(&format!("send {harness} {line}"))?;
        }
    }
    if enter {
        // Let TUIs treat the text as typed, not as part of a paste.
        std::thread::sleep(std::time::Duration::from_millis(150));
        request(&format!("key {harness} enter"))?;
    }
    Ok(())
}

/// Poll `state` until the harness has been quiet (not `working`) for 2s.
fn wait(args: &[String]) -> Result<(), String> {
    let harness = args.first().ok_or("usage: wait <harness> [secs]")?;
    let limit: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(600.0);
    let start = std::time::Instant::now();
    let mut quiet_since = None;
    loop {
        let state: serde_json::Value =
            serde_json::from_str(&request("state")?).map_err(|e| e.to_string())?;
        let found = state["workspaces"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|w| w["harnesses"].as_array().into_iter().flatten())
            .find(|h| h["id"].to_string() == *harness || h["name"] == harness.as_str())
            .cloned()
            .ok_or("unknown harness")?;
        let busy = found["status"] == "working" && found["live"] == true;
        match (busy, quiet_since) {
            (true, _) => quiet_since = None,
            (false, None) => quiet_since = Some(std::time::Instant::now()),
            (false, Some(at)) if at.elapsed().as_secs_f64() >= 2.0 => {
                println!("{}", found["status"].as_str().unwrap_or("idle"));
                return Ok(());
            }
            _ => {}
        }
        if start.elapsed().as_secs_f64() > limit {
            return Err("timed out".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn mail(args: &[String], me: Option<&str>) -> Result<(), String> {
    let from = me.unwrap_or("0");
    match args {
        [cmd, to, text @ ..] if cmd == "send" && !text.is_empty() => {
            println!("{}", mail_send(from, to, &text.join(" "), "ask")?);
        }
        [cmd] if cmd == "hook" => mail_hook(me)?,
        [cmd, rest @ ..] if cmd == "read" => {
            let who = rest
                .first()
                .map(String::as_str)
                .or(me)
                .ok_or("usage: mail read <h>")?;
            let mail = mail_read(who)?;
            if mail.is_empty() {
                println!("no new messages");
            }
            for m in mail {
                println!(
                    "From {}:\n{}\n",
                    m["from"].as_str().unwrap_or("?"),
                    m["text"].as_str().unwrap_or("")
                );
            }
        }
        _ => return Err("usage: mail send <h> <text> | mail read [h]".into()),
    }
    Ok(())
}

/// Claude hook (PostToolUse, UserPromptSubmit): unread mail goes to the agent
/// as extra context, so it sees it mid-turn without any typing. Silent when
/// there is nothing or termden is not reachable: a hook must never break a turn.
/// The mail is acknowledged only after it is printed.
fn mail_hook(me: Option<&str>) -> Result<(), String> {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let event = serde_json::from_str::<serde_json::Value>(&input)
        .ok()
        .and_then(|v| v["hook_event_name"].as_str().map(str::to_string))
        .unwrap_or_else(|| "PostToolUse".into());
    let Some(me) = me else { return Ok(()) };
    let Ok(raw) = request(&format!("mail-peek {me}")) else {
        return Ok(());
    };
    let mail: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap_or_default();
    let phone = (event == "UserPromptSubmit")
        .then(|| request(&format!("phone-note {me}")).ok())
        .flatten()
        .filter(|note| !note.trim().is_empty());
    let text = match (phone, hook_context(&mail)) {
        (Some(note), Some(mail)) => format!("{}\n\n{mail}", note.trim()),
        (Some(note), None) => note.trim().to_string(),
        (None, Some(mail)) => mail,
        (None, None) => return Ok(()),
    };
    println!(
        "{}",
        serde_json::json!({ "hookSpecificOutput": {
            "hookEventName": event,
            "additionalContext": text,
        }})
    );
    let _ = std::io::stdout().flush();
    if !mail.is_empty() {
        let ids: Vec<String> = mail.iter().map(|m| m["id"].to_string()).collect();
        let _ = request(&format!("mail-ack {me} {}", ids.join(",")));
    }
    Ok(())
}

fn hook_context(mail: &[serde_json::Value]) -> Option<String> {
    if mail.is_empty() {
        return None;
    }
    let mut text = String::new();
    if mail.iter().any(|m| m["kind"] == "urgent") {
        text.push_str("URGENT message from another agent or the user: stop what you are doing and handle it first.\n\n");
    }
    for m in mail {
        text.push_str(&format!(
            "Message from {}:\n{}\n\n",
            m["from"].as_str().unwrap_or("?"),
            m["text"].as_str().unwrap_or("")
        ));
    }
    Some(text.trim_end().to_string())
}

fn mail_send(from: &str, to: &str, text: &str, kind: &str) -> Result<String, String> {
    let body = serde_json::json!({ "from": from, "to": to, "text": text, "kind": kind });
    request(&format!("mail-send {body}"))
}

fn mail_read(who: &str) -> Result<Vec<serde_json::Value>, String> {
    serde_json::from_str(&request(&format!("mail-read {who}"))?).map_err(|e| e.to_string())
}

fn request(line: &str) -> Result<String, String> {
    let path = control_socket();
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("termden is not running ({}: {e})", path.display()))?;
    writeln!(stream, "{line}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|e| e.to_string())?;
    let reply = reply.trim_end().to_string();
    match reply.strip_prefix("error: ") {
        Some(message) => Err(message.to_string()),
        None => Ok(reply),
    }
}

fn screenshot(args: &[String]) -> Result<(), String> {
    let live = args.iter().any(|a| a == "--live");
    let out = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("termden-shot.png"));
    let out = std::path::absolute(&out).map_err(|e| e.to_string())?;

    if live {
        return live_screenshot(&out);
    }

    let state: serde_json::Value =
        serde_json::from_str(&request("state")?).map_err(|e| e.to_string())?;
    let size = |key: &str| state["window"][key].as_f64().unwrap_or(0.0).round() as u32;
    let (width, height) = (size("width"), size("height"));
    if width == 0 || height == 0 {
        return Err("app has not rendered yet".into());
    }

    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/headless-shot.sh");
    let status = Command::new(script)
        .arg(&out)
        .arg(width.to_string())
        .arg(height.to_string())
        .env("TERMDEN_SHOT_MODE", "mirror")
        // A rebuild would hot-reload the live app under our feet.
        .env("TERMDEN_SHOT_NOBUILD", "1")
        .status()
        .map_err(|e| format!("could not run headless-shot.sh: {e}"))?;
    if !status.success() {
        return Err("headless capture failed".into());
    }
    Ok(())
}

/// Grab the real window through Hyprland + grim.
fn live_screenshot(out: &PathBuf) -> Result<(), String> {
    let clients = Command::new("hyprctl")
        .args(["clients", "-j"])
        .output()
        .map_err(|e| format!("hyprctl: {e}"))?;
    let clients: serde_json::Value =
        serde_json::from_slice(&clients.stdout).map_err(|e| e.to_string())?;
    let window = clients
        .as_array()
        .and_then(|all| all.iter().find(|c| c["class"] == "termden"))
        .ok_or("no termden window found")?;
    let num = |v: &serde_json::Value| v.as_i64().unwrap_or(0);
    let geometry = format!(
        "{},{} {}x{}",
        num(&window["at"][0]),
        num(&window["at"][1]),
        num(&window["size"][0]),
        num(&window["size"][1])
    );
    let status = Command::new("grim")
        .args(["-g", &geometry])
        .arg(out)
        .status()
        .map_err(|e| format!("grim: {e}"))?;
    if !status.success() {
        return Err("grim failed".into());
    }
    println!("{}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::hook_context;
    use serde_json::json;

    #[test]
    fn hook_context_flags_urgent_and_keeps_order() {
        assert_eq!(hook_context(&[]), None);
        let mail = [
            json!({ "from": "Ann", "text": "fyi", "kind": "info" }),
            json!({ "from": "Bob [qa]", "text": "stop", "kind": "urgent" }),
        ];
        let text = hook_context(&mail).unwrap();
        assert!(text.starts_with("URGENT"));
        assert!(
            text.find("Message from Ann").unwrap() < text.find("Message from Bob [qa]").unwrap()
        );
        assert!(!hook_context(&mail[..1]).unwrap().contains("URGENT"));
    }
}
