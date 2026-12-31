use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::term::TermMode;
use gpui::{
    AnyElement, ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, ScrollHandle, ScrollWheelEvent, Timer, Window, div, font,
    prelude::*, px,
};
use termden_core::{
    AppState, Config, DropZone, Harness, HarnessId, HarnessKind, LayoutNode, Workspace, WorkspaceId,
};
use termden_engine::{Engine, Mode as EngineMode};

use crate::actions::Backend;
use crate::canvas::{self, TRect};
use crate::control;
use crate::mock;
use crate::panel;
use crate::pty::{self, Attach, Listener, Session};
use crate::theme::Theme;
use crate::tile;
use crate::widgets::{dot, hspacer, kind_badge};

#[derive(Clone, Copy)]
pub struct DragState {
    pub harness: HarnessId,
    pub start: Point<Pixels>,
    pub pos: Point<Pixels>,
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Mock fleet for screenshots; only shell tiles are live; nothing saved.
    Demo,
    /// The real thing: persisted state, control socket, reload on rebuild.
    Live,
    /// Read-only twin of a Live instance (same state file, same tmux server)
    /// used by `termdenctl screenshot` to render it headlessly.
    Mirror,
}

pub use termden_core::Activity;

/// GPUI's keystroke as the engine's key (`pty::key_bytes` takes that).
pub fn key_of(keystroke: &gpui::Keystroke) -> pty::Key {
    let m = &keystroke.modifiers;
    pty::Key {
        key: keystroke.key.clone(),
        key_char: keystroke.key_char.clone(),
        modifiers: pty::Modifiers {
            control: m.control,
            alt: m.alt,
            shift: m.shift,
            platform: m.platform,
        },
    }
}

pub struct TermdenApp {
    pub mode: Mode,
    pub config: Config,
    pub theme: Theme,
    pub workspaces: Vec<Workspace>,
    pub layouts: HashMap<WorkspaceId, LayoutNode>,
    pub active: WorkspaceId,
    pub focused: Option<HarnessId>,
    pub mail: Vec<termden_core::Mail>,
    /// Where workspace and harness changes go (`actions.rs`).
    pub backend: Backend,
    /// When the engine last heard that the user typed into a tile, and the
    /// draft size it was told.
    pub typed_at: HashMap<HarnessId, (Instant, u32)>,
    pub drag: Option<DragState>,
    pub drop_target: Option<(HarnessId, DropZone)>,
    /// Bumped on a timer; drives spinners and the cursor blink.
    pub tick: u64,
    /// Something visible changed since the last frame (terminal output, a
    /// status); the tick only redraws when this is set or something animates.
    pub(crate) redraw: bool,
    last_event_draw: Instant,
    /// A title bar is wanted but the desktop draws none (GNOME): show our own
    /// window buttons, and resize edges unless tiled or maximized.
    /// `Some(maximized)`; updated every render.
    pub own_chrome: Option<bool>,
    /// The window is snapped/maximized by the compositor (no resize edges).
    pub tiled: bool,
    /// The window manager can draw a title bar (`decorations.rs`).
    pub server_decorations: bool,
    /// The window's tmux clients, keyed by harness: they draw and take keys.
    /// The engine owns the sessions; these only attach.
    pub sessions: HashMap<HarnessId, Session>,
    /// When an exited client last tried to attach again.
    reattach_at: Instant,
    /// Keyboard focus for the whole window; keys go to the focused harness.
    pub focus: FocusHandle,
    pub activity: Vec<Activity>,
    pub activity_scroll: ScrollHandle,
    pub activity_smooth: crate::widgets::SmoothScroll,
    /// Set when a line is logged; the feed then scrolls to the newest on render.
    pub activity_stick: std::cell::Cell<bool>,
    /// Workspace whose "add harness" picker is open.
    pub adding: Option<WorkspaceId>,
    /// Right-click menu: workspace and window position of the click.
    pub ws_menu: Option<(WorkspaceId, (f32, f32))>,
    pub agent_menu: Option<(HarnessId, (f32, f32))>,
    pub menu_closing: Option<(crate::panel::MenuTarget, (f32, f32), Instant)>,
    /// Workspace awaiting a second click to confirm removal.
    pub confirm_remove: Option<(WorkspaceId, Instant)>,
    pub unloaded_open: bool,
    /// Harness whose close was requested once; a second request within a few
    /// seconds kills it.
    pub confirm_close: Option<(HarnessId, Instant)>,
    /// Tile shown over the whole canvas (active workspace only).
    pub zoomed: Option<HarnessId>,
    /// Split divider being dragged.
    pub resizing: Option<canvas::Divider>,
    /// Crossing dividers dragged along when a junction was pressed.
    pub resizing_extra: Vec<canvas::Divider>,
    /// Dragging the edge of the left panel.
    pub panel_resizing: bool,
    /// Auto-hide sidebar currently slid out because the pointer is on it.
    pub sidebar_peek: bool,
    /// 0 = hidden, 1 = fully slid out; eased toward `sidebar_peek` each frame.
    pub sidebar_anim: f32,
    pub sidebar_anim_at: Instant,
    pub settings_open: bool,
    pub update_status: Option<&'static str>,
    /// Theme chooser in settings (`None` = collapsed to one row).
    pub theme_browser: Option<crate::settings::ThemeBrowser>,
    pub theme_scroll: ScrollHandle,
    pub theme_smooth: crate::widgets::SmoothScroll,
    /// List row to bring into view once the theme panel has laid out (GPUI
    /// can only scroll to rows it has measured).
    pub theme_scroll_to: std::cell::Cell<Option<usize>>,
    /// A rebuilt binary or an agent asked for a restart; the sidebar offers
    /// it and the user confirms (`request_restart`).
    pub restart_pending: Option<String>,
    pub popups: [crate::popup::PopupPos; 2],
    /// Results agents shared with the user, newest last (`showcase.rs`).
    pub showcases: Vec<termden_core::Showcase>,
    /// Absolute tile rects of the active workspace, from the last frame.
    pub tile_rects: Vec<(HarnessId, TRect)>,
    pub viewport: (f32, f32),
    /// Terminal cell size in px, measured from the mono font.
    pub cell: (f32, f32),
    /// Tile and button of an in-progress terminal mouse press.
    mouse_press: Option<(HarnessId, u8, (u16, u16))>,
    /// Link under the pointer while ctrl is held: (tile, row, start col, cells).
    hover_url: Option<(HarnessId, u16, u16, u16)>,
    /// Newer release tag offered in the footer (`update.rs`).
    pub update: Option<crate::update::Update>,
    pub update_open: bool,
    /// The phone asked for this update: restart into it once installed,
    /// since nobody is at the PC to press Restart.
    pub update_remote: bool,
    /// What the last background-service toggle did, or its error.
    pub service_note: Option<String>,
    /// Per-workspace token/MCP/uptime numbers (`stats.rs`), refreshed on the
    /// background executor.
    pub stats: crate::stats::StatsCache,
    /// Whether the stats pane is showing (persisted in the config).
    pub stats_scroll: ScrollHandle,
    scroll_lines: f32,
    /// Our own binary and its mtime at startup, for reload-on-rebuild.
    pub(crate) exe: Option<(PathBuf, SystemTime)>,
}

impl TermdenApp {
    pub fn new(config: Config, mode: Mode, cx: &mut Context<Self>) -> Self {
        let theme = Theme::for_id(&config.theme.0, &config);

        let (backend, state) = match mode {
            Mode::Demo => {
                let mut state = mock::build();
                mock::seed_activity(&mut state.activity);
                let engine = Engine::new(EngineMode::Demo, state);
                let state = engine.snapshot();
                (Backend::Local(Box::new(engine)), state)
            }
            Mode::Live | Mode::Mirror => {
                if mode == Mode::Live
                    && let Err(error) = termden_engine::daemon::ensure()
                {
                    eprintln!("termden: {error}");
                }
                let mut backend = Backend::Daemon;
                // Without a daemon, a mirror still draws the saved state.
                let state = backend
                    .snapshot()
                    .or_else(AppState::load)
                    .unwrap_or_default();
                (backend, state)
            }
        };
        let active = state
            .active
            .filter(|id| state.workspaces.iter().any(|w| w.id == *id))
            .or(state.workspaces.first().map(|w| w.id))
            .unwrap_or(WorkspaceId::new(0));

        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(120)).await;
                let updated = this.update(cx, |this, cx| this.on_tick(cx));
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        if mode == Mode::Live {
            control::listen(cx);
            crate::choices::listen(cx);
            Self::watch_updates(cx);
        }
        if mode != Mode::Demo {
            Self::watch_engine(mode, cx);
        }
        crate::stats::watch(cx);

        let exe = (mode == Mode::Live)
            .then(|| {
                let path = std::env::current_exe().ok()?;
                let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
                Some((path, mtime))
            })
            .flatten();

        let mut workspaces = state.workspaces;
        termden_core::assign_agent_colors(&mut workspaces);
        let mut app = Self {
            mode,
            config,
            theme,
            workspaces,
            layouts: state.layouts,
            active,
            focused: state.focused,
            mail: state.mail,
            backend,
            typed_at: HashMap::new(),
            drag: None,
            drop_target: None,
            tick: 0,
            redraw: true,
            last_event_draw: Instant::now(),
            own_chrome: None,
            tiled: false,
            server_decorations: true,
            sessions: HashMap::new(),
            reattach_at: Instant::now(),
            focus: cx.focus_handle(),
            activity: state.activity,
            activity_scroll: ScrollHandle::new(),
            activity_smooth: Default::default(),
            activity_stick: std::cell::Cell::new(true),
            adding: None,
            ws_menu: None,
            agent_menu: None,
            menu_closing: None,
            confirm_remove: None,
            unloaded_open: false,
            confirm_close: None,
            zoomed: None,
            resizing: None,
            resizing_extra: Vec::new(),
            panel_resizing: false,
            sidebar_peek: false,
            sidebar_anim: 0.0,
            sidebar_anim_at: Instant::now(),
            settings_open: false,
            update_status: None,
            theme_browser: None,
            theme_scroll: ScrollHandle::new(),
            theme_smooth: Default::default(),
            theme_scroll_to: Default::default(),
            restart_pending: None,
            popups: Default::default(),
            showcases: state.showcases,
            tile_rects: Vec::new(),
            viewport: (0.0, 0.0),
            cell: (7.2, 19.0),
            mouse_press: None,
            hover_url: None,
            update: None,
            update_open: false,
            update_remote: false,
            service_note: None,
            stats: Default::default(),
            stats_scroll: ScrollHandle::new(),
            scroll_lines: 0.0,
            exe,
        };
        if mode == Mode::Demo {
            app.set_screen(HarnessId::STATS, true);
        }
        app
    }

    /// The daemon's state as it changes: one JSON line per change on a
    /// `watch` connection. When the daemon goes away (a new build replaced
    /// it), start one again and reconnect.
    fn watch_engine(mode: Mode, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded::<AppState>();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader, Write};
            loop {
                if let Ok(mut stream) =
                    std::os::unix::net::UnixStream::connect(termden_core::state::control_socket())
                    && writeln!(stream, "watch").is_ok()
                {
                    for line in BufReader::new(stream).lines() {
                        let Ok(line) = line else { break };
                        if let Ok(state) = serde_json::from_str(&line)
                            && tx.send_blocking(state).is_err()
                        {
                            return;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
                if mode == Mode::Live {
                    let _ = termden_engine::daemon::ensure();
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(state) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    this.apply_state(state);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Record window size and cell metrics; only a render has a `Window`.
    fn measure(&mut self, window: &mut Window) {
        let viewport = window.viewport_size();
        self.viewport = (f32::from(viewport.width), f32::from(viewport.height));
        let text = window.text_system();
        let font_id = text.resolve_font(&font(self.theme.mono_font.clone()));
        let cell_w = text
            .advance(font_id, px(self.theme.term_font), 'm')
            .map(|size| f32::from(size.width))
            .unwrap_or(7.2);
        self.cell = (cell_w, self.theme.term_line);
    }

    fn viewport_size(&self) -> gpui::Size<Pixels> {
        gpui::size(px(self.viewport.0), px(self.viewport.1))
    }

    /// Where the tiling canvas sits in this window, excluding the panel.
    pub fn canvas_rect(&self) -> TRect {
        canvas::canvas_rect(&self.config, self.viewport_size())
    }

    /// Every tile of a workspace laid out on the canvas, ignoring zoom.
    pub fn layout_tiles(&self, ws: WorkspaceId) -> Vec<(HarnessId, TRect)> {
        let rect = self.canvas_rect();
        self.layouts
            .get(&ws)
            .map(|layout| canvas::layout_rects(layout, rect, self.config.gap))
            .unwrap_or_default()
    }

    /// The tiles actually drawn: just the zoomed one, if any. Rendering,
    /// sessions and drop hit-testing all use this.
    pub fn visible_tiles(&self, ws: WorkspaceId) -> Vec<(HarnessId, TRect)> {
        let zoomed = self.zoomed.filter(|id| {
            ws == self.active && self.layouts.get(&ws).is_some_and(|l| l.contains(*id))
        });
        match zoomed {
            Some(id) => vec![(id, self.canvas_rect())],
            None => self.layout_tiles(ws),
        }
    }

    pub fn toggle_zoom(&mut self) {
        self.zoomed = match (self.zoomed, self.focused) {
            (Some(_), _) => None,
            (None, focused) => focused,
        };
    }

    /// Close on the second request (button or shortcut) within 3 seconds.
    pub fn request_close(&mut self, id: HarnessId) {
        match self.confirm_close {
            Some((armed, at)) if armed == id && at.elapsed() < Duration::from_secs(3) => {
                self.confirm_close = None;
                self.close_harness(id);
            }
            _ => self.confirm_close = Some((id, Instant::now())),
        }
    }

    pub fn remove_armed(&self, id: WorkspaceId) -> bool {
        self.confirm_remove
            .is_some_and(|(armed, at)| armed == id && at.elapsed() < Duration::from_secs(3))
    }

    pub fn close_armed(&self, id: HarnessId) -> bool {
        self.confirm_close
            .is_some_and(|(armed, at)| armed == id && at.elapsed() < Duration::from_secs(3))
    }

    /// Focus the nearest tile in a direction (by tile centres).
    fn focus_direction(&mut self, dx: f32, dy: f32) {
        let tiles = self.layout_tiles(self.active);
        let Some(from) = self
            .focused
            .and_then(|f| tiles.iter().find(|(id, _)| *id == f))
            .map(|(_, r)| *r)
        else {
            if let Some((id, _)) = tiles.first() {
                self.focus_harness(*id);
            }
            return;
        };
        let centre = |r: &TRect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (fx, fy) = centre(&from);
        let best = tiles
            .iter()
            .filter_map(|(id, rect)| {
                let (x, y) = centre(rect);
                let (vx, vy) = (x - fx, y - fy);
                let along = vx * dx + vy * dy;
                // Ahead of us, and more ahead than sideways.
                (along > 1.0 && along >= (vx * dy - vy * dx).abs() * 0.5)
                    .then(|| (*id, along + (vx * dy - vy * dx).abs() * 2.0))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, _)) = best {
            self.focus_harness(id);
        }
    }

    fn cycle_workspace(&mut self, step: isize) {
        let len = self.workspaces.len() as isize;
        if len == 0 {
            return;
        }
        let index = self
            .workspaces
            .iter()
            .position(|w| w.id == self.active)
            .unwrap_or(0) as isize;
        let next = self.workspaces[(index + step).rem_euclid(len) as usize].id;
        self.activate_workspace(next);
    }

    /// Spawn sessions for visible tiles and keep every visible grid sized to
    /// its tile. Runs every frame and every tick (a window hidden on another
    /// workspace gets no frames, but harnesses added over the control socket
    /// must still start). Resizes are no-ops when unchanged.
    pub fn sync_sessions(&mut self, cx: &mut Context<Self>) {
        if self.viewport.0 <= 0.0 {
            return;
        }
        let cell = self.cell;
        self.tile_rects = self.visible_tiles(self.active);
        // A client attached before tmux had the session (a harness just
        // added), or whose harness was restarted: attach again once the
        // session is there.
        if self.sessions.values().any(|s| s.exited)
            && self.reattach_at.elapsed() >= Duration::from_secs(2)
        {
            self.reattach_at = Instant::now();
            let running = pty::session_starts();
            self.sessions
                .retain(|id, s| !s.exited || !running.contains_key(&id.raw()));
        }

        // Hidden tiles (other workspaces, behind a zoom) stay attached and
        // sized to their own layout so `screen`/`send` work on them too. The
        // demo keeps to what is on screen.
        let mut tiles = self.tile_rects.clone();
        if self.mode != Mode::Demo {
            for ws in self
                .workspaces
                .iter()
                .filter(|w| !w.unloaded)
                .map(|w| w.id)
                .collect::<Vec<_>>()
            {
                for (id, rect) in self.layout_tiles(ws) {
                    if !tiles.iter().any(|(t, _)| *t == id) {
                        tiles.push((id, rect));
                    }
                }
            }
        }

        for (id, rect) in tiles {
            let (cols, rows) = tile::grid_size(rect, cell);
            if let Some(session) = self.sessions.get_mut(&id) {
                session.resize(cols, rows, cell);
                continue;
            }
            let Some((workspace, harness)) = self.harness(id) else {
                continue;
            };
            if self.mode == Mode::Demo && harness.kind != HarnessKind::Shell {
                continue;
            }
            let cwd = termden_engine::engine::resolve_cwd(&workspace.path, &harness.cwd);
            let (tx, events) = async_channel::unbounded();
            let listener = Listener::new(move |event| {
                let _ = tx.try_send(event);
            });
            match Session::spawn(id, cwd, None, Attach::View, cols, rows, cell, listener) {
                Ok(session) => {
                    self.sessions.insert(id, session);
                    cx.spawn(async move |this, cx| {
                        while let Ok(event) = events.recv().await {
                            let alive = this.update(cx, |this, cx| {
                                this.on_term_event(id, event, cx);
                            });
                            if alive.is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                Err(error) => {
                    eprintln!("termden: could not attach to harness {}: {error}", id.raw());
                }
            }
        }
    }

    fn on_term_event(&mut self, id: HarnessId, event: TermEvent, cx: &mut Context<Self>) {
        // Output in a tile that is not on screen changes nothing visible.
        // Redraws are capped at ~30fps; the tick draws what was held back.
        if !matches!(event, TermEvent::Wakeup) || self.tile_rects.iter().any(|(t, _)| *t == id) {
            self.redraw = true;
            if self.last_event_draw.elapsed() >= Duration::from_millis(33) {
                self.last_event_draw = Instant::now();
                self.redraw = false;
                cx.notify();
            }
        }
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        match event {
            TermEvent::Wakeup => session.last_output = Instant::now(),
            TermEvent::PtyWrite(text) => session.write(text.into_bytes()),
            TermEvent::Title(title) => session.title = title,
            TermEvent::ResetTitle => session.title.clear(),
            TermEvent::ClipboardStore(_, text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            // Statuses, bells and exits are the engine's to report; this
            // client only stops drawing.
            TermEvent::ChildExit(_) => session.exited = true,
            _ => {}
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let keystroke = &event.keystroke;
        let m = &keystroke.modifiers;
        if self.update_open {
            if keystroke.key == "escape" {
                self.update_open = false;
            }
            return true;
        }
        if self.settings_open {
            if self.theme_browser.is_some() {
                self.theme_browser_key(keystroke);
            } else if keystroke.key == "escape" {
                self.settings_open = false;
            }
            return true;
        }
        if m.control && m.shift {
            match keystroke.key.as_str() {
                "v" => {
                    let text = cx.read_from_clipboard().and_then(|item| item.text());
                    if let (Some(text), Some(session)) = (text, self.focused_session()) {
                        session.paste(&text);
                    }
                    return true;
                }
                "," => {
                    self.settings_open = true;
                    return true;
                }
                "t" => {
                    self.add_harness(self.active, HarnessKind::Shell);
                    return true;
                }
                "w" => {
                    if let Some(id) = self.focused {
                        self.request_close(id);
                    }
                    return true;
                }
                "z" => {
                    self.toggle_zoom();
                    return true;
                }
                "=" | "+" => {
                    self.set_font_size(self.config.font_size + 1.0);
                    return true;
                }
                "-" | "_" => {
                    self.set_font_size(self.config.font_size - 1.0);
                    return true;
                }
                "0" | ")" => {
                    self.set_font_size(Config::default().font_size);
                    return true;
                }
                "left" | "h" => {
                    self.focus_direction(-1.0, 0.0);
                    return true;
                }
                "right" | "l" => {
                    self.focus_direction(1.0, 0.0);
                    return true;
                }
                "up" | "k" => {
                    self.focus_direction(0.0, -1.0);
                    return true;
                }
                "down" | "j" => {
                    self.focus_direction(0.0, 1.0);
                    return true;
                }
                "pageup" => {
                    self.cycle_workspace(-1);
                    return true;
                }
                "pagedown" => {
                    self.cycle_workspace(1);
                    return true;
                }
                "r" if self.mode == Mode::Live => {
                    self.reload();
                    return true;
                }
                // Copy happens on mouse release (tmux selection -> OSC 52);
                // never let the shortcut leak through as ^C.
                "c" => return true,
                _ => {}
            }
        }

        let Some(session) = self.focused_session() else {
            return false;
        };
        if session.exited {
            // Enter on an exited tile starts it again.
            if keystroke.key == "enter" && !m.modified() {
                if let Some(id) = self.focused {
                    self.restart_harness(id);
                }
                return true;
            }
            return false;
        }
        let app_cursor = session.term.lock().mode().contains(TermMode::APP_CURSOR);
        let Some(bytes) = pty::key_bytes(&key_of(keystroke), app_cursor) else {
            return false;
        };
        let clearing = keystroke.key == "enter" && !m.modified() && session.cursor_line_is_clear();
        session.input(bytes);
        if let Some(id) = self.focused {
            self.note_typed(id);
            if clearing {
                self.reset_identity(id);
            }
        }
        true
    }

    fn focused_session(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(&self.focused?)
    }

    /// Grid cell under a window position, clamped to the tile.
    fn cell_at(&self, id: HarnessId, position: Point<Pixels>) -> Option<(u16, u16)> {
        let (_, rect) = self.tile_rects.iter().find(|(tile, _)| *tile == id)?;
        let session = self.sessions.get(&id)?;
        let (x, y) = tile::content_origin(*rect, session.rows, self.cell.1);
        let col = ((f32::from(position.x) - x) / self.cell.0).max(0.0) as u16;
        let row = ((f32::from(position.y) - y) / self.cell.1).max(0.0) as u16;
        Some((
            col.min(session.cols.saturating_sub(1)),
            row.min(session.rows.saturating_sub(1)),
        ))
    }

    /// Track the link a ctrl+click would open, for the hover underline.
    fn update_hover_url(&mut self, ctrl: bool, position: Point<Pixels>) {
        let (x, y) = (f32::from(position.x), f32::from(position.y));
        self.hover_url = ctrl
            .then(|| self.tile_rects.iter().find(|(_, r)| r.contains(x, y)))
            .flatten()
            .and_then(|&(id, _)| {
                let (col, row) = self.cell_at(id, position)?;
                let (start, len, _) = self.sessions.get(&id)?.url_at(col, row)?;
                Some((id, row, start, len))
            });
    }

    /// Underline (and hand cursor) over the hovered link.
    fn hover_url_element(&self) -> Option<AnyElement> {
        let (id, row, start, len) = self.hover_url?;
        let (_, rect) = self.tile_rects.iter().find(|(tile, _)| *tile == id)?;
        let session = self.sessions.get(&id)?;
        let (x, y) = tile::content_origin(*rect, session.rows, self.cell.1);
        Some(
            div()
                .id("hover-url")
                .absolute()
                .left(px(x + f32::from(start) * self.cell.0))
                .top(px(y + f32::from(row) * self.cell.1))
                .w(px(f32::from(len) * self.cell.0))
                .h(px(self.cell.1))
                .border_b_1()
                .border_color(self.theme.blue)
                .cursor_pointer()
                .into_any_element(),
        )
    }

    /// Ctrl+click: open the URL under the pointer instead of clicking into tmux.
    pub fn open_url_at(&self, id: HarnessId, position: Point<Pixels>) -> bool {
        let Some(url) = self
            .cell_at(id, position)
            .and_then(|(col, row)| self.sessions.get(&id)?.url_at(col, row))
            .map(|(_, _, url)| url)
        else {
            return false;
        };
        if let Ok(mut child) = std::process::Command::new("xdg-open").arg(url).spawn() {
            std::thread::spawn(move || child.wait());
        }
        true
    }

    pub fn terminal_mouse_down(
        &mut self,
        id: HarnessId,
        button: MouseButton,
        position: Point<Pixels>,
    ) {
        let code = match button {
            MouseButton::Left => pty::MOUSE_LEFT,
            MouseButton::Middle => pty::MOUSE_MIDDLE,
            MouseButton::Right => pty::MOUSE_RIGHT,
            _ => return,
        };
        let Some(cell) = self.cell_at(id, position) else {
            return;
        };
        if let Some(session) = self.sessions.get_mut(&id) {
            session.mouse(code, cell.0, cell.1, true);
            self.mouse_press = Some((id, code, cell));
        }
    }

    pub fn terminal_mouse_drag(&mut self, position: Point<Pixels>) {
        let Some((id, code, last)) = self.mouse_press else {
            return;
        };
        let Some(cell) = self.cell_at(id, position) else {
            return;
        };
        if cell == last {
            return;
        }
        if let Some(session) = self.sessions.get_mut(&id) {
            if session.wants_drag() {
                session.mouse(code | pty::MOUSE_DRAG, cell.0, cell.1, true);
            }
        }
        self.mouse_press = Some((id, code, cell));
    }

    pub fn terminal_mouse_up(&mut self, position: Point<Pixels>) {
        let Some((id, code, last)) = self.mouse_press.take() else {
            return;
        };
        let cell = self.cell_at(id, position).unwrap_or(last);
        if let Some(session) = self.sessions.get_mut(&id) {
            session.mouse(code, cell.0, cell.1, false);
        }
    }

    pub fn terminal_scroll(&mut self, id: HarnessId, event: &ScrollWheelEvent) {
        let Some(cell) = self.cell_at(id, event.position) else {
            return;
        };
        let line = px(self.cell.1);
        self.scroll_lines += f32::from(event.delta.pixel_delta(line).y) / self.cell.1;
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        // tmux scrolls several lines per wheel report; one report per line
        // of accumulated delta keeps trackpads and wheels both usable.
        while self.scroll_lines.abs() >= 1.0 {
            let up = self.scroll_lines > 0.0;
            session.mouse(
                if up { pty::WHEEL_UP } else { pty::WHEEL_DOWN },
                cell.0,
                cell.1,
                true,
            );
            self.scroll_lines -= self.scroll_lines.signum();
        }
    }

    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }

    pub fn harness(&self, id: HarnessId) -> Option<(&Workspace, &Harness)> {
        self.workspaces
            .iter()
            .find_map(|workspace| workspace.harness(id).map(|harness| (workspace, harness)))
    }

    pub fn screen_on(&self, screen: HarnessId) -> bool {
        self.layouts
            .get(&self.active)
            .is_some_and(|l| l.contains(screen))
    }

    /// Open the activity or stats screen beside the focused tile, or close it.
    pub fn toggle_screen(&mut self, screen: HarnessId, cx: &mut Context<Self>) {
        self.set_screen(screen, !self.screen_on(screen));
        cx.notify();
    }

    pub fn set_screen(&mut self, screen: HarnessId, open: bool) {
        let active = self.active;
        if self.screen_on(screen) == open {
            return;
        }
        if !open {
            if let Some(layout) = self.layouts.get_mut(&active)
                && !layout.remove(screen)
            {
                self.layouts.remove(&active);
            }
            if self.focused == Some(screen) {
                self.focused = self.layouts.get(&active).and_then(|l| l.first_leaf());
            }
            self.zoomed = self.zoomed.filter(|id| *id != screen);
        } else {
            self.activity_stick.set(true);
            let tiles = self.layout_tiles(active);
            let wanted = crate::stats::width(self.viewport.0);
            match self.layouts.get_mut(&active) {
                Some(layout) => {
                    let target = self
                        .focused
                        .filter(|f| layout.contains(*f))
                        .or_else(|| layout.first_leaf());
                    if let Some(target) = target {
                        layout.split_at(target, screen, termden_core::DropZone::Right);
                        let width = tiles
                            .iter()
                            .find(|(id, _)| *id == target)
                            .map_or(1.0, |(_, rect)| rect.w);
                        layout.set_share(screen, (wanted / width).min(0.5));
                    }
                }
                None => {
                    self.layouts.insert(active, LayoutNode::leaf(screen));
                }
            }
            self.focused = Some(screen);
        }
        self.save();
    }

    pub fn activate_workspace(&mut self, id: WorkspaceId) {
        self.command(&format!("activate {}", id.raw()));
    }

    pub fn focus_harness(&mut self, id: HarnessId) {
        if self.zoomed.is_some() && !id.is_screen() {
            self.zoomed = Some(id);
        }
        self.command(&format!("focus {}", id.raw()));
    }

    pub fn set_font_size(&mut self, size: f32) {
        self.config.font_size = size.clamp(8.0, 24.0);
        self.theme = Theme::for_id(&self.config.theme.0, &self.config);
        if let Err(error) = self.config.save() {
            eprintln!("termden: could not save config: {error}");
        }
    }

    /// Switch the title bar setting and apply it to the open window.
    pub fn set_sidebar(&mut self, sidebar: termden_core::Sidebar) {
        self.config.sidebar = sidebar;
        self.sidebar_peek = false;
        if let Err(error) = self.config.save() {
            eprintln!("termden: could not save config: {error}");
        }
    }

    pub fn set_title_bar(&mut self, title_bar: termden_core::TitleBar, window: &Window) {
        self.config.title_bar = title_bar;
        window.request_decorations(if title_bar.wanted() && self.server_decorations {
            gpui::WindowDecorations::Server
        } else {
            gpui::WindowDecorations::Client
        });
        if let Err(error) = self.config.save() {
            eprintln!("termden: could not save config: {error}");
        }
    }

    /// Invisible strips along the window border that resize it, for desktops
    /// that leave that to the app (see `own_chrome`).
    fn resize_edges(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use gpui::{CursorStyle, ResizeEdge};
        if self.own_chrome != Some(false) || self.tiled {
            return Vec::new();
        }
        const T: f32 = 6.0; // grab thickness
        const C: f32 = 14.0; // corner size
        [
            (ResizeEdge::Top, CursorStyle::ResizeUpDown),
            (ResizeEdge::Bottom, CursorStyle::ResizeUpDown),
            (ResizeEdge::Left, CursorStyle::ResizeLeftRight),
            (ResizeEdge::Right, CursorStyle::ResizeLeftRight),
            (ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight),
            (ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight),
            (ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft),
            (ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (edge, cursor))| {
            let strip = div().id(("resize-edge", i)).absolute().cursor(cursor);
            let strip = match edge {
                ResizeEdge::Top => strip.top_0().left(px(C)).right(px(C)).h(px(T)),
                ResizeEdge::Bottom => strip.bottom_0().left(px(C)).right(px(C)).h(px(T)),
                ResizeEdge::Left => strip.left_0().top(px(C)).bottom(px(C)).w(px(T)),
                ResizeEdge::Right => strip.right_0().top(px(C)).bottom(px(C)).w(px(T)),
                ResizeEdge::TopLeft => strip.top_0().left_0().size(px(C)),
                ResizeEdge::TopRight => strip.top_0().right_0().size(px(C)),
                ResizeEdge::BottomLeft => strip.bottom_0().left_0().size(px(C)),
                ResizeEdge::BottomRight => strip.bottom_0().right_0().size(px(C)),
            };
            strip
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, window, cx| {
                        window.start_window_resize(edge);
                        cx.stop_propagation();
                    }),
                )
                .into_any_element()
        })
        .collect()
    }

    /// Keys while the theme panel is open: type to search, arrows preview,
    /// Enter keeps, Esc clears the search then closes.
    fn theme_browser_key(&mut self, keystroke: &gpui::Keystroke) {
        let Some(browser) = self.theme_browser.as_mut() else {
            return;
        };
        match keystroke.key.as_str() {
            "escape" if !browser.filter.is_empty() => browser.filter.clear(),
            "escape" | "enter" => self.theme_browser = None,
            "backspace" => {
                browser.filter.pop();
            }
            "up" | "down" | "left" | "right" => {
                let list = crate::theme::browse(&browser.filter);
                if list.is_empty() {
                    return;
                }
                let current = list.iter().position(|t| t.id == self.config.theme.0);
                let back = matches!(keystroke.key.as_str(), "up" | "left");
                let next = match current {
                    None => 0,
                    Some(i) if back => (i + list.len() - 1) % list.len(),
                    Some(i) => (i + 1) % list.len(),
                };
                let id = list[next].id;
                let row = crate::settings::panel_index(&browser.filter, id);
                self.set_theme(id);
                self.theme_scroll_to.set(row);
            }
            _ => {
                if let Some(ch) = keystroke.key_char.as_deref()
                    && !keystroke.modifiers.control
                    && !keystroke.modifiers.platform
                    && ch.chars().all(|c| !c.is_control())
                {
                    browser.filter.push_str(&ch.to_lowercase());
                }
            }
        }
    }

    pub fn cycle_theme(&mut self) {
        self.set_theme(crate::theme::next_id(&self.config.theme.0));
    }

    pub fn set_theme(&mut self, id: &str) {
        self.config.theme = termden_core::ThemeId(id.into());
        self.theme = Theme::for_id(id, &self.config);
        if let Err(error) = self.config.save() {
            eprintln!("termden: could not save config: {error}");
        }
    }

    pub fn begin_drag(&mut self, harness: HarnessId, position: Point<Pixels>) {
        self.focused = Some(harness);
        self.drag = Some(DragState {
            harness,
            start: position,
            pos: position,
            active: false,
        });
        self.drop_target = None;
    }

    pub fn on_mouse_move(&mut self, position: Point<Pixels>, window: &Window) {
        let mouse = (f32::from(position.x), f32::from(position.y));
        if let Some(p) = self.popups.iter_mut().find(|p| p.dragging()) {
            p.drag_to(mouse, self.viewport);
            return;
        }
        if self.config.sidebar == termden_core::Sidebar::AutoHide && !self.panel_resizing {
            let x = f32::from(position.x);
            let gap = self.config.gap;
            self.sidebar_peek = if self.sidebar_peek {
                x < gap * 2.0 + self.config.panel_width
            } else {
                x < 16.0 && self.drag.is_none() && self.resizing.is_none()
            };
        }
        if self.panel_resizing {
            let gap = self.config.gap;
            let max = (f32::from(self.viewport.0) * 0.5).max(220.0);
            self.config.panel_width = (f32::from(position.x) - gap * 1.5).clamp(200.0, max);
            return;
        }
        if let Some(divider) = &self.resizing {
            let pos = match divider.axis {
                termden_core::Axis::Horizontal => f32::from(position.x),
                termden_core::Axis::Vertical => f32::from(position.y),
            };
            let ratio = canvas::ratio_at(divider, self.config.gap, pos);
            let mut updates = vec![(divider.path.clone(), ratio)];
            for extra in &self.resizing_extra {
                let pos = match extra.axis {
                    termden_core::Axis::Horizontal => f32::from(position.x),
                    termden_core::Axis::Vertical => f32::from(position.y),
                };
                updates.push((
                    extra.path.clone(),
                    canvas::ratio_at(extra, self.config.gap, pos),
                ));
            }
            if let Some(layout) = self.layouts.get_mut(&self.active) {
                for (path, ratio) in updates {
                    layout.set_ratio(&path, ratio);
                }
            }
            return;
        }
        let Some(drag) = self.drag.as_mut() else {
            return;
        };

        drag.pos = position;
        if !drag.active {
            let dx = f32::from(position.x) - f32::from(drag.start.x);
            let dy = f32::from(position.y) - f32::from(drag.start.y);
            if dx * dx + dy * dy > 64.0 {
                drag.active = true;
            }
        }

        let active = drag.active;
        let dragged = drag.harness;
        if active {
            self.drop_target = self.hit_test(dragged, position, window);
        }
    }

    pub fn on_mouse_up(&mut self) {
        self.popups.iter_mut().for_each(|p| p.end_drag());
        if std::mem::take(&mut self.panel_resizing) {
            if let Err(error) = self.config.save() {
                eprintln!("termden: could not save config: {error}");
            }
            return;
        }
        if self.resizing.take().is_some() {
            self.resizing_extra.clear();
            self.save();
            return;
        }
        let Some(drag) = self.drag.take() else {
            return;
        };
        let Some((target, zone)) = self.drop_target.take() else {
            return;
        };
        if !drag.active {
            return;
        }

        let active = self.active;
        if let Some(layout) = self.layouts.get_mut(&active) {
            if layout.move_leaf(drag.harness, target, zone) {
                self.focused = Some(drag.harness);
            }
        }
        self.save();
    }

    fn hit_test(
        &self,
        dragged: HarnessId,
        position: Point<Pixels>,
        window: &Window,
    ) -> Option<(HarnessId, DropZone)> {
        let _ = window;
        let x = f32::from(position.x);
        let y = f32::from(position.y);

        for (id, tile) in self.visible_tiles(self.active) {
            if id == dragged || !tile.contains(x, y) {
                continue;
            }

            let rx = (x - tile.x) / tile.w.max(1.0);
            let ry = (y - tile.y) / tile.h.max(1.0);
            let zone = if rx < 0.25 {
                DropZone::Left
            } else if rx > 0.75 {
                DropZone::Right
            } else if ry < 0.25 {
                DropZone::Top
            } else if ry > 0.75 {
                DropZone::Bottom
            } else {
                DropZone::Center
            };
            return Some((id, zone));
        }

        None
    }

    fn render_ghost(&self) -> Option<AnyElement> {
        let drag = self.drag.as_ref()?;
        if !drag.active {
            return None;
        }
        let (workspace, harness) = self.harness(drag.harness)?;
        let theme = &self.theme;
        let accent = theme.accent(workspace.accent);
        let left = f32::from(drag.pos.x) - 100.0;
        let top = f32::from(drag.pos.y) - 26.0;

        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(200.))
                .h(px(56.))
                .rounded(px(10.))
                .bg(theme.base)
                .border_2()
                .border_color(accent)
                .shadow_lg()
                .opacity(0.94)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(32.))
                        .px(px(9.))
                        .bg(theme.surface0.opacity(0.4))
                        .child(dot(theme.status(harness.status), 6.))
                        .child(
                            div()
                                .text_size(theme.ui(11.5))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(harness.name.clone()),
                        )
                        .child(kind_badge(harness.kind, theme))
                        .child(hspacer())
                        .child(
                            div()
                                .text_size(theme.ui(9.))
                                .text_color(accent)
                                .child(workspace.name.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(10.))
                        .h(px(24.))
                        .text_size(theme.ui(9.))
                        .text_color(theme.overlay)
                        .child("drop on an edge to split · center to swap"),
                ),
        )
        .map(|element| element.into_any_element())
    }
}

impl Render for TermdenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_body(window, cx)
    }
}

impl TermdenApp {
    /// The 120ms frame tick: spinners, statuses, mail, rebuild check.
    fn on_tick(&mut self, cx: &mut Context<Self>) {
        self.tick = self.tick.wrapping_add(1);
        self.sync_sessions(cx);
        // The demo's engine runs here; the real one in termdend.
        if let Backend::Local(engine) = &mut self.backend {
            let before = engine.version;
            engine.on_tick();
            if engine.version != before {
                self.refresh_state();
            }
        }
        if self.tick % 8 == 0 {
            self.check_rebuilt();
        }
        // A full redraw lays out the whole window; skip it when nothing moves.
        let animating = self.mode == Mode::Demo
            || self.update_downloading()
            || self
                .workspaces
                .iter()
                .flat_map(|w| &w.harnesses)
                .any(|h| h.has_live_subagents() || crate::panel::pending(h));
        let blink = self.tick % 4 == 0
            && self
                .focused
                .and_then(|id| self.sessions.get(&id))
                .is_some_and(|s| !s.exited);
        if std::mem::take(&mut self.redraw) || animating || blink {
            cx.notify();
        }
    }

    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.measure(window);
        // GNOME reports maximized and snapped windows as tiled too, so tiling
        // only hides the resize edges, never the buttons (tiling WMs do not
        // get here: `Auto` wants no title bar there).
        let client = match window.window_decorations() {
            gpui::Decorations::Client { tiling } => Some(tiling.is_tiled()),
            gpui::Decorations::Server => None,
        };
        self.tiled = client == Some(true);
        self.own_chrome =
            (self.config.title_bar.wanted() && client.is_some()).then(|| window.is_maximized());
        self.sync_sessions(cx);
        let gap = self.config.gap;
        self.popups[crate::popup::SETTINGS].update(self.settings_open);
        self.popups[crate::popup::UPDATE].update(self.update_open);
        let pinned = self.config.sidebar == termden_core::Sidebar::Pinned;
        let now = Instant::now();
        let dt = now
            .duration_since(self.sidebar_anim_at)
            .as_secs_f32()
            .min(0.05);
        self.sidebar_anim_at = now;
        let target = if self.sidebar_peek { 1.0 } else { 0.0 };
        if self.sidebar_anim != target {
            let step = dt / 0.16;
            self.sidebar_anim = if target > self.sidebar_anim {
                (self.sidebar_anim + step).min(1.0)
            } else {
                (self.sidebar_anim - step).max(0.0)
            };
            window.request_animation_frame();
        }
        let eased = 1.0 - (1.0 - self.sidebar_anim).powi(2);
        let shown = pinned || self.sidebar_anim > 0.0;
        let mut panel = shown.then(|| panel::render(self, cx));
        let floating = if pinned { None } else { panel.take() };
        let canvas = canvas::render(self, window, cx);
        let ghost = self.render_ghost();

        // Client-drawn windows (GNOME) get no rounded corners from the
        // desktop; draw them unless maximized or snapped.
        let round_corners =
            self.own_chrome == Some(false) && !self.tiled && !window.is_fullscreen();
        div()
            .id("root")
            .relative()
            .size_full()
            .bg(self.theme.crust)
            .when(round_corners, |root| {
                root.rounded(px(self.config.corner_radius))
            })
            .font_family(self.theme.ui_font.clone())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // F11 fullscreens the window (the terminals never see it).
                if event.keystroke.key == "f11" && !event.keystroke.modifiers.modified() {
                    window.toggle_fullscreen();
                    cx.stop_propagation();
                    return;
                }
                if this.on_key_down(event, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button.is_some() {
                    this.terminal_mouse_drag(event.position);
                }
                this.on_mouse_move(event.position, window);
                this.update_hover_url(event.modifiers.control, event.position);
                cx.notify();
            }))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, window, cx| {
                    this.update_hover_url(event.modifiers.control, window.mouse_position());
                    cx.notify();
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.terminal_mouse_up(event.position);
                    this.on_mouse_up();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.terminal_mouse_up(event.position);
                    this.on_mouse_up();
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, _, _| {
                    this.terminal_mouse_up(event.position)
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseUpEvent, _, _| {
                    this.terminal_mouse_up(event.position)
                }),
            )
            .child(
                div()
                    .size_full()
                    .p(px(gap))
                    .flex()
                    .flex_row()
                    .gap(px(gap))
                    .children(panel)
                    .child(canvas),
            )
            .children(floating.map(|panel| {
                div()
                    .absolute()
                    .left(px(
                        gap - (1.0 - eased) * (self.config.panel_width + gap * 2.0)
                    ))
                    .top(px(gap))
                    .bottom(px(gap))
                    .child(panel)
            }))
            .children((pinned || self.sidebar_peek).then(|| {
                div()
                    .id("panel-resize")
                    .absolute()
                    .left(px(gap + self.config.panel_width))
                    .top(px(gap))
                    .bottom(px(gap))
                    .w(px(gap))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.panel_resizing = true;
                            cx.stop_propagation();
                        }),
                    )
            }))
            .children(self.resize_edges(cx))
            .children(self.hover_url_element())
            .children(crate::settings::render(self, window, cx))
            .children(crate::update::render(self, cx))
            .children(crate::panel::workspace_menu(self, cx))
            .children(crate::panel::agent_menu(self, cx))
            .children(ghost)
            .into_any_element()
    }
}
