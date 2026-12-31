//! The control verbs the engine answers: one line in, one reply out. The
//! window's own verbs (panes, theme, settings, updates) are not here; the
//! daemon forwards those to the window.

use serde_json::json;
use termden_core::{DropZone, HarnessId, HarnessKind, LayoutNode, MailKind, WorkspaceId};

use crate::engine::Engine;
use crate::pty::{self, Key};

/// Recipient name of mail to the human, in `mail-send` and the activity feed.
const USER: &str = "you";
const NO_HARNESS: &str = "error: unknown harness";

/// Who sent a line. Some verbs are the window's alone: tile layout is the
/// user's (agents may not move tiles), and so is deleting a workspace.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Peer {
    Window,
    Other,
}

pub const HELP: &str = "\
commands (<h> is a harness id or name; <ws> a workspace id or name):
  ping                       liveness check
  whoami <h>                 kind, name and tag of a harness (used by the git hook)
  state                      JSON: workspaces, harnesses, layouts, window size
  activity [on|off]          show or hide the activity screen
  stats [on|off]             JSON: per-workspace tokens, MCP servers and uptime;
                             `on`/`off` shows or hides the stats pane
  screen [h]                 visible text of a terminal (default: focused)
  history <h> [lines]        scrollback + screen, last N lines (default 200)
  send <h> <text>            type text into a harness (no Enter)
  key <h> <key>...           press keys: enter, escape, ctrl-c, up, tab, ...
  focus <h>                  focus a tile (layout and zoom stay user-only)
  add <kind> [ws]            start claude|opencode|pi|shell (default: active);
                             `wait` on it before sending, input during startup
                             can be lost
  close <h> | restart <h>    kill a harness | re-attach an exited one
  show <json>                show the user results (images, video, files) in the browser;
                             prints the page URL. {from,title,description,items:[{path,caption,description}]}
  rename <h> <name>          rename a harness
  version                    running version, and a newer release if one is out
  update [show|check]        check now for a release, or install it / show its popup; the
                             user confirms the restart into it
  title <h> [text]           set what a harness is working on (empty clears)
  tag <h> [text]             set a harness role tag (empty clears)
  pronouns <h> [text]        set a harness's pronouns (empty clears)
  add-workspace <dir>        new workspace on a folder
  activate <ws>              switch workspace (also loads an unloaded one)
  unload <ws>                put a workspace away (not Home); tmux keeps running
  rename-workspace <ws> <n>  rename a workspace
  mail-send <json>           deliver {from,to,text,kind?} (kind info|ask|urgent; from may be 0;
                             to `user` posts it to the activity feed and the paired phone)
  inbox                      JSON: messages agents sent the user
  mail-read <h>              JSON: unread messages for <h>, marked read
  mail-peek <h>              same, left unread; mail-ack <h> <id,id> marks them read
  mail-pull <h>              mail-peek from a harness plugin (also its liveness)
  mail-status <h> busy|idle|needs-input  a harness plugin's real run state
  log <h|0> <text>           post a line to the activity feed
  settings [close|themes]    open (or close) the settings popup; `themes` opens the theme panel
  theme [id|list]            set a colour theme, list them, or cycle to the next
  reload                     offer the user a restart (sidebar banner); termden never
                             restarts unasked, the user confirms
window only (termden itself; agents cannot move or remove what the user arranged):
  layout <ws> <json>         set a workspace's tile layout (same tiles, new arrangement)
  expand <ws> 0|1            fold or unfold a workspace in the sidebar
  remove-workspace <ws>      close a workspace and all its harnesses
  typed <h> <draft>          the user typed into <h>; <draft> unsent characters";

impl Engine {
    /// A harness by id, else by name (the active workspace wins ties).
    pub fn find_harness(&self, arg: Option<&str>) -> Option<HarnessId> {
        let arg = arg?;
        if let Ok(raw) = arg.parse() {
            let id = HarnessId::new(raw);
            return self.harness(id).map(|_| id);
        }
        let named =
            |w: &termden_core::Workspace| w.harnesses.iter().find(|h| h.name == arg).map(|h| h.id);
        self.workspace(self.active)
            .and_then(named)
            .or_else(|| self.workspaces.iter().find_map(named))
    }

    pub fn find_workspace(&self, arg: Option<&str>) -> Option<WorkspaceId> {
        let arg = arg?;
        self.workspaces
            .iter()
            .find(|w| w.id.raw().to_string() == arg || w.name == arg)
            .map(|w| w.id)
    }

    /// The reply to one control line, or `None` for a verb only the window
    /// answers.
    pub fn command(&mut self, line: &str, peer: Peer) -> Option<String> {
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or("help");
        let arg = words.next();
        // Everything after the verb and its first argument, spacing intact.
        let rest = || {
            let after_verb = line.trim_start()[verb.len()..].trim_start();
            after_verb[arg.map_or(0, str::len)..]
                .trim_start()
                .to_string()
        };
        let window_only = [
            "layout",
            "expand",
            "remove-workspace",
            "typed",
            "showcase-add",
        ];
        if window_only.contains(&verb) && peer != Peer::Window {
            return Some(format!("error: `{verb}` is for the termden window only"));
        }

        Some(match verb {
            "ping" => "pong".into(),
            "state" => self.state_json().to_string(),
            // The persisted state, which the window draws.
            "snapshot" => serde_json::to_string(&self.snapshot()).unwrap_or_default(),
            // `shell|agent <tab> name <tab> tag`, for the git commit hook.
            "whoami" => match self.find_harness(arg).and_then(|id| self.harness(id)) {
                Some((_, h)) => format!(
                    "{}\t{}\t{}",
                    if h.kind == HarnessKind::Shell {
                        "shell"
                    } else {
                        "agent"
                    },
                    h.name,
                    h.tag
                ),
                None => NO_HARNESS.into(),
            },
            "screen" => match arg.map_or(self.focused, |a| self.find_harness(Some(a))) {
                Some(id) => match self.sessions.get(&id) {
                    Some(session) => session.screen_text(),
                    None => format!("error: harness {} has no live terminal", id.raw()),
                },
                None => NO_HARNESS.into(),
            },
            "history" => {
                let Some(id) = self.find_harness(arg) else {
                    return Some(NO_HARNESS.into());
                };
                let lines: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(200);
                pty::capture_history(id, lines)
            }
            "send" | "key" => {
                let Some(id) = self.find_harness(arg) else {
                    return Some(NO_HARNESS.into());
                };
                let Some(session) = self.sessions.get_mut(&id).filter(|s| !s.exited) else {
                    return Some(format!("error: harness {} has no live terminal", id.raw()));
                };
                if verb == "send" {
                    session.input(rest().into_bytes());
                    return Some("ok".into());
                }
                let app_cursor = session
                    .term
                    .lock()
                    .mode()
                    .contains(alacritty_terminal::term::TermMode::APP_CURSOR);
                for key in words {
                    let bytes = Key::parse(key).and_then(|k| pty::key_bytes(&k, app_cursor));
                    match bytes {
                        Some(bytes) => session.input(bytes),
                        None => return Some(format!("error: unknown key {key}")),
                    }
                }
                "ok".into()
            }
            "typed" => {
                let Some((id, session)) = self
                    .find_harness(arg)
                    .and_then(|id| Some((id, self.sessions.get_mut(&id)?)))
                else {
                    return Some(NO_HARNESS.into());
                };
                session.last_input = std::time::Instant::now();
                session.last_human = session.last_input;
                session.draft = rest().trim().parse().unwrap_or(0);
                self.from_phone.remove(&id);
                "ok".into()
            }
            "phone-input" => match self.find_harness(arg) {
                Some(id) => {
                    self.from_phone.insert(id);
                    "ok".into()
                }
                None => NO_HARNESS.into(),
            },
            // Empty unless the user is on the phone: see `PHONE_NOTE`.
            "phone-note" => match self.find_harness(arg) {
                Some(id) if self.from_phone.contains(&id) => crate::engine::PHONE_NOTE.into(),
                _ => String::new(),
            },
            "focus" => match self.find_harness(arg).or_else(|| {
                arg.and_then(|a| a.parse().ok())
                    .map(HarnessId::new)
                    .filter(|id| id.is_screen())
            }) {
                Some(id) => {
                    self.focus_harness(id);
                    "ok".into()
                }
                None => NO_HARNESS.into(),
            },
            "add" => {
                let kind = match arg {
                    Some("claude") => HarnessKind::ClaudeCode,
                    Some("opencode") => HarnessKind::OpenCode,
                    Some("pi") => HarnessKind::Pi,
                    Some("shell") | None => HarnessKind::Shell,
                    Some(other) => return Some(format!("error: unknown kind {other}")),
                };
                let ws = match words.next() {
                    Some(w) => match self.find_workspace(Some(w)) {
                        Some(ws) => ws,
                        None => return Some("error: unknown workspace".into()),
                    },
                    None => self.active,
                };
                // The window says which tile to split and on which side.
                let at = words.next().zip(words.next()).and_then(|(target, zone)| {
                    let target = HarnessId::new(target.parse().ok()?);
                    let zone = match zone {
                        "left" => DropZone::Left,
                        "right" => DropZone::Right,
                        "top" => DropZone::Top,
                        "bottom" => DropZone::Bottom,
                        _ => return None,
                    };
                    Some((target, zone))
                });
                match self.add_harness(ws, kind, at) {
                    Some(id) => {
                        // Start it now so `send` right after `add` works.
                        self.sync_sessions();
                        id.raw().to_string()
                    }
                    None => "error: unknown workspace".into(),
                }
            }
            "close" | "restart" => match self.find_harness(arg) {
                Some(id) => {
                    if verb == "close" {
                        self.close_harness(id);
                    } else {
                        self.restart_harness(id);
                    }
                    "ok".into()
                }
                None => NO_HARNESS.into(),
            },
            "reset-identity" => match self.find_harness(arg) {
                Some(id) => {
                    self.reset_identity(id);
                    "ok".into()
                }
                None => NO_HARNESS.into(),
            },
            "rename" => {
                let Some(id) = self.find_harness(arg) else {
                    return Some(NO_HARNESS.into());
                };
                let name = rest();
                if name.is_empty() {
                    return Some("error: missing name".into());
                }
                self.rename_harness(id, name);
                "ok".into()
            }
            "title" => {
                let Some(id) = self.find_harness(arg) else {
                    return Some(NO_HARNESS.into());
                };
                self.title_harness(id, rest().trim().to_string());
                "ok".into()
            }
            "tag" => {
                let Some(id) = self.find_harness(arg) else {
                    return Some(NO_HARNESS.into());
                };
                self.tag_harness(id, rest().trim().to_string());
                "ok".into()
            }
            "pronouns" => {
                let Some(id) = self.find_harness(arg) else {
                    return Some(NO_HARNESS.into());
                };
                self.set_pronouns(id, rest());
                "ok".into()
            }
            "add-workspace" => {
                let dir = line.trim_start_matches("add-workspace").trim();
                let path = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
                if !path.is_dir() {
                    return Some(format!("error: not a directory: {dir}"));
                }
                self.add_workspace(&path).raw().to_string()
            }
            "activate" => match self.find_workspace(arg) {
                Some(ws) => {
                    self.activate_workspace(ws);
                    "ok".into()
                }
                None => "error: unknown workspace".into(),
            },
            "unload" => match self.find_workspace(arg) {
                Some(ws) => {
                    self.unload_workspace(ws);
                    "ok".into()
                }
                None => "error: unknown workspace".into(),
            },
            "remove-workspace" => match self.find_workspace(arg) {
                Some(ws) => {
                    self.remove_workspace(ws);
                    "ok".into()
                }
                None => "error: unknown workspace".into(),
            },
            "expand" => match self.find_workspace(arg) {
                Some(ws) => {
                    self.expand_workspace(ws, rest().trim() != "0");
                    "ok".into()
                }
                None => "error: unknown workspace".into(),
            },
            "layout" => {
                let Some(ws) = self.find_workspace(arg) else {
                    return Some("error: unknown workspace".into());
                };
                let layout = match serde_json::from_str::<Option<LayoutNode>>(&rest()) {
                    Ok(layout) => layout,
                    Err(error) => return Some(format!("error: bad json: {error}")),
                };
                self.set_layout(ws, layout)
            }
            "rename-workspace" => {
                let Some(ws) = self.find_workspace(arg) else {
                    return Some("error: unknown workspace".into());
                };
                let name = rest();
                if name.is_empty() {
                    return Some("error: missing name".into());
                }
                if let Some(workspace) = self.workspace_mut(ws) {
                    workspace.name = name;
                }
                self.save();
                "ok".into()
            }
            "mail-send" => {
                let body: serde_json::Value =
                    match serde_json::from_str(line.trim_start()["mail-send".len()..].trim()) {
                        Ok(body) => body,
                        Err(error) => return Some(format!("error: bad json: {error}")),
                    };
                let from = self.find_harness(body["from"].as_str());
                let text = body["text"].as_str().unwrap_or("").trim().to_string();
                if text.is_empty() || text.len() > 20_000 {
                    return Some("error: text must be 1..20000 bytes".into());
                }
                // The human has no mailbox: it is an activity entry (and a
                // phone notification, see `inbox`).
                if body["to"].as_str() == Some("user") {
                    self.log_to_user(from, text);
                    return Some("ok".into());
                }
                let Some(to) = self.find_harness(body["to"].as_str()) else {
                    return Some(NO_HARNESS.into());
                };
                if from == Some(to) {
                    return Some("error: cannot message yourself".into());
                }
                let kind = match body["kind"].as_str() {
                    None => MailKind::Ask,
                    Some(kind) => match MailKind::parse(kind) {
                        Some(kind) => kind,
                        None => return Some("error: kind must be info, ask or urgent".into()),
                    },
                };
                self.send_mail(from, to, text, kind).into()
            }
            // Messages agents sent the user, newest last (`mail-send` to `user`).
            "inbox" => serde_json::Value::Array(
                self.activity
                    .iter()
                    .filter(|a| a.to.as_ref().is_some_and(|(to, _)| to == USER))
                    .map(|a| json!({ "time": a.time, "from": a.name, "text": a.detail }))
                    .collect(),
            )
            .to_string(),
            "mail-read" | "mail-pull" | "mail-peek" => match self.find_harness(arg) {
                Some(id) => {
                    if verb == "mail-pull" {
                        self.mail_plugin.insert(id, std::time::Instant::now());
                    }
                    let mail = if verb == "mail-read" {
                        self.read_mail(id)
                    } else {
                        self.peek_mail(id)
                    };
                    let mail: Vec<_> = mail
                        .into_iter()
                        .map(|m| json!({ "id": m.id, "from": m.from, "text": m.text, "kind": m.kind }))
                        .collect();
                    json!(mail).to_string()
                }
                None => NO_HARNESS.into(),
            },
            "mail-ack" => match self.find_harness(arg) {
                Some(id) => {
                    let ids: Vec<u64> = rest()
                        .split(',')
                        .filter_map(|n| n.trim().parse().ok())
                        .collect();
                    self.ack_mail(id, &ids);
                    "ok".into()
                }
                None => NO_HARNESS.into(),
            },
            "mail-status" => match self.find_harness(arg) {
                Some(id) => {
                    self.mail_plugin.insert(id, std::time::Instant::now());
                    let run = match rest().trim() {
                        "busy" => crate::engine::PluginRun::Busy,
                        "needs-input" => crate::engine::PluginRun::NeedsInput,
                        _ => crate::engine::PluginRun::Idle,
                    };
                    self.plugin_run.insert(id, run);
                    "ok".into()
                }
                None => NO_HARNESS.into(),
            },
            "log" => {
                let text = rest();
                let agent = self.find_harness(arg).filter(|&id| {
                    self.harness(id)
                        .is_some_and(|(_, h)| h.kind != HarnessKind::Shell)
                });
                match agent {
                    Some(id) => self.log_harness(id, text),
                    None => self.log("Termden", text, 0),
                }
                "ok".into()
            }
            // The window checked the files (`show`); it serves them.
            "showcase-add" => {
                let body: serde_json::Value =
                    match serde_json::from_str(line.trim_start()["showcase-add".len()..].trim()) {
                        Ok(body) => body,
                        Err(error) => return Some(format!("error: bad json: {error}")),
                    };
                let from = body["from"].to_string();
                let Some(from) = self.find_harness(Some(&from)) else {
                    return Some(NO_HARNESS.into());
                };
                let items = serde_json::from_value(body["items"].clone()).unwrap_or_default();
                let text = |key: &str| body[key].as_str().unwrap_or("").to_string();
                self.add_showcase(from, text("title"), text("description"), items);
                "ok".into()
            }
            "help" => HELP.into(),
            _ => return None,
        })
    }

    /// A new arrangement of the same tiles. Adding or dropping a harness
    /// this way would bypass `add`/`close`; the stats and activity screens
    /// may come and go.
    fn set_layout(&mut self, ws: WorkspaceId, layout: Option<LayoutNode>) -> String {
        let harnesses = |layout: Option<&LayoutNode>| {
            let mut ids: Vec<HarnessId> = layout
                .map(|l| l.leaves())
                .unwrap_or_default()
                .into_iter()
                .filter(|id| !id.is_screen())
                .collect();
            ids.sort_by_key(|id| id.raw());
            ids
        };
        if harnesses(layout.as_ref()) != harnesses(self.layouts.get(&ws)) {
            return "error: a layout may only rearrange the workspace's tiles".into();
        }
        match layout {
            Some(layout) => self.layouts.insert(ws, layout),
            None => self.layouts.remove(&ws),
        };
        self.save();
        "ok".into()
    }

    pub fn state_json(&self) -> serde_json::Value {
        let workspaces: Vec<_> = self
            .workspaces
            .iter()
            .map(|w| {
                let harnesses: Vec<_> = w
                    .harnesses
                    .iter()
                    .map(|h| {
                        let session = self.sessions.get(&h.id);
                        json!({
                            "id": h.id,
                            "name": h.name,
                            "kind": h.kind,
                            "status": h.status,
                            "cwd": h.cwd,
                            "tmux": format!("td-{}", h.id.raw()),
                            "live": session.is_some_and(|s| !s.exited),
                            "unread": h.unread,
                            "tag": h.tag,
                            "pronouns": h.pronouns,
                            "agent_title": h.title,
                            "title": session.map(|s| s.title.clone()),
                            "grid": session.map(|s| [s.cols, s.rows]),
                        })
                    })
                    .collect();
                json!({
                    "id": w.id,
                    "name": w.name,
                    "path": w.path,
                    "home": w.home,
                    "unloaded": w.unloaded,
                    "harnesses": harnesses,
                    "layout": self.layouts.get(&w.id),
                })
            })
            .collect();
        json!({
            "pid": std::process::id(),
            "uptime_s": self.started.elapsed().as_secs_f32(),
            "mode": format!("{:?}", self.mode).to_lowercase(),
            "active": self.active,
            "focused": self.focused,
            "tmux_socket": pty::tmux_socket(),
            "workspaces": workspaces,
        })
    }
}
