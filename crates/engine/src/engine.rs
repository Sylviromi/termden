//! The engine: termden's workspaces, harnesses, mail and activity, and one
//! headless tmux client per harness, without a window. `termdend` runs it;
//! the window draws a copy of its state and sends it control lines.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use termden_core::{
    Activity, AppState, Harness, HarnessId, HarnessKind, HarnessStatus, LayoutNode, Mail, Showcase,
    Workspace, WorkspaceId,
};

use crate::pty::{self, Attach, Listener, Session};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// The real thing: state saved to disk, every harness live.
    Live,
    /// The mock fleet behind the window's `--demo`: only shells are live,
    /// nothing is saved, mail is never typed.
    Demo,
}

/// A harness plugin's self-reported run state (`mail-status`), replacing the
/// output-activity guess for the tiles that have one. `NeedsInput` covers
/// opencode's permission prompts: execution is still "running" underneath,
/// but the session is actually blocked on the user, same as a bell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PluginRun {
    Busy,
    Idle,
    NeedsInput,
}

/// How long a harness's derived status must sit away from `NeedsInput`
/// before a later `NeedsInput` counts as a new question rather than the same
/// one still on screen: the screen-scrape that drives it flickers on and off
/// for seconds at a time while someone types a free-text reply, so a bare
/// status change is the wrong signal to notify on.
const NEEDS_INPUT_GAP: Duration = Duration::from_secs(8);

/// Told to an agent with each prompt while its user writes from the phone.
pub const PHONE_NOTE: &str = "The user is writing from their phone, away from this PC: they cannot open localhost URLs, see this PC's screen or windows, or run commands on it. Show images, renders and files with termden_show_results (the phone can open and share them), and do not ask them to check something on the PC.";

/// Grid a new session starts with, until a window attaches and sizes it.
const NEW_SIZE: (u16, u16) = (120, 36);
/// Cell size handed to the PTY; nothing draws it, so any sane value works.
const CELL: (f32, f32) = (8.0, 16.0);

/// Work scheduled for a later tick (the pauses between keystrokes that make
/// TUIs submit instead of treating input as a paste).
pub(crate) enum Deferred {
    Escape(HarnessId),
    DeliverMail(HarnessId),
    SubmitMail(HarnessId, Instant),
}

pub struct Engine {
    pub mode: Mode,
    pub workspaces: Vec<Workspace>,
    pub layouts: HashMap<WorkspaceId, LayoutNode>,
    pub active: WorkspaceId,
    pub focused: Option<HarnessId>,
    pub mail: Vec<Mail>,
    pub activity: Vec<Activity>,
    pub showcases: Vec<Showcase>,
    /// Unread count each harness was last nudged about.
    pub mail_notified: HashMap<HarnessId, u16>,
    pub urgent_since: HashMap<HarnessId, Instant>,
    /// Last `mail-pull` of a harness's plugin, and the run state it reported.
    pub mail_plugin: HashMap<HarnessId, Instant>,
    pub plugin_run: HashMap<HarnessId, PluginRun>,
    /// Last tick a harness's derived status was `NeedsInput`, flicker and
    /// all (see `NEEDS_INPUT_GAP`): drives notifying once per question.
    pub needs_input_seen: HashMap<HarnessId, Instant>,
    /// Tiles whose latest typing came from the phone, until someone types
    /// into them on the PC: their agents get `PHONE_NOTE` with each prompt.
    pub from_phone: HashSet<HarnessId>,
    /// Last time each workspace was active or had terminal traffic; idle
    /// agent-less ones unload (`unload_idle`).
    pub busy_at: HashMap<WorkspaceId, Instant>,
    /// Live terminals, keyed by harness. tmux owns the processes.
    pub sessions: HashMap<HarnessId, Session>,
    events: (
        Sender<(HarnessId, TermEvent)>,
        Receiver<(HarnessId, TermEvent)>,
    ),
    pub(crate) deferred: Vec<(Instant, Deferred)>,
    pub tick: u64,
    pub started: Instant,
    /// Bumped on every change a client should see (`watch`).
    pub version: u64,
}

/// Local "HH:MM", `ago` seconds in the past.
pub fn clock(ago: u64) -> String {
    // SAFETY: localtime_r only writes into the zeroed tm we pass.
    unsafe {
        let t = libc::time(std::ptr::null_mut()) - ago as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

/// Desktop notification for things that happen while nobody looks; silently
/// nothing where `notify-send` is missing.
pub fn notify(who: &str, what: &str) {
    let _ = std::process::Command::new("notify-send")
        .args([
            "-a",
            "termden",
            "-i",
            "termden",
            "-h",
            "string:desktop-entry:termden",
            "--",
            who,
            what,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// A harness's working directory: `cwd` under the workspace root, or `$HOME`
/// when that is gone.
pub fn resolve_cwd(root: &str, cwd: &str) -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()));
    let root = match root.strip_prefix("~") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(root),
    };
    let path = root.join(cwd);
    if path.is_dir() { path } else { home }
}

impl Engine {
    pub fn new(mode: Mode, mut state: AppState) -> Self {
        if mode == Mode::Live {
            crate::actions::ensure_home(&mut state);
        }
        let active = state
            .active
            .filter(|id| state.workspaces.iter().any(|w| w.id == *id))
            .or(state.workspaces.first().map(|w| w.id))
            .unwrap_or(WorkspaceId::new(0));
        let mut workspaces = state.workspaces;
        termden_core::assign_agent_colors(&mut workspaces);
        let mut engine = Self {
            mode,
            workspaces,
            layouts: state.layouts,
            active,
            focused: state.focused,
            mail: state.mail,
            activity: state.activity,
            showcases: state.showcases,
            mail_notified: HashMap::new(),
            urgent_since: HashMap::new(),
            mail_plugin: HashMap::new(),
            plugin_run: HashMap::new(),
            needs_input_seen: HashMap::new(),
            from_phone: HashSet::new(),
            busy_at: HashMap::new(),
            sessions: HashMap::new(),
            events: channel(),
            deferred: Vec::new(),
            tick: 0,
            started: Instant::now(),
            version: 1,
        };
        engine.drop_placeholder_joins();
        engine.prune_showcases();
        engine
    }

    /// The persisted state, also what `watch` sends the window.
    pub fn snapshot(&self) -> AppState {
        AppState {
            workspaces: self.workspaces.clone(),
            layouts: self.layouts.clone(),
            active: Some(self.active),
            focused: self.focused,
            mail: self.mail.clone(),
            activity: self.activity.clone(),
            showcases: self.showcases.clone(),
        }
    }

    /// Persist after every structural change. Only the Live engine writes.
    pub fn save(&mut self) {
        self.version += 1;
        if self.mode != Mode::Live {
            return;
        }
        if let Err(error) = self.snapshot().save() {
            eprintln!("termden: could not save state: {error}");
        }
    }

    /// Every 120 ms: terminal events, sessions, statuses, mail, timers.
    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        while let Ok((id, event)) = self.events.1.try_recv() {
            self.on_term_event(id, event);
        }
        self.sync_sessions();
        self.refresh_statuses();
        self.run_deferred();
        self.notify_mail();
        if self.tick % 8 == 0 {
            self.unload_idle();
            self.follow_window_sizes();
        }
    }

    fn run_deferred(&mut self) {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.deferred)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.deferred = later;
        for (_, work) in due {
            match work {
                Deferred::Escape(id) => {
                    if let Some(session) = self.sessions.get_mut(&id) {
                        session.inject(&b"\x1b"[..]);
                    }
                }
                Deferred::DeliverMail(id) => self.deliver_mail(id),
                Deferred::SubmitMail(id, sent) => {
                    let Some(session) = self.sessions.get_mut(&id) else {
                        continue;
                    };
                    // The human started typing in the gap: leave the text for
                    // them to see, but do not submit whatever is in the prompt.
                    if session.last_human > sent {
                        continue;
                    }
                    session.inject(&b"\r"[..]);
                    session.draft = 0;
                }
            }
        }
    }

    pub(crate) fn defer(&mut self, after: Duration, work: Deferred) {
        self.deferred.push((Instant::now() + after, work));
    }

    /// One headless client per harness of every loaded workspace. It creates
    /// the tmux session when missing and never sizes the window.
    pub fn sync_sessions(&mut self) {
        let wanted: Vec<HarnessId> = self
            .workspaces
            .iter()
            .filter(|w| !w.unloaded)
            .flat_map(|w| &w.harnesses)
            .filter(|h| h.status != HarnessStatus::Error)
            .filter(|h| self.mode == Mode::Live || h.kind == HarnessKind::Shell)
            .map(|h| h.id)
            .filter(|id| !self.sessions.contains_key(id))
            .collect();
        for id in wanted {
            self.spawn_session(id);
        }
    }

    fn spawn_session(&mut self, id: HarnessId) {
        let Some((workspace, harness)) = self.harness(id) else {
            return;
        };
        let cwd = resolve_cwd(&workspace.path, &harness.cwd);
        let command = (harness.kind != HarnessKind::Shell).then(|| {
            crate::launch::command(
                id,
                &harness.name,
                harness.kind,
                &cwd,
                workspace.home,
                crate::launch::memory_project(&workspace.path, workspace.home).as_deref(),
            )
        });
        let events = self.events.0.clone();
        let listener = Listener::new(move |event| {
            let _ = events.send((id, event));
        });
        match Session::spawn(
            id,
            cwd,
            command.as_deref(),
            Attach::Own,
            NEW_SIZE.0,
            NEW_SIZE.1,
            CELL,
            listener,
        ) {
            Ok(session) => {
                self.sessions.insert(id, session);
            }
            Err(error) => {
                eprintln!("termden: could not start harness {}: {error}", id.raw());
                self.set_status(id, HarnessStatus::Error);
                self.log_harness(id, "could not start".into());
            }
        }
    }

    /// Keep each headless grid the size of its tmux window, so screens read
    /// and prompts parsed here match what the window shows.
    fn follow_window_sizes(&mut self) {
        for (id, (cols, rows)) in pty::window_sizes() {
            if let Some(session) = self.sessions.get_mut(&HarnessId::new(id)) {
                session.resize(cols, rows, CELL);
            }
        }
    }

    fn on_term_event(&mut self, id: HarnessId, event: TermEvent) {
        let focused = self.focused == Some(id);
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        match event {
            TermEvent::Wakeup => session.last_output = Instant::now(),
            TermEvent::PtyWrite(text) => session.write(text.into_bytes()),
            TermEvent::Title(title) => session.title = title,
            TermEvent::ResetTitle => session.title.clear(),
            TermEvent::Bell if !focused && !session.attention => {
                session.attention = true;
                self.log_harness(id, "needs your attention".into());
            }
            TermEvent::ChildExit(status) => {
                session.exited = true;
                let failed = !status.success();
                self.set_status(
                    id,
                    if failed {
                        HarnessStatus::Error
                    } else {
                        HarnessStatus::Idle
                    },
                );
                let message = if failed {
                    "stopped unexpectedly"
                } else {
                    "finished"
                };
                self.log_harness(id, message.into());
            }
            _ => {}
        }
    }

    /// Derive harness status from session activity until adapters report it.
    fn refresh_statuses(&mut self) {
        let mut updates = Vec::new();
        for (id, session) in &self.sessions {
            if session.exited {
                continue;
            }
            let quiet_typing = session
                .last_output
                .saturating_duration_since(session.last_input)
                > Duration::from_millis(300);
            let plugin_run = self
                .mail_plugin
                .get(id)
                .filter(|seen| seen.elapsed() < crate::mail::PLUGIN_ALIVE)
                .and_then(|_| self.plugin_run.get(id));
            let status = if session.attention || plugin_run == Some(&PluginRun::NeedsInput) {
                HarnessStatus::NeedsInput
            } else if let Some(run) = plugin_run {
                match run {
                    PluginRun::Busy => HarnessStatus::Working,
                    PluginRun::Idle | PluginRun::NeedsInput => HarnessStatus::Idle,
                }
            } else if session.last_output.elapsed() < Duration::from_millis(1500) && quiet_typing {
                HarnessStatus::Working
            } else if plugin_run.is_none()
                // In the focused tile the list is in front of the user, often
                // one they opened themselves (/model, /resume), as for the bell.
                && self.focused != Some(*id)
                && termden_core::prompt::prompt(id.raw(), &session.screen_text(), false).is_some()
            {
                // Claude Code has no plugin to report step boundaries, and not
                // every question rings the terminal bell (a folder-trust
                // dialog, a model switch); read the screen itself so one
                // doesn't sit unnoticed until someone happens to open the tile.
                HarnessStatus::NeedsInput
            } else {
                HarnessStatus::Idle
            };
            updates.push((*id, status));
        }
        for (id, status) in updates {
            if status == HarnessStatus::NeedsInput {
                self.notify_needs_input(id);
            }
            if self.harness(id).is_some_and(|(_, h)| h.status != status) {
                self.set_status(id, status);
                self.version += 1;
            }
        }
    }

    /// The desktop "needs your input" ping, once per question rather than
    /// once per screen-scrape flicker: see `NEEDS_INPUT_GAP`.
    fn notify_needs_input(&mut self, id: HarnessId) {
        let fresh = self
            .needs_input_seen
            .insert(id, Instant::now())
            .is_none_or(|at| at.elapsed() > NEEDS_INPUT_GAP);
        // Agents already waiting when termden starts are not news.
        if !fresh || self.started.elapsed() <= Duration::from_secs(15) {
            return;
        }
        let Some((_, harness)) = self.harness(id) else {
            return;
        };
        if harness.kind == HarnessKind::Shell {
            return;
        }
        notify(&harness.name, "needs your input");
    }

    pub fn set_status(&mut self, id: HarnessId, status: HarnessStatus) {
        let mut first_work = false;
        let mut unannounced = false;
        if let Some(harness) = self
            .workspaces
            .iter_mut()
            .find_map(|workspace| workspace.harness_mut(id))
        {
            harness.status = status;
            unannounced = status == HarnessStatus::Working
                && harness.kind != HarnessKind::Shell
                && !harness.announced;
            if status == HarnessStatus::Working
                && harness.kind != HarnessKind::Shell
                // Startup output is not work: wait until the agent has said
                // who it is (or was named) before reporting its first turn.
                && harness.announced
                && !harness.started
            {
                harness.started = true;
                first_work = true;
            }
        }
        if first_work {
            self.log_harness(id, "started working".into());
        }
        // Names are assigned at creation; the first sign of work is arrival.
        if unannounced {
            self.announce_name(id);
        }
    }

    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }

    pub fn workspace_mut(&mut self, id: WorkspaceId) -> Option<&mut Workspace> {
        self.workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
    }

    pub fn harness(&self, id: HarnessId) -> Option<(&Workspace, &Harness)> {
        self.workspaces
            .iter()
            .find_map(|workspace| workspace.harness(id).map(|harness| (workspace, harness)))
    }

    pub fn activate_workspace(&mut self, id: WorkspaceId) {
        self.active = id;
        if let Some(workspace) = self.workspace_mut(id) {
            workspace.expanded = true;
            workspace.unloaded = false;
        }
        let focused_in_workspace = self
            .focused
            .and_then(|focused| self.workspace(id).and_then(|ws| ws.harness(focused)))
            .is_some();
        if !focused_in_workspace {
            self.focused = self.layouts.get(&id).and_then(|layout| layout.first_leaf());
        }
        self.clear_attention();
        self.save();
    }

    pub fn focus_harness(&mut self, id: HarnessId) {
        if id.is_screen() {
            self.focused = Some(id);
            self.save();
            return;
        }
        let workspace_id = self.harness(id).map(|(workspace, _)| workspace.id);
        if let Some(workspace_id) = workspace_id {
            self.active = workspace_id;
            if let Some(workspace) = self.workspace_mut(workspace_id) {
                workspace.expanded = true;
            }
            self.focused = Some(id);
            self.clear_attention();
            self.save();
        }
    }

    fn clear_attention(&mut self) {
        if let Some(session) = self.focused.and_then(|id| self.sessions.get_mut(&id)) {
            session.attention = false;
        }
    }
}
