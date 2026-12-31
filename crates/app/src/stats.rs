//! Per-workspace usage stats: tokens per agent, MCP servers, uptime.
//!
//! The numbers come from the agents themselves (Claude Code transcripts,
//! opencode's database) and from tmux's session start time. Collection runs on
//! the background executor every few seconds so a large transcript never
//! stalls a frame.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, Timer, div, prelude::*, px, relative};
use termden_core::stats::{self, ClaudeLog, ClaudeStatus, Limit, Usage, short_age, short_tokens};
use termden_core::{Harness, HarnessId, HarnessKind, Workspace, WorkspaceId};

use crate::state::{Mode, TermdenApp};
use crate::theme::Theme;
use crate::widgets::{dot, icons, kind_badge};

const REFRESH: Duration = Duration::from_secs(5);

/// What the UI reads. Empty until the first collection finishes.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct StatsCache {
    pub workspaces: HashMap<WorkspaceId, WorkspaceStats>,
    /// Plan limits per provider account (not per tile or workspace).
    pub plans: Vec<Plan>,
    pub at: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub name: &'static str,
    pub limits: Vec<Limit>,
    /// Why there are no limits to show, when they could not be fetched.
    pub note: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct WorkspaceStats {
    pub agents: Vec<AgentStats>,
    /// Every MCP server enabled for at least one agent in the workspace.
    pub mcp: Vec<String>,
    /// Start of the oldest live harness, as unix seconds.
    pub started: Option<u64>,
}

/// An opencode conversation's prompt cache. `left_min` counts whole minutes
/// (so the stats only change, and redraw, once a minute); `None` is expired.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CacheTimer {
    pub ttl_min: u64,
    pub left_min: Option<u64>,
    /// Context a reply must re-read uncached once the cache is gone.
    pub context: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentStats {
    pub id: HarnessId,
    /// `None` when the agent reports no usage (pi) or its session data is
    /// not readable yet.
    pub usage: Option<Usage>,
    /// How full the context window is, from Claude's status line.
    pub context_percent: Option<f64>,
    /// opencode: the prompt cache's remaining life (see `CacheTimer`).
    pub cache: Option<CacheTimer>,
    pub mcp: Vec<String>,
    pub started: Option<u64>,
    /// Whether termden knows the harness's provider sessions. Claude tiles
    /// started without the SessionStart hook have none (a new tile tracks).
    pub tracked: bool,
}

impl WorkspaceStats {
    /// All token counters summed over the workspace's agents; the pane shows
    /// input + output, cached reads separately.
    pub fn usage(&self) -> Usage {
        let mut sum = Usage::default();
        for usage in self.agents.iter().filter_map(|agent| agent.usage) {
            sum.add(usage);
        }
        sum
    }

    pub fn agent(&self, id: HarnessId) -> Option<&AgentStats> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    pub fn age(&self) -> Option<u64> {
        self.started.map(age_now)
    }

    /// Whether any agent reported usage. A workspace whose tiles have not
    /// spoken yet has no totals, which is not the same as zero tokens.
    pub fn known(&self) -> bool {
        self.agents.iter().any(|agent| agent.usage.is_some())
    }
}

impl AgentStats {
    pub fn age(&self) -> Option<u64> {
        self.started.map(age_now)
    }
}

fn age_now(started: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| now.as_secs().saturating_sub(started))
        .unwrap_or(0)
}

/// Start collecting; one loop for the life of the app.
pub fn watch(cx: &mut Context<TermdenApp>) {
    cx.spawn(async move |this, cx| {
        // Claude transcripts are read incrementally; keep the readers here.
        let logs: Arc<Mutex<HashMap<String, ClaudeLog>>> = Arc::default();
        // opencode Go limits cost a process start; ask once a minute.
        let go: Arc<Mutex<GoCache>> = Arc::default();
        let oc: Arc<Mutex<OpenCodeCache>> = Arc::default();
        loop {
            let Ok(request) = this.update(cx, |this, _| this.stats_request()) else {
                break;
            };
            let (logs, go, oc) = (logs.clone(), go.clone(), oc.clone());
            let collected = cx
                .background_executor()
                .spawn(async move { collect(request, &logs, &go, &oc) })
                .await;
            let alive = this.update(cx, |this, cx| {
                this.stats.at = Some(Instant::now());
                let (workspaces, plans) = collected;
                if this.stats.workspaces != workspaces || this.stats.plans != plans {
                    this.stats.workspaces = workspaces;
                    this.stats.plans = plans;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
            Timer::after(REFRESH).await;
        }
    })
    .detach();
}

/// A cheap copy of what collection needs, taken on the UI thread.
pub struct Request {
    demo: bool,
    workspaces: Vec<RequestWorkspace>,
}

struct RequestWorkspace {
    id: WorkspaceId,
    agents: Vec<RequestAgent>,
}

struct RequestAgent {
    id: HarnessId,
    kind: HarnessKind,
    cwd: PathBuf,
}

impl TermdenApp {
    fn stats_request(&self) -> Request {
        Request {
            demo: self.mode == Mode::Demo,
            workspaces: self
                .workspaces
                .iter()
                .map(|workspace| RequestWorkspace {
                    id: workspace.id,
                    // Shells are the user's terminals; they use no tokens.
                    agents: workspace
                        .harnesses
                        .iter()
                        .filter(|harness| harness.kind != HarnessKind::Shell)
                        .map(|harness| RequestAgent {
                            id: harness.id,
                            kind: harness.kind,
                            cwd: termden_engine::engine::resolve_cwd(&workspace.path, &harness.cwd),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

type Collected = (HashMap<WorkspaceId, WorkspaceStats>, Vec<Plan>);

/// When opencode Go limits were last asked for, and the answer.
type GoCache = (Option<Instant>, Option<Result<Vec<Limit>, String>>);

/// Last good opencode answers. opencode's database is busy while it writes
/// and `opencode api` can time out; a failed read must not blank the pane.
#[derive(Default)]
struct OpenCodeCache {
    sessions: HashMap<HarnessId, Vec<String>>,
    usage: HashMap<String, stats::Usage>,
    /// Measured cache lifetime per model and when it was measured; the query
    /// reads the whole history, so it is repeated only now and then.
    ttl: HashMap<String, (Instant, u64)>,
}

/// The cache timer only matters once the context is big enough to cost.
const CACHE_MIN_TOKENS: u64 = 20_000;
const TTL_REFRESH: Duration = Duration::from_secs(30 * 60);

const GO_REFRESH: Duration = Duration::from_secs(60);

fn collect(
    request: Request,
    logs: &Mutex<HashMap<String, ClaudeLog>>,
    go: &Mutex<GoCache>,
    oc: &Mutex<OpenCodeCache>,
) -> Collected {
    if request.demo {
        return demo(&request);
    }
    // Claude limits come from the newest status line of any Claude tile.
    let mut claude: Option<ClaudeStatus> = None;
    // One tmux call for every harness: its session start time.
    let starts = crate::pty::session_starts();
    let mut out = HashMap::new();
    let mut active: Vec<String> = Vec::new();
    for workspace in &request.workspaces {
        let mut agents = Vec::new();
        let mut mcp: Vec<String> = Vec::new();
        let mut started: Option<u64> = None;
        for agent in &workspace.agents {
            let start = starts.get(&agent.id.raw()).copied();
            let since_ms = start.map_or(0, |start| start * 1000);
            // Every provider session the tile went through (`/clear`, `/new`),
            // so clearing a conversation does not erase what it cost.
            let sessions = match agent.kind {
                HarnessKind::ClaudeCode => stats::claude_sessions(agent.id),
                HarnessKind::OpenCode => {
                    let mut oc = oc.lock().unwrap_or_else(|error| error.into_inner());
                    let found = stats::opencode_sessions(agent.id, since_ms);
                    // Sessions only accumulate, so an empty or shorter answer
                    // is a failed read, not a forgotten session.
                    let known = oc.sessions.entry(agent.id).or_default();
                    if found.len() >= known.len() {
                        *known = found;
                    }
                    known.clone()
                }
                _ => Vec::new(),
            };
            let last_reply = (agent.kind == HarnessKind::OpenCode)
                .then(|| sessions.last())
                .flatten()
                .and_then(|session| stats::opencode_last_reply(session));
            // The same shape Claude's status line reports, from the model's
            // own context window rather than a fixed plan limit.
            let opencode_context_percent = last_reply.as_ref().and_then(|reply| {
                let limit = stats::opencode_context_limit(&reply.model)?;
                (limit > 0).then(|| (reply.context as f64 / limit as f64 * 100.).min(100.))
            });
            let cache = last_reply
                .filter(|reply| reply.context >= CACHE_MIN_TOKENS)
                .map(|reply| {
                    let known = oc
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .ttl
                        .get(&reply.model)
                        .filter(|(at, _)| at.elapsed() < TTL_REFRESH)
                        .map(|(_, ttl)| *ttl);
                    let ttl_ms = known.unwrap_or_else(|| {
                        let ttl = stats::cache_ttl_ms(&stats::opencode_gap_samples(&reply.model));
                        oc.lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .ttl
                            .insert(reply.model.clone(), (Instant::now(), ttl));
                        ttl
                    });
                    let left_ms = (reply.completed_ms + ttl_ms).saturating_sub(now_ms());
                    CacheTimer {
                        ttl_min: ttl_ms / 60_000,
                        left_min: (left_ms > 0).then(|| left_ms.div_ceil(60_000)),
                        context: reply.context,
                    }
                });
            let tracked = match agent.kind {
                HarnessKind::ClaudeCode => !sessions.is_empty(),
                HarnessKind::OpenCode => true,
                _ => false,
            };
            let usage = sessions
                .iter()
                .filter_map(|session| match agent.kind {
                    HarnessKind::ClaudeCode => {
                        active.push(session.clone());
                        let mut guard = logs.lock().unwrap_or_else(|error| error.into_inner());
                        let log = guard
                            .entry(session.clone())
                            .or_insert_with(|| ClaudeLog::new(session));
                        log.refresh();
                        log.found().then(|| log.usage())
                    }
                    _ => {
                        let mut oc = oc.lock().unwrap_or_else(|error| error.into_inner());
                        match stats::opencode_usage(session) {
                            Some(usage) => {
                                oc.usage.insert(session.clone(), usage);
                                Some(usage)
                            }
                            None => oc.usage.get(session).copied(),
                        }
                    }
                })
                .reduce(|mut sum, usage| {
                    sum.add(usage);
                    sum
                });
            let status = (agent.kind == HarnessKind::ClaudeCode)
                .then(|| stats::claude_status(agent.id))
                .flatten();
            if let Some(status) = status.as_ref().filter(|status| !status.limits.is_empty())
                && claude.as_ref().is_none_or(|newest| newest.at < status.at)
            {
                claude = Some(status.clone());
            }
            let agent_mcp = stats::mcp_servers(&agent.cwd, agent.id, agent.kind);
            for name in &agent_mcp {
                if !mcp.contains(name) {
                    mcp.push(name.clone());
                }
            }
            started = match (started, start) {
                (Some(oldest), Some(start)) => Some(oldest.min(start)),
                (oldest, None) => oldest,
                (None, start) => start,
            };
            agents.push(AgentStats {
                id: agent.id,
                usage,
                context_percent: status
                    .and_then(|status| status.context_percent)
                    .or(opencode_context_percent),
                cache,
                mcp: agent_mcp,
                started: start,
                tracked,
            });
        }
        mcp.sort();
        out.insert(
            workspace.id,
            WorkspaceStats {
                agents,
                mcp,
                started,
            },
        );
    }
    // A transcript reader holds every message id it saw; drop the ones whose
    // harness is gone so a long-lived app does not keep growing.
    if let Ok(mut logs) = logs.lock() {
        logs.retain(|session, _| active.contains(session));
    }
    let mut plans: Vec<Plan> = claude
        .map(|status| Plan {
            name: "Claude",
            limits: status.limits,
            note: None,
        })
        .into_iter()
        .collect();
    let opencode = request
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.agents)
        .any(|agent| agent.kind == HarnessKind::OpenCode);
    if opencode || stats::opencode_go_signed_in() {
        let mut go = go.lock().unwrap_or_else(|error| error.into_inner());
        if go.0.is_none_or(|at| at.elapsed() >= GO_REFRESH) {
            *go = (Some(Instant::now()), Some(stats::opencode_go_limits()));
        }
        match go.1.clone() {
            Some(Ok(limits)) => plans.push(Plan {
                name: "opencode Go",
                limits,
                note: None,
            }),
            Some(Err(note)) => plans.push(Plan {
                name: "opencode Go",
                limits: Vec::new(),
                note: Some(note),
            }),
            None => {}
        }
    }
    (out, plans)
}

pub(crate) fn short_minutes(minutes: u64) -> String {
    if minutes >= 60 {
        format!("{}h{:02}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_millis() as u64)
}

/// The demo fleet has no real sessions or transcripts; these keep every state
/// visible (an agent with no usage, an errored agent, plan limits).
fn demo(request: &Request) -> Collected {
    let usage = |id: u32| match id {
        1 => Some(Usage {
            input: 98_200,
            output: 12_400,
            cache_read: 620_000,
            cache_write: 24_000,
        }),
        2 => Some(Usage {
            input: 103_000,
            output: 8_900,
            cache_read: 380_000,
            cache_write: 0,
        }),
        4 => Some(Usage {
            input: 42_100,
            output: 6_200,
            cache_read: 210_000,
            cache_write: 8_000,
        }),
        5 => Some(Usage {
            input: 39_400,
            output: 4_100,
            cache_read: 150_000,
            cache_write: 0,
        }),
        6 => Some(Usage {
            input: 9_100,
            output: 700,
            cache_read: 30_000,
            cache_write: 0,
        }),
        7 => Some(Usage {
            input: 61_800,
            output: 7_300,
            cache_read: 340_000,
            cache_write: 12_000,
        }),
        _ => None,
    };
    let started = |id: u32| -> u64 {
        match id {
            1 => 8_040,
            2 => 2_460,
            3 => 10_920,
            4 => 1_080,
            5 => 3_960,
            6 => 300,
            7 => 12_720,
            8 => 6_600,
            _ => 3_600,
        }
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| now.as_secs())
        .unwrap_or(0);

    let mut out = HashMap::new();
    for workspace in &request.workspaces {
        let mut agents = Vec::new();
        let mut mcp: Vec<String> = Vec::new();
        let mut oldest: Option<u64> = None;
        for agent in &workspace.agents {
            let names: Vec<String> = match agent.kind {
                HarnessKind::ClaudeCode => ["github", "playwright", "termden"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                HarnessKind::OpenCode => ["fs", "termden"].into_iter().map(String::from).collect(),
                _ => Vec::new(),
            };
            for name in &names {
                if !mcp.contains(name) {
                    mcp.push(name.clone());
                }
            }
            let start = Some(now.saturating_sub(started(agent.id.raw())));
            oldest = match (oldest, start) {
                (Some(old), Some(start)) => Some(old.min(start)),
                (old, None) => old,
                (None, start) => start,
            };
            agents.push(AgentStats {
                id: agent.id,
                usage: usage(agent.id.raw()),
                context_percent: (agent.kind == HarnessKind::ClaudeCode)
                    .then(|| [38., 12., 71.][agent.id.raw() as usize % 3]),
                cache: (agent.kind == HarnessKind::OpenCode).then_some(CacheTimer {
                    ttl_min: 60,
                    left_min: Some(7),
                    context: 64_000,
                }),
                mcp: names,
                started: start,
                tracked: matches!(agent.kind, HarnessKind::ClaudeCode | HarnessKind::OpenCode),
            });
        }
        mcp.sort();
        out.insert(
            workspace.id,
            WorkspaceStats {
                agents,
                mcp,
                started: oldest,
            },
        );
    }
    let limit = |label, used_percent, resets_in| Limit {
        label,
        used_percent,
        resets_at: Some(now + resets_in),
    };
    let plans = vec![
        Plan {
            name: "Claude",
            limits: vec![
                limit("5h session", 42., 2 * 3600 + 180),
                limit("week", 18., 4 * 86_400 + 5 * 3600),
            ],
            note: None,
        },
        Plan {
            name: "opencode Go",
            limits: vec![
                limit("5h session", 86., 3_000),
                limit("week", 8., 5 * 86_400),
                limit("month", 4., 17 * 86_400),
            ],
            note: None,
        },
    ];
    (out, plans)
}

// ---------------------------------------------------------------- the pane

/// Width of the stats pane, not counting the gap around it: narrower in small
/// windows so the tiles keep room to work.
pub fn width(viewport_width: f32) -> f32 {
    (viewport_width * 0.25).clamp(260., 360.)
}

/// Plan limits on top (per account), then the active workspace: its total,
/// where the tokens went, and one row per agent. Shells use no tokens and are
/// not listed.
pub fn render(
    app: &TermdenApp,
    rect: crate::canvas::TRect,
    cx: &mut Context<TermdenApp>,
) -> AnyElement {
    let theme = &app.theme;
    let workspace = app.workspace(app.active);
    let stats = workspace.and_then(|workspace| app.stats.workspaces.get(&workspace.id));
    let agents: Vec<&Harness> = workspace
        .map(|workspace| {
            workspace
                .harnesses
                .iter()
                .filter(|harness| harness.kind != HarnessKind::Shell)
                .collect()
        })
        .unwrap_or_default();

    let content = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        // One scroll for everything but the header and MCP: short windows
        // must still reach the agents.
        .child(
            div()
                .id("stats-list")
                .track_scroll(&app.stats_scroll)
                .flex_1()
                .overflow_y_scroll()
                .child(limits(app))
                .children(workspace.map(|workspace| summary(workspace, stats, agents.len(), theme)))
                .child(
                    div()
                        .px(px(16.))
                        .pt(px(14.))
                        .child(label("AGENTS", theme))
                        .children(workspace.into_iter().flat_map(|workspace| {
                            agents.iter().enumerate().map(move |(index, harness)| {
                                agent_row(workspace, harness, stats, index, theme)
                            })
                        }))
                        .children(agents.is_empty().then(|| {
                            div()
                                .py(px(10.))
                                .text_size(theme.ui(9.5))
                                .text_color(theme.overlay)
                                .child("No agents in this workspace.")
                        })),
                ),
        )
        .child(mcp(stats.map_or(&[][..], |stats| &stats.mcp), theme))
        .into_any_element();
    crate::tile::screen_frame(
        app,
        termden_core::HarnessId::STATS,
        rect,
        "Usage",
        icons::STATS,
        content,
        cx,
    )
}

fn label(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_size(theme.ui(8.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.overlay)
        .child(text)
}

fn section(theme: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(px(16.))
        .py(px(14.))
        .border_b_1()
        .border_color(theme.text.opacity(0.06))
        .flex()
        .flex_col()
}

/// A rounded track with coloured parts; `parts` are fractions of the track.
fn bar(parts: &[(f32, Hsla)], height: f32, theme: &Theme) -> Div {
    div()
        .w_full()
        .h(px(height))
        .rounded(px(height / 2.))
        .bg(theme.text.opacity(0.08))
        .overflow_hidden()
        .flex()
        .children(
            parts
                .iter()
                .map(|&(part, color)| div().h_full().w(relative(part.clamp(0., 1.))).bg(color)),
        )
}

/// One block per provider account in use, each window a meter.
fn limits(app: &TermdenApp) -> AnyElement {
    let theme = &app.theme;
    let plans = &app.stats.plans;
    let now = now();

    section(theme)
        .gap(px(10.))
        .child(label("PLAN LIMITS", theme))
        .children(plans.iter().map(|plan| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(theme.ui(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.subtext)
                        .child(plan.name),
                )
                .children(plan.limits.iter().map(|limit| meter(limit, now, theme)))
                .children(plan.note.clone().map(|note| {
                    div()
                        .text_size(theme.ui(9.5))
                        .text_color(theme.yellow)
                        .child(note)
                }))
        }))
        .children(plans.is_empty().then(|| {
            div()
                .text_size(theme.ui(9.))
                .text_color(theme.overlay)
                .child(
                    "Claude reports limits only to tiles started by this version: open a \
                     new Claude tile. opencode Go shows once opencode is signed in to a Go plan.",
                )
        }))
        .into_any_element()
}

fn meter(limit: &Limit, now: u64, theme: &Theme) -> Div {
    // A window that has rolled over since the last report starts empty.
    let past = limit.resets_at.is_some_and(|at| at <= now);
    let used = if past { 0. } else { limit.used_percent };
    let color = match used {
        u if u >= 85. => theme.red,
        u if u >= 60. => theme.yellow,
        _ => theme.green,
    };
    let resets = match limit.resets_at {
        Some(_) if past => "reset".to_string(),
        Some(at) => reset_text(at, now),
        None => String::new(),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(theme.ui(10.))
                        .text_color(theme.text)
                        .child(limit.label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .font_family(theme.mono_font.clone())
                        .text_size(theme.ui(8.5))
                        .text_color(theme.overlay)
                        .child(resets),
                )
                .child(
                    div()
                        .font_family(theme.mono_font.clone())
                        .text_size(theme.ui(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(format!("{used:.0}%")),
                ),
        )
        .child(bar(&[(used as f32 / 100., color)], 6., theme))
}

/// `resets in 2h 03m` within a day, `resets Mon 09:00` later.
fn reset_text(at: u64, now: u64) -> String {
    if at - now < 86_400 {
        format!("resets in {}", short_age(at - now))
    } else {
        let tm = local(at);
        let time = format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        format!("resets {} {time}", DAYS[tm.tm_wday.rem_euclid(7) as usize])
    }
}

fn local(at: u64) -> libc::tm {
    // SAFETY: localtime_r only writes into the zeroed tm we pass.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(at as libc::time_t), &mut tm);
        tm
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| now.as_secs())
        .unwrap_or(0)
}

/// The workspace's name, its total and where the tokens went.
fn summary(
    workspace: &Workspace,
    stats: Option<&WorkspaceStats>,
    agents: usize,
    theme: &Theme,
) -> Div {
    let known = stats.is_some_and(WorkspaceStats::known);
    let usage = stats.map(WorkspaceStats::usage).unwrap_or_default();
    let mut meta = match agents {
        1 => "1 agent".to_string(),
        n => format!("{n} agents"),
    };
    if let Some(age) = stats.and_then(WorkspaceStats::age) {
        meta.push_str(&format!(" · up {}", short_age(age)));
    }
    let total = usage.total().max(1) as f32;
    let parts = [
        (usage.cache_read, theme.mauve, "cached"),
        (usage.fresh_input(), theme.blue, "in"),
        (usage.output, theme.green, "out"),
    ];

    section(theme)
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(dot(theme.accent(workspace.accent), 6.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme.ui(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(workspace.name.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(theme.ui(9.))
                        .text_color(theme.overlay)
                        .child(meta),
                ),
        )
        .child(
            div()
                .flex()
                // GPUI 0.2.2 does not honour baseline alignment: sit the label
                // on the number's baseline by hand.
                .items_end()
                .gap(px(8.))
                .child(
                    div()
                        .font_family(theme.mono_font.clone())
                        .text_size(theme.ui(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if known { theme.text } else { theme.overlay })
                        .child(if known {
                            short_tokens(usage.total())
                        } else {
                            "—".into()
                        }),
                )
                .child(
                    div()
                        .pb(theme.ui(4.))
                        .text_size(theme.ui(9.5))
                        .text_color(theme.overlay)
                        .child("tokens"),
                ),
        )
        .children(known.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(bar(
                    &parts.map(|(value, color, _)| (value as f32 / total, color.opacity(0.8))),
                    7.,
                    theme,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(12.))
                        .font_family(theme.mono_font.clone())
                        .text_size(theme.ui(8.5))
                        .children(parts.map(|(value, color, name)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(div().size(px(6.)).rounded(px(1.5)).bg(color))
                                .child(div().text_color(theme.subtext).child(short_tokens(value)))
                                .child(div().text_color(theme.overlay).child(name))
                        })),
                )
        }))
}

fn agent_row(
    workspace: &Workspace,
    harness: &Harness,
    stats: Option<&WorkspaceStats>,
    index: usize,
    theme: &Theme,
) -> Div {
    let agent = stats.and_then(|stats| stats.agent(harness.id));
    let usage = agent.and_then(|agent| agent.usage);
    let accent = theme.agent(harness.color.unwrap_or(workspace.accent));
    let mut detail = match usage {
        Some(usage) => format!(
            "in {} · out {}",
            short_tokens(usage.fresh_input()),
            short_tokens(usage.output)
        ),
        None if harness.kind == HarnessKind::Pi => "pi reports no usage".to_string(),
        None if agent.is_some_and(|agent| !agent.tracked) => {
            "restart the tile to track usage".to_string()
        }
        None => "no reply yet".to_string(),
    };
    if let Some(age) = agent.and_then(AgentStats::age) {
        detail.push_str(&format!(" · up {}", short_age(age)));
    }
    if let Some(cache) = agent.and_then(|agent| agent.cache) {
        detail.push_str(&match cache.left_min {
            Some(left) => format!(" · cache {} left", short_minutes(left)),
            None => " · cache cold".to_string(),
        });
    }
    let context = agent.and_then(|agent| agent.context_percent);
    let mono = theme.mono_font.clone();

    div()
        .py(px(11.))
        .when(index > 0, |row| {
            row.border_t_1().border_color(theme.text.opacity(0.05))
        })
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(kind_badge(harness.kind, theme))
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(140.))
                        .truncate()
                        .text_size(theme.ui(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent)
                        .child(harness.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme.ui(9.))
                        .text_color(theme.overlay)
                        .child(harness.tag.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono.clone())
                        .text_size(theme.ui(10.))
                        .text_color(theme.subtext)
                        .child(usage.map_or(String::new(), |usage| short_tokens(usage.total()))),
                ),
        )
        .children(context.map(|percent| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .font_family(mono.clone())
                .text_size(theme.ui(8.5))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.overlay)
                        .child("context"),
                )
                .child(div().flex_1().child(bar(
                    &[(percent as f32 / 100., theme.peach)],
                    5.,
                    theme,
                )))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(30.))
                        .flex()
                        .justify_end()
                        .text_color(theme.subtext)
                        .child(format!("{percent:.0}%")),
                )
        }))
        .child(
            div()
                .truncate()
                .font_family(mono)
                .text_size(theme.ui(8.5))
                .text_color(theme.overlay)
                .child(detail),
        )
}

fn mcp(servers: &[String], theme: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(px(16.))
        .py(px(12.))
        .border_t_1()
        .border_color(theme.text.opacity(0.06))
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(label("MCP SERVERS", theme))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(servers.iter().map(|name| {
                    div()
                        .h(px(18.))
                        .px(px(7.))
                        .rounded(px(4.))
                        .bg(theme.text.opacity(0.07))
                        .flex()
                        .items_center()
                        .font_family(theme.mono_font.clone())
                        .text_size(theme.ui(8.5))
                        .text_color(theme.subtext)
                        .child(name.clone())
                }))
                .children(servers.is_empty().then(|| {
                    div()
                        .text_size(theme.ui(8.5))
                        .text_color(theme.overlay)
                        .child("none")
                })),
        )
}
