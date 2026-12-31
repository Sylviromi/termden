//! Things that change what exists: workspaces, harnesses, names and the
//! activity feed.

use std::path::Path;
use std::time::{Duration, Instant};

use termden_core::{
    Activity, AppState, DropZone, Harness, HarnessId, HarnessKind, HarnessStatus, LayoutNode,
    Workspace, WorkspaceId,
};

use crate::engine::{Engine, Mode};

/// Result sets kept (and persisted); older ones drop off.
pub const SHOWCASES_KEPT: usize = 20;
/// Days a result set is kept.
pub const SHOWCASE_DAYS: u64 = 7;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
use crate::pty;

/// No saved state yet: one workspace on the launch directory, one shell.
pub fn first_run() -> AppState {
    let dir = std::env::current_dir()
        .ok()
        .or_else(|| std::env::var("HOME").ok().map(Into::into))
        .unwrap_or_else(|| "/".into());
    let mut state = AppState::default();
    new_workspace(&mut state, &dir);
    let ws = state.workspaces[0].id;
    let id = state.next_harness_id();
    state.workspaces[0]
        .harnesses
        .push(new_harness(id, ws, HarnessKind::Shell, &[]));
    state.layouts.insert(ws, LayoutNode::leaf(id));
    state.active = Some(ws);
    state.focused = Some(id);
    state
}

/// The pinned Home workspace: a Claude tile in `$HOME` for creating
/// workspaces and general talk. Recreated when missing, never removable.
pub fn ensure_home(state: &mut AppState) {
    if state.workspaces.iter().any(|w| w.home) {
        return;
    }
    let dir = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let ws = state.next_workspace_id();
    let id = state.next_harness_id();
    state.workspaces.insert(
        0,
        Workspace {
            id: ws,
            name: "Home".into(),
            path: dir,
            accent: 0,
            expanded: true,
            home: true,
            unloaded: false,
            harnesses: {
                let mut home = new_harness(id, ws, HarnessKind::ClaudeCode, &[]);
                (home.name, home.pronouns) = pick_identity(&[]);
                vec![home]
            },
        },
    );
    state.layouts.insert(ws, LayoutNode::leaf(id));
}

fn new_workspace(state: &mut AppState, dir: &Path) -> WorkspaceId {
    let id = state.next_workspace_id();
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string());
    state.workspaces.push(Workspace {
        id,
        name,
        path: dir.display().to_string(),
        accent: state.workspaces.len() % 8,
        expanded: true,
        home: false,
        unloaded: false,
        harnesses: Vec::new(),
    });
    id
}

/// "joined", "joined · backend", "joined · backend · she/her".
pub fn join_message(harness: &Harness) -> String {
    let mut details = Vec::new();
    if !harness.tag.is_empty() {
        details.push(harness.tag.clone());
    }
    if !harness.pronouns.is_empty() {
        details.push(harness.pronouns.clone());
    }
    if details.is_empty() {
        "joined".into()
    } else {
        format!("joined · {}", details.join(" · "))
    }
}

/// True for the auto-generated names of agent harnesses ("opencode",
/// "Claude 2", "pi 3"). Shells are not included.
fn is_placeholder_name(name: &str) -> bool {
    ["Claude", "opencode", "pi"].iter().any(|base| {
        name == *base
            || name.strip_prefix(base).is_some_and(|rest| {
                rest.strip_prefix(' ')
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            })
    })
}

const NAMES: &[&str] = &[
    "Ada", "Anselm", "Aster", "Bram", "Brindle", "Calla", "Cato", "Cinder", "Dara", "Dov", "Eira",
    "Elm", "Faye", "Fenn", "Fig", "Gale", "Gideon", "Haru", "Hazel", "Idris", "Ilse", "Ines",
    "Jory", "Juno", "Kestrel", "Kofi", "Lark", "Linden", "Lyra", "Maren", "Marlow", "Mika", "Mosa",
    "Nell", "Nico", "Noor", "Oak", "Odette", "Orin", "Pax", "Pip", "Quill", "Rafa", "Rho", "Rune",
    "Sable", "Saga", "Sol", "Soren", "Tamsin", "Tarn", "Teo", "Thistle", "Ume", "Una", "Vesper",
    "Vik", "Wren", "Xan", "Yara", "Yuki", "Zeph", "Zora", "Basil", "Cleo", "Dune", "Esme", "Finn",
    "Gus", "Hana", "Ivo", "Jun", "Kit", "Lio", "Moss", "Nyx",
];
const PRONOUNS: &[&str] = &["she/her", "he/him", "they/them", "it/its"];

/// A name and pronouns for a new agent: a name nobody else uses, chosen at
/// random from the pool; pronouns are drawn separately from the name.
fn pick_identity(taken: &[String]) -> (String, String) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as usize ^ d.as_secs() as usize);
    let start = nanos.wrapping_mul(2654435761) % NAMES.len();
    let free = (0..NAMES.len())
        .map(|i| NAMES[(start + i) % NAMES.len()])
        .find(|name| !taken.iter().any(|t| t.eq_ignore_ascii_case(name)));
    let name = free.map_or_else(
        || format!("{} {}", NAMES[start], taken.len() + 1),
        String::from,
    );
    let pronouns = PRONOUNS[(nanos / 7) % PRONOUNS.len()];
    (name, pronouns.to_string())
}

impl Engine {
    fn all_agent_names(&self) -> Vec<String> {
        self.workspaces
            .iter()
            .flat_map(|w| &w.harnesses)
            .map(|h| h.name.clone())
            .collect()
    }
}

fn new_harness(id: HarnessId, ws: WorkspaceId, kind: HarnessKind, siblings: &[Harness]) -> Harness {
    let base = match kind {
        HarnessKind::ClaudeCode => "Claude",
        HarnessKind::Shell => "Shell",
        other => other.label(),
    };
    let taken = siblings.iter().filter(|h| h.kind == kind).count();
    Harness {
        id,
        workspace: ws,
        name: if taken == 0 {
            base.to_string()
        } else {
            format!("{base} {}", taken + 1)
        },
        kind,
        cwd: ".".into(),
        status: HarnessStatus::Idle,
        subagents: Vec::new(),
        unread: 0,
        tag: String::new(),
        title: String::new(),
        pronouns: String::new(),
        color: None,
        // Shells never pick a name, so announce them right away. Agents wait
        // until they say who they are (or start working without saying).
        announced: kind == HarnessKind::Shell,
        started: kind == HarnessKind::Shell,
    }
}

impl Engine {
    pub fn log(&mut self, name: impl Into<String>, message: String, accent: usize) {
        self.push_activity(Activity {
            time: crate::engine::clock(0),
            name: name.into(),
            message,
            accent,
            to: None,
            harness: None,
            ..Default::default()
        });
    }

    /// Activity for an agent. Shells are the user's own terminals, not
    /// participants, so nothing about them is logged.
    pub fn log_harness(&mut self, id: HarnessId, message: String) {
        if let Some((workspace, harness)) = self.harness(id)
            && harness.kind != HarnessKind::Shell
        {
            let (name, accent) = (
                harness.name.clone(),
                harness.color.unwrap_or(workspace.accent),
            );
            self.push_activity(Activity {
                time: crate::engine::clock(0),
                name,
                message,
                accent,
                to: None,
                harness: Some(id),
                ..Default::default()
            });
        }
    }

    /// A message an agent sent the human (`mail-send` to `user`).
    pub fn log_to_user(&mut self, from: Option<HarnessId>, text: String) {
        let (name, accent) = from
            .and_then(|id| self.harness(id))
            .map(|(workspace, h)| (h.name.clone(), h.color.unwrap_or(workspace.accent)))
            .unwrap_or_else(|| ("termden".into(), 0));
        self.push_activity(Activity {
            time: crate::engine::clock(0),
            name,
            message: "message for you".into(),
            accent,
            to: Some(("you".into(), accent)),
            harness: from,
            detail: Some(text),
            ..Default::default()
        });
    }

    fn push_activity(&mut self, entry: Activity) {
        self.activity.push(entry);
        if self.activity.len() > 200 {
            self.activity.remove(0);
        }
        self.save();
    }

    /// Older builds wrote a placeholder `"<kind> <n> joined"` line at spawn,
    /// before the agent had a name. Those lines have no harness id and cannot
    /// be reassociated, so drop them on load; the agent's real join line
    /// appears when it announces itself.
    pub(crate) fn drop_placeholder_joins(&mut self) {
        self.activity.retain(|entry| {
            entry.harness.is_some()
                || entry.message != "joined"
                || !is_placeholder_name(&entry.name)
        });
    }

    fn join_entry_mut(&mut self, id: HarnessId, old_name: Option<&str>) -> Option<&mut Activity> {
        self.activity.iter_mut().rev().find(|entry| {
            entry.message.starts_with("joined")
                && (entry.harness == Some(id)
                    || (entry.harness.is_none() && old_name.is_some_and(|name| entry.name == name)))
        })
    }

    /// Rewrite the join line for `id`; returns false when there is none.
    fn touch_join_entry(
        &mut self,
        id: HarnessId,
        old_name: Option<&str>,
        name: String,
        message: Option<String>,
        accent: usize,
    ) -> bool {
        let Some(entry) = self.join_entry_mut(id, old_name) else {
            return false;
        };
        let mut changed = false;
        if entry.name != name {
            entry.name = name;
            changed = true;
        }
        if let Some(message) = message
            && entry.message != message
        {
            entry.message = message;
            changed = true;
        }
        if entry.harness != Some(id) {
            entry.harness = Some(id);
            changed = true;
        }
        if entry.accent != accent {
            entry.accent = accent;
            changed = true;
        }
        if changed {
            self.save();
        }
        true
    }

    /// An agent got its name: log its arrival (once) and keep that one line in
    /// step with the tag and pronouns until it starts working.
    pub(crate) fn announce_name(&mut self, id: HarnessId) {
        let Some((workspace, harness)) = self.harness(id) else {
            return;
        };
        if harness.kind == HarnessKind::Shell {
            return;
        }
        let name = harness.name.clone();
        let message = join_message(harness);
        let accent = harness.color.unwrap_or(workspace.accent);
        let (announced, started) = (harness.announced, harness.started);
        if !announced {
            if let Some(harness) = self
                .workspaces
                .iter_mut()
                .find_map(|workspace| workspace.harness_mut(id))
            {
                harness.announced = true;
            }
            if !self.touch_join_entry(id, None, name, Some(message.clone()), accent) {
                self.log_harness(id, message);
            }
        } else {
            // Older state files had no `announced`; a later rename still fixes
            // a placeholder line that was logged under the default name.
            let message = (!started).then(|| join_message(harness));
            self.touch_join_entry(id, None, name, message, accent);
        } // The agent may already be running when it introduces itself.
        let working = self
            .harness(id)
            .is_some_and(|(_, harness)| harness.status == HarnessStatus::Working);
        if working && !started {
            if let Some(harness) = self
                .workspaces
                .iter_mut()
                .find_map(|workspace| workspace.harness_mut(id))
            {
                harness.started = true;
            }
            self.log_harness(id, "started working".into());
        }
    }

    /// Tag and pronouns usually arrive right after the name. Rewrite the join
    /// line instead of stacking another row; never flip `announced` here.
    pub(crate) fn refresh_join(&mut self, id: HarnessId) {
        let Some((workspace, harness)) = self.harness(id) else {
            return;
        };
        if harness.kind == HarnessKind::Shell || !harness.announced || harness.started {
            return;
        }
        let name = harness.name.clone();
        let message = join_message(harness);
        let accent = harness.color.unwrap_or(workspace.accent);
        self.touch_join_entry(id, None, name, Some(message), accent);
    }

    pub fn add_workspace(&mut self, dir: &Path) -> WorkspaceId {
        let mut state = self.snapshot();
        let id = new_workspace(&mut state, dir);
        self.workspaces = state.workspaces;
        let folder = dir.file_name().map_or_else(
            || dir.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.log("Workspace", format!("{folder} added"), 0);
        self.activate_workspace(id);
        id
    }

    /// New harness in `ws`, split off `at` (the window knows the tile shapes
    /// and picks the side), else off the focused tile: dwindle, alternating
    /// sides as the tree fills.
    pub fn add_harness(
        &mut self,
        ws: WorkspaceId,
        kind: HarnessKind,
        at: Option<(HarnessId, DropZone)>,
    ) -> Option<HarnessId> {
        let id = self.snapshot().next_harness_id();
        let identity = (kind != HarnessKind::Shell).then(|| pick_identity(&self.all_agent_names()));
        let workspace = self.workspace_mut(ws)?;
        let mut harness = new_harness(id, ws, kind, &workspace.harnesses);
        if let Some((name, pronouns)) = identity {
            harness.name = name;
            harness.pronouns = pronouns;
        }
        workspace.harnesses.push(harness);
        workspace.expanded = true;
        termden_core::assign_agent_colors(&mut self.workspaces);

        let in_layout = |id: &HarnessId| self.layouts.get(&ws).is_some_and(|l| l.contains(*id));
        let (target, zone) = match at.filter(|(target, _)| in_layout(target)) {
            Some((target, zone)) => (Some(target), zone),
            None => {
                let target = self
                    .focused
                    .filter(in_layout)
                    .or_else(|| self.layouts.get(&ws).and_then(|l| l.first_leaf()));
                let tiles = self.layouts.get(&ws).map_or(0, |l| l.len());
                let zone = if tiles % 2 == 1 {
                    DropZone::Right
                } else {
                    DropZone::Bottom
                };
                (target, zone)
            }
        };
        match (self.layouts.get_mut(&ws), target) {
            (Some(layout), Some(target)) => {
                layout.split_at(target, id, zone);
            }
            _ => {
                self.layouts.insert(ws, LayoutNode::leaf(id));
            }
        }

        self.focus_harness(id);
        Some(id)
    }

    /// Close a tile for good: the tmux session is killed.
    pub fn close_harness(&mut self, id: HarnessId) {
        let Some((workspace, harness)) = self.harness(id) else {
            return;
        };
        let ws = workspace.id;
        // An agent that never introduced itself never joined; do not log a
        // departure for a name the panel still showed as "starting…".
        if harness.announced {
            self.log_harness(id, "left".into());
        }
        self.mail.retain(|m| m.to != id);
        self.mail_notified.remove(&id);
        self.sessions.remove(&id);
        pty::kill_tmux_session(id);
        if let Some(workspace) = self.workspace_mut(ws) {
            workspace.harnesses.retain(|h| h.id != id);
        }
        let empty = match self.layouts.get_mut(&ws) {
            Some(layout) => !layout.remove(id) && layout.contains(id),
            None => false,
        };
        if empty {
            self.layouts.remove(&ws);
        }
        if self.focused == Some(id) {
            self.focused = self.layouts.get(&ws).and_then(|l| l.first_leaf());
        }
        self.save();
    }

    /// Put a workspace away: drop its sessions (tmux keeps the processes) and
    /// move focus to a loaded one. Home stays.
    pub fn unload_workspace(&mut self, ws: WorkspaceId) {
        let Some(workspace) = self.workspace_mut(ws).filter(|w| !w.home) else {
            return;
        };
        workspace.unloaded = true;
        let ids: Vec<HarnessId> = workspace.harnesses.iter().map(|h| h.id).collect();
        for id in ids {
            self.sessions.remove(&id);
        }
        if self.active == ws {
            if let Some(next) = self.workspaces.iter().find(|w| !w.unloaded).map(|w| w.id) {
                self.activate_workspace(next);
            }
        }
        self.save();
    }

    /// Unload workspaces with no agent that nobody has touched for a while.
    pub fn unload_idle(&mut self) {
        const IDLE: Duration = Duration::from_secs(30 * 60);
        if self.mode != Mode::Live {
            return;
        }
        let now = Instant::now();
        let mut stale = Vec::new();
        for ws in self.workspaces.iter().filter(|w| !w.unloaded) {
            let busy = ws.id == self.active
                || ws.harnesses.iter().any(|h| {
                    self.sessions.get(&h.id).is_some_and(|s| {
                        s.last_output.elapsed() < IDLE || s.last_input.elapsed() < IDLE
                    })
                });
            let seen = self.busy_at.entry(ws.id).or_insert(now);
            if busy {
                *seen = now;
            } else if !ws.home
                && now.duration_since(*seen) >= IDLE
                && ws.harnesses.iter().all(|h| h.kind == HarnessKind::Shell)
            {
                stale.push(ws.id);
            }
        }
        for id in stale {
            self.unload_workspace(id);
        }
    }

    pub fn remove_workspace(&mut self, ws: WorkspaceId) {
        if self.workspace(ws).is_some_and(|w| w.home) {
            return;
        }
        let ids: Vec<HarnessId> = self
            .workspace(ws)
            .map(|w| w.harnesses.iter().map(|h| h.id).collect())
            .unwrap_or_default();
        for id in ids {
            self.close_harness(id);
        }
        if let Some(workspace) = self.workspace(ws) {
            let name = workspace.name.clone();
            self.log("Workspace", format!("{name} removed"), 0);
        }
        self.workspaces.retain(|w| w.id != ws);
        self.layouts.remove(&ws);
        if self.active == ws {
            match self.workspaces.first().map(|w| w.id) {
                Some(next) => self.activate_workspace(next),
                None => self.focused = None,
            }
        }
        self.save();
    }

    pub fn rename_harness(&mut self, id: HarnessId, name: String) {
        let mut old_name = None;
        if let Some(harness) = self
            .workspaces
            .iter_mut()
            .find_map(|workspace| workspace.harness_mut(id))
        {
            old_name = Some(harness.name.clone());
            let mut chars = name.chars();
            harness.name = chars
                .next()
                .map_or(String::new(), |c| c.to_uppercase().chain(chars).collect());
        }
        termden_core::assign_agent_colors(&mut self.workspaces);
        if let Some(old_name) = old_name
            && let Some((workspace, harness)) = self.harness(id)
        {
            let name = harness.name.clone();
            let message = (!harness.started).then(|| join_message(harness));
            let accent = harness.color.unwrap_or(workspace.accent);
            self.touch_join_entry(id, Some(&old_name), name, message, accent);
        }
        self.announce_name(id);
        self.save();
    }

    pub fn title_harness(&mut self, id: HarnessId, title: String) {
        if let Some(harness) = self
            .workspaces
            .iter_mut()
            .find_map(|workspace| workspace.harness_mut(id))
        {
            let text = title.trim_start_matches(|c: char| !c.is_alphanumeric());
            harness.title = if text.is_empty() {
                String::new()
            } else {
                format!("✳ {}", text.chars().take(60).collect::<String>())
            };
        }
        self.save();
    }

    /// `/clear` wipes the agent's memory of its role: no tag, no title (it
    /// sets them again from its system prompt). Name and pronouns are ours.
    pub fn reset_identity(&mut self, id: HarnessId) {
        if let Some(h) = self
            .workspaces
            .iter_mut()
            .find_map(|workspace| workspace.harness_mut(id))
        {
            h.tag.clear();
            h.title.clear();
        }
        self.save();
    }

    pub fn tag_harness(&mut self, id: HarnessId, tag: String) {
        if let Some(harness) = self
            .workspaces
            .iter_mut()
            .find_map(|workspace| workspace.harness_mut(id))
        {
            harness.tag = tag.chars().take(12).collect();
        }
        self.refresh_join(id);
        self.save();
    }

    pub fn set_pronouns(&mut self, id: HarnessId, pronouns: String) {
        if let Some(harness) = self
            .workspaces
            .iter_mut()
            .find_map(|workspace| workspace.harness_mut(id))
        {
            harness.pronouns = pronouns.trim().to_lowercase().chars().take(16).collect();
        }
        self.refresh_join(id);
        self.save();
    }

    /// Re-attach an exited tile (tmux makes a fresh session if it is gone).
    pub fn restart_harness(&mut self, id: HarnessId) {
        self.sessions.remove(&id);
        self.set_status(id, HarnessStatus::Idle);
        self.log_harness(id, "was restarted".into());
    }

    /// A result set an agent shared (`show`), served by the window's results
    /// page at `r/<id>/`.
    pub fn add_showcase(
        &mut self,
        from: HarnessId,
        title: String,
        description: String,
        items: Vec<termden_core::ShowItem>,
    ) {
        let id = self.showcases.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let from_name = self
            .harness(from)
            .map_or("An agent".into(), |(_, h)| h.name.clone());
        let n = items.len();
        let shared = format!("shared {n} result{}", if n == 1 { "" } else { "s" });
        self.log_harness(from, shared.clone());
        if let Some(entry) = self.activity.last_mut()
            && entry.harness == Some(from)
        {
            entry.link = Some(format!("r/{id}/"));
        }
        crate::engine::notify(&from_name, &shared);
        self.showcases.push(termden_core::Showcase {
            id,
            from,
            from_name,
            title,
            description,
            time: crate::engine::clock(0),
            shared_at: unix_now(),
            items,
        });
        self.prune_showcases();
        self.save();
    }

    /// Drops result sets past SHOWCASE_DAYS, those whose files are all gone,
    /// and all but the newest SHOWCASES_KEPT. The files themselves stay.
    pub fn prune_showcases(&mut self) {
        let now = unix_now();
        for set in &mut self.showcases {
            if set.shared_at == 0 {
                set.shared_at = now;
            }
        }
        self.showcases.retain(|set| {
            now.saturating_sub(set.shared_at) < SHOWCASE_DAYS * 86_400
                && set.items.iter().any(|item| item.path.is_file())
        });
        let excess = self.showcases.len().saturating_sub(SHOWCASES_KEPT);
        self.showcases.drain(..excess);
    }

    pub fn expand_workspace(&mut self, ws: WorkspaceId, expanded: bool) {
        if let Some(workspace) = self.workspace_mut(ws) {
            workspace.expanded = expanded;
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::{NAMES, is_placeholder_name, pick_identity};

    #[test]
    fn picked_names_are_free_even_when_the_pool_is_used_up() {
        let mut taken: Vec<String> = Vec::new();
        for _ in 0..NAMES.len() + 3 {
            let (name, pronouns) = pick_identity(&taken);
            assert!(
                !taken.iter().any(|t| t.eq_ignore_ascii_case(&name)),
                "{name}"
            );
            assert!(pronouns.contains('/'));
            taken.push(name);
        }
    }

    #[test]
    fn placeholder_names_are_kind_labels_and_numbers() {
        for name in [
            "opencode",
            "opencode 2",
            "Claude",
            "Claude 12",
            "pi",
            "pi 3",
        ] {
            assert!(is_placeholder_name(name), "{name}");
        }
        for name in ["Wren", "Juno", "Shell", "opencode dev", "Claude Code"] {
            assert!(!is_placeholder_name(name), "{name}");
        }
    }
}
