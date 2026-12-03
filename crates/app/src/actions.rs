//! What the window changes goes to the engine as control lines: `termdend`
//! over the control socket, or the demo's in-process engine. The state comes
//! back whole (`apply_state`), so the window never owns workspaces, harnesses
//! or mail; it only arranges tiles and draws. Also the window's own restart
//! (reload on rebuild).

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::time::{Duration, Instant};

use termden_core::state::control_socket;
use termden_core::{AppState, HarnessId, HarnessKind, WorkspaceId};
use termden_engine::{Engine, Peer, daemon};

use crate::state::{Mode, TermdenApp};

/// Where the window's control lines go.
pub enum Backend {
    /// `termdend` (Live), or only its state (Mirror, read-only).
    Daemon,
    /// The demo fleet: an engine in this process.
    Local(Box<Engine>),
}

impl Backend {
    fn command(&mut self, line: &str) -> String {
        match self {
            Backend::Daemon => daemon::request(&control_socket(), line)
                .unwrap_or_else(|error| format!("error: termdend: {error}")),
            Backend::Local(engine) => engine
                .command(line, Peer::Window)
                .unwrap_or_else(|| format!("error: unknown command {line}")),
        }
    }

    pub fn snapshot(&mut self) -> Option<AppState> {
        match self {
            Backend::Daemon => serde_json::from_str(&self.command("snapshot")).ok(),
            Backend::Local(engine) => Some(engine.snapshot()),
        }
    }
}

fn kind_word(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::ClaudeCode => "claude",
        HarnessKind::OpenCode => "opencode",
        HarnessKind::Pi => "pi",
        HarnessKind::Shell => "shell",
    }
}

impl TermdenApp {
    /// One control line to the engine, then a fresh copy of its state.
    pub fn command(&mut self, line: &str) -> String {
        if self.mode == Mode::Mirror {
            return "error: a mirror is read-only".into();
        }
        let reply = self.backend.command(line);
        if reply.starts_with("error: ") {
            eprintln!("termden: `{line}`: {reply}");
        }
        self.refresh_state();
        reply
    }

    pub fn refresh_state(&mut self) {
        if let Some(state) = self.backend.snapshot() {
            self.apply_state(state);
        }
    }

    /// Take the engine's state. A layout the user is dragging right now stays
    /// as drawn; it is sent when the drag ends.
    pub fn apply_state(&mut self, state: AppState) {
        let arranging = self.resizing.is_some() || self.drag.is_some_and(|d| d.active);
        let new_activity = state.activity.len() != self.activity.len()
            || state.activity.last().map(|a| (&a.time, &a.message))
                != self.activity.last().map(|a| (&a.time, &a.message));
        let mut layouts = state.layouts;
        if arranging && let Some(layout) = self.layouts.get(&self.active) {
            layouts.insert(self.active, layout.clone());
        }
        self.workspaces = state.workspaces;
        self.layouts = layouts;
        if let Some(active) = state.active {
            self.active = active;
        }
        self.focused = state.focused;
        self.mail = state.mail;
        self.activity = state.activity;
        self.showcases = state.showcases;
        if self
            .zoomed
            .is_some_and(|id| !self.layouts.values().any(|l| l.contains(id)))
        {
            self.zoomed = None;
        }
        // Follow new entries only when already at the bottom; someone
        // scrolled up to read must not be yanked away.
        if new_activity && self.activity_smooth.at_bottom(&self.activity_scroll) {
            self.activity_stick.set(true);
        }
        // Detach from harnesses that are gone or put away.
        let loaded: Vec<HarnessId> = self
            .workspaces
            .iter()
            .filter(|w| !w.unloaded)
            .flat_map(|w| w.harnesses.iter().map(|h| h.id))
            .collect();
        self.sessions.retain(|id, _| loaded.contains(id));
        self.redraw = true;
    }

    /// After the window rearranged tiles or moved focus: hand the active
    /// workspace's layout and the focus to the engine.
    pub fn save(&mut self) {
        if self.mode == Mode::Mirror {
            return;
        }
        let layout = serde_json::to_string(&self.layouts.get(&self.active)).unwrap_or_default();
        let ws = self.active.raw();
        self.backend.command(&format!("layout {ws} {layout}"));
        match self.focused {
            Some(id) => self.backend.command(&format!("focus {}", id.raw())),
            None => self.backend.command(&format!("activate {ws}")),
        };
        self.refresh_state();
    }

    pub fn add_workspace(&mut self, dir: &Path) -> Option<WorkspaceId> {
        let reply = self.command(&format!("add-workspace {}", dir.display()));
        reply.parse().ok().map(WorkspaceId::new)
    }

    /// New harness in `ws`, split off the focused tile along its longer side
    /// (dwindle).
    pub fn add_harness(&mut self, ws: WorkspaceId, kind: HarnessKind) -> Option<HarnessId> {
        let target = self
            .focused
            .filter(|f| self.layouts.get(&ws).is_some_and(|l| l.contains(*f)))
            .or_else(|| self.layouts.get(&ws).and_then(|l| l.first_leaf()));
        let rects = self.layout_tiles(ws);
        let at = target
            .and_then(|t| rects.iter().find(|(id, _)| *id == t))
            .map(|(id, rect)| {
                let side = if rect.w >= rect.h * 1.2 {
                    "right"
                } else {
                    "bottom"
                };
                format!(" {} {side}", id.raw())
            });
        self.zoomed = None;
        self.adding = None;
        let line = format!(
            "add {} {}{}",
            kind_word(kind),
            ws.raw(),
            at.unwrap_or_default()
        );
        self.command(&line).parse().ok().map(HarnessId::new)
    }

    /// Close a tile for good: the engine kills its tmux session.
    pub fn close_harness(&mut self, id: HarnessId) {
        self.sessions.remove(&id);
        self.command(&format!("close {}", id.raw()));
    }

    /// Put a workspace away: the engine detaches (tmux keeps the processes).
    pub fn unload_workspace(&mut self, ws: WorkspaceId) {
        self.command(&format!("unload {}", ws.raw()));
    }

    pub fn remove_workspace(&mut self, ws: WorkspaceId) {
        self.confirm_remove = None;
        self.command(&format!("remove-workspace {}", ws.raw()));
    }

    /// Start an exited tile again (tmux makes a fresh session if it is gone).
    pub fn restart_harness(&mut self, id: HarnessId) {
        self.sessions.remove(&id);
        self.command(&format!("restart {}", id.raw()));
    }

    /// `/clear` wipes the agent's memory of its role (see the engine).
    pub fn reset_identity(&mut self, id: HarnessId) {
        self.command(&format!("reset-identity {}", id.raw()));
    }

    pub fn toggle_workspace(&mut self, id: WorkspaceId) {
        let expanded = self.workspace(id).is_some_and(|w| w.expanded);
        self.command(&format!("expand {} {}", id.raw(), u8::from(!expanded)));
    }

    /// The user typed into a tile. The engine's draft guard must know, or it
    /// would type mail over a half-written prompt; told when a draft starts or
    /// ends and at most once a second otherwise.
    pub fn note_typed(&mut self, id: HarnessId) {
        let Some(draft) = self.sessions.get(&id).map(|s| s.draft) else {
            return;
        };
        let due = self.typed_at.get(&id).is_none_or(|(at, sent)| {
            (*sent == 0) != (draft == 0) || at.elapsed() >= Duration::from_secs(1)
        });
        if due {
            self.typed_at.insert(id, (Instant::now(), draft));
            self.backend.command(&format!("typed {} {draft}", id.raw()));
        }
    }

    /// Called about once a second: when a `cargo build` replaced our binary,
    /// offer a restart. Never restart unasked: the user may be mid-task.
    pub fn check_rebuilt(&mut self) {
        let Some((path, mtime)) = &self.exe else {
            return;
        };
        let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else {
            return;
        };
        // Wait until the linker has been done for a moment.
        let settled = modified
            .elapsed()
            .is_ok_and(|age| age > Duration::from_millis(700));
        if modified != *mtime && settled {
            let path = path.clone();
            self.exe = Some((path, modified));
            self.request_restart("New build ready");
        }
    }

    /// Show the restart banner; the user confirms with its button or
    /// ctrl+shift+r. Agents (`termdenctl reload`) can only ask.
    pub fn request_restart(&mut self, reason: &str) {
        self.restart_pending = Some(reason.to_string());
    }

    /// Restart the window: detach every tmux client, exec the current binary.
    /// The daemon and the harnesses keep running; the new window starts a
    /// daemon of the new build if this one is older.
    pub fn reload(&mut self) {
        let Some(path) = self
            .exe
            .as_ref()
            .map(|(path, _)| path.clone())
            .or_else(|| std::env::current_exe().ok())
        else {
            return;
        };
        for (_, session) in self.sessions.drain() {
            session.shutdown_and_wait();
        }
        let error = std::process::Command::new(&path)
            .args(std::env::args_os().skip(1))
            .env("TERMDEN_RELOADED", "1")
            .exec();
        // Only reached if exec failed; sessions reattach on the next frame.
        eprintln!("termden: reload failed: {error}");
        self.command("log 0 could not update itself");
        self.exe = None;
    }
}
