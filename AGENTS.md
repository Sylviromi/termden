# AGENTS.md

Instructions for anyone (human or agent) changing **termden**.

Termden is a single-window GPUI control surface for terminal coding agents:
workspaces on the left, a dwindle-tiled terminal canvas on the right. A
*workspace* is a named view over a folder (two workspaces may share a folder, or
point at subfolders). A *harness* is one terminal process running Claude Code,
opencode, pi, or a plain shell.

**Current state: self-hosting.** Every harness is a live terminal (tmux
client in a PTY, parsed by `alacritty_terminal`). A daemon, `termdend`
(`termden --daemon`, the same binary), owns the workspaces, harness sessions,
mail and the control socket, and keeps working with the window closed; the
window is its client and only arranges tiles and draws. State persists in
`$XDG_STATE_HOME/termden/state.json`; the mock fleet is `--demo`. The window
offers a restart when its binary is rebuilt.

## Working on termden from inside termden

You are probably running in a termden tile. Then `termdenctl` is on `PATH`,
`$TERMDEN_HARNESS` is your harness id (`self` in commands), and
`termdenctl help` lists everything. The loop:

1. Edit code, then `cargo build -p termden` (builds `termden` and
   `termdenctl`). The running app notices the new binary and shows a
   "New build ready · Restart" banner; **it never restarts by itself**, the
   user confirms (banner or ctrl+shift+r). `termdenctl reload` only offers the
   restart too. Tell the user a restart is waiting when your change needs it.
   Restarting execs the new build; your own process survives (tmux).
2. Check the result without touching the desktop:
   `termdenctl screenshot target/now.png` (headless mirror of the live app),
   `termdenctl state`, `termdenctl screen <h>`, `termdenctl history <h> 300`.
3. Test UI-affecting changes in a throwaway instance, never the user's:
   `TERMDEN_SHOT_MODE=fresh TERMDEN_SHOT_SETUP='termdenctl add shell; ...'
   ./scripts/headless-shot.sh` (own state, socket and tmux server). Run it
   under `systemd-run --user --scope -p MemoryMax=4G` if it spawns agents.
4. Other tiles are drivable: `add`, `wait`, `send --enter`, `key`, `close`.
   Do not close or restart tiles you did not create without being asked.

## Non-negotiables

1. **Never open a GUI window on the user's desktop during automated work.**
   Use `./scripts/headless-shot.sh` to render and inspect. The user works in
   the same Hyprland session; popping windows over it is disruptive.
2. **Do not remove the `libc = "=0.2.189"` pin** in `crates/app/Cargo.toml`
   without reproducing the dependency issue (see Gotchas).
3. **Do not add `gpui-component` / gpui-kit.** It targets `gpui-pre 0.3.11`, a
   different pinned Zed snapshot, and is incompatible with `gpui 0.2.2`.
4. **Keep `termden-core` free of GPUI.** It is shared by the daemon, CLI and
   (eventually) the MCP server.
5. **No global dotfile edits when launching harnesses.** Use per-process
   configuration (`claude --settings <file>`, `OPENCODE_CONFIG`, env vars).
6. **Agents may not move or resize tiles.** That is a deliberate permission
   boundary in the product design, not a UI limitation.
7. **Tautological labels, tests, and UI components are considered harmful.**

## Git

The repo uses `scripts/git-hooks` (`git config core.hooksPath scripts/git-hooks`,
set per repo, never global). Commits made from an agent tile are **refused**
until the agent has its own name (not "Claude 2", "opencode 2"...) and a tag
(a name is assigned at creation; the agent calls `termden_set_tag`). The `commit-msg` hook then appends
`> Written by <name> [<tag>].` as the last line, so write clean
`type(scope): summary` subjects and never add your own sign-off or
`Co-Authored-By`. Humans and plain shell tiles commit as usual. Commit only your
own files (`git add <paths>`), never `git add -A` while other agents are editing.

## Commands

```sh
cargo run -p termden          # real window (only when the user asks)
cargo check --workspace
cargo fmt
cargo build -p termden

scripts/dev.sh                    # build + start termden (or focus it); launcher entry
termdenctl state|screen [h]|add <kind>|reload|screenshot [out.png]
termdenctl stats [on|off]         # tokens/MCP/uptime JSON, or show the pane

# Headless render + capture; touches no real display:
./scripts/headless-shot.sh [out.png] [width] [height]
# default: target/termden-headless.png, 1440x900
```

Headless capture requirements: `weston`, `weston-screenshooter`, `python3`, and
preferably the lavapipe Vulkan ICD (`/usr/share/vulkan/icd.d/lvp_icd.json`). The
script always rebuilds first, so it doubles as the visual test.

After a capture, inspect the PNG for clipped text, missing glyphs, stray cursor
sprites, and tile overflow. Do not ship a visual change without a headless shot.

## Layout

```
Cargo.toml                 workspace, gpui 0.2.2, libc pin
crates/core/               no GPUI: ids, Harness/Workspace/Subagent, dwindle
                           tree (LayoutNode), Config + ThemeId, stats readers
crates/engine/             no GPUI: termdend
  engine.rs                Engine: state, headless sessions, statuses, tick
  actions.rs               workspace/harness CRUD, names, activity feed
  mail.rs                  mailboxes: send/read, typed delivery, urgent Esc
  verbs.rs                 the control verbs (`HELP`); window-only ones
  daemon.rs                socket server, `watch`, forwarding to the window,
                           `ensure` (start or replace the daemon)
  pty.rs                   Session: tmux client PTY, alacritty Term, key map
  launch.rs                per-harness claude/opencode config (MCP + prompt)
crates/app/                package `termden`: GPUI binary `termden` (also
                           the daemon, `--daemon`) + `termdenctl`
  main.rs                  Application::new(), borderless WindowOptions
  state.rs                 TermdenApp: the engine's state as last pushed,
                           attach-only sessions, input, 120ms frame ticker
  actions.rs               Backend (daemon socket, or the demo's in-process
                           engine), commands, apply_state, hot reload
  control.rs               the window's own socket (`sock.gui`): panes,
                           theme, settings, updates, results
  stats.rs                 per-workspace token/MCP/uptime cache (background)
                           and the stats screen
  theme.rs                 Catppuccin Mocha + Everforest palettes/fonts
  mock.rs                  the demo fleet (3 workspaces, 8 harnesses)
  panel.rs                 workspace tree, tips, footer
  activity.rs              activity screen: a canvas tile (layout leaf
                           `HarnessId::ACTIVITY`), mail bubbles, result links
  canvas.rs                canvas_rect, layout_rects (dwindle geometry)
  tile.rs                  tile chrome, drop zones, per-tile status bar
  terminal.rs              live grid renderer + mock ANSI buffers per kind
  choices.rs               localhost HTTP server (token URL) and `document()`
                           page wrapper in theme colours
  showcase.rs              show_results: view-only gallery pages under `r/`
                           on the same server; files sandboxed (CSP)
  update.rs                GitHub release check, header button + popup
                           (notes from CHANGELOG.md, progress, confirm
                           restart); installed copies only.
                           TERMDEN_UPDATE_URL points it at a test JSON
  widgets.rs               dots, badges, pills, spinner, icon buttons
  bin/termdenctl/          second binary of the same package: socket client,
                           screenshot, `mail`, `mcp` stdio server, `remote`
                           (phone bridge over tether, see Phone below)
mobile/                    Android app, built by scripts/android.sh:
  core/                    Rust core (own Cargo workspace, excluded from
                           ours): pairing, the link, alerts, updates; exported
                           to Kotlin with UniFFI (`dev.termden.phone`)
  android/                 Gradle project: Kotlin + Jetpack Compose UI
                           (Model.kt holds the state and every action)
  icons/                   icon sources
scripts/headless-shot.sh    private Weston compositor + capture
scripts/install.sh          curl | sh installer for the latest release
.github/workflows/release.yml  tag v* -> release tarball
assets/config.example.toml  sample config
```

## Architecture rules

### Geometry

- Panel width, gap and radii come from `Config` (defaults 268 / 12 / 12).
- `canvas::canvas_rect(config, viewport)` is the single source of truth
  for where the tiled area starts (see `TermdenApp::canvas_rect`); rendering, focus,
  hit-testing and `visible_tiles` all go through it. Tiles are positioned
  absolutely in that space; `canvas::layout_rects` recursively splits it using
  `LayoutNode`.
- Drop hit-testing uses the same rects as rendering. If you change gaps or
  panel width, both the drawing and `TermdenApp::hit_test` move together
  automatically — do not introduce a second calculation.
- Keep a minimum tile size (~90px) in `layout_rects` when changing ratios.

### Rendering

- Render helpers that take `&mut Context<T>` must return `AnyElement`
  (`div()....into_any_element()`), **not** `impl IntoElement`. In edition 2024,
  RPIT captures every in-scope lifetime, including `&mut Context`, which causes
  "captured variable cannot escape `FnMut` closure body" errors when a helper is
  used inside `.map(...)`. If you prefer `impl Trait`, use precise capturing
  (`impl IntoElement + use<>`).
- `widgets::icon_button` returns `Stateful<Div>` because `.id()` changes the
  type. Callers rely on that to chain `.on_click(...)`.
- All interactive elements need `.id(...)`, including plain `hover` styles.
- Terminal text uses NBSP for spaces (`.replace(' ', "\u{00A0}")`) so runs of
  spaces survive GPUI text layout. Keep `whitespace_nowrap()`.
- Terminal content is bottom-anchored (`justify_end()`), like a real TUI.
- One 120ms ticker in `state.rs` drives every spinner and cursor blink. Do not
  add per-widget timers or animation loops. Only exception:
  `widgets::SmoothScroll` (activity feed) requests animation frames while a
  scroll glides, since GPUI 0.2.2 jumps whole wheel steps. Ask for the next
  frame with `window.request_animation_frame()`; a `cx.notify()` during
  render is cleared when that frame ends, so the animation only advances on
  unrelated redraws (that made the theme panel glide lag).
- Palette colors live only in `theme.rs`. Do not hardcode hex values in panel,
  canvas or tile code; add a token instead.

### Daemon and window

- The engine (`crates/engine`) owns what exists: workspaces, harnesses,
  layouts, mail, activity, results. `termdend` runs it and serves the control
  socket (`$XDG_RUNTIME_DIR/termden/sock`, same one-line protocol), one per
  socket (flock on `sock.lock`, which holds its pid). The window runs
  `daemon::ensure` at start: it starts `termden --daemon` when none answers
  and replaces one whose binary was rebuilt or updated (its `/proc` exe reads
  `(deleted)`). Killing the daemon leaves tmux and the agents running; the
  window starts a new one and reconnects within seconds.
- The window never changes state itself. Every change is a control line
  (`TermdenApp::command`), after which it takes the engine's state whole
  (`apply_state`); `watch` streams the state (one JSON line per change) for
  everything else. Tile arrangement stays the window's job: it edits its copy
  of the layout and `save()` sends it (`layout <ws> <json>`, plus `focus`).
  The engine only accepts a layout with the same tiles.
- Window-only verbs: `layout`, `expand`, `remove-workspace`, `typed`,
  `showcase-add`. The daemon checks the peer (`SO_PEERCRED`, then
  `/proc/<pid>/exe` must be the `termden` next to it), so agents with
  termdenctl still cannot move tiles or remove workspaces.
- Verbs the engine does not know (stats/activity panes, theme, settings,
  update, version, reload, show, `window-state`) are forwarded to the
  window's socket `sock.gui`; with the window closed they answer "the termden
  window is not open". `state` merges `window-state` in when it can.
- `--demo` has no daemon: `Backend::Local` runs an engine in the window
  (mock state, nothing saved, only shells live).

### Live terminals

- The engine keeps one headless `pty::Session` per harness of every loaded
  workspace: `tmux new-session -A -s td-<id> -f ignore-size`, so it creates
  the session when missing but never sizes the window; every 8 ticks it
  follows the tmux window size (`pty::window_sizes`). Its terminal events
  give statuses, bells, exits and the draft guard, as the window's did.
- The window's sessions only attach (`Attach::View`, never create) and size
  the window. `TermdenApp::sync_sessions` runs at the top of every render: it
  attaches every harness, not just visible ones (hidden tiles are sized to
  their own layout), and resizes grids from `tile::grid_size`, which mirrors
  the tile chrome heights. Change chrome heights there too. An exited client
  attaches again once its tmux session exists (a harness just added or
  restarted). Typing reaches the engine's draft guard as `typed <h> <draft>`.
- Dropping a `Session` detaches only. The headless script sets a throwaway
  tmux socket and kills that server (and its fresh instance's daemon, pid in
  `$TMP/app.lock`) on exit; keep it that way.
- PTY events go to a `pty::Listener` callback; `PtyWrite` must be echoed
  back to the PTY (tmux relies on terminal query replies).
- Mirror instances (`termdenctl screenshot`) draw the daemon's state and only
  attach; they never send commands.
- New sessions get `TERMDEN_HARNESS`, `TERMDEN_CONTROL_SOCKET` and a `PATH`
  starting with termden's own bin dir.
- Keys go to the focused harness via the root `FocusHandle`;
  `pty::key_bytes` is the xterm translation (unit-tested).
- Terminal colors resolve through `Theme::term_color` (16 ANSI slots built
  from palette tokens, xterm 256 cube computed).

### Stats

- The stats screen (`app/src/stats.rs`), a canvas tile like the activity one
  (layout leaf `HarnessId::STATS`, per workspace, opens at `stats::width`), shows plan limits on top
  (per provider account, so the same in every workspace), then the **active**
  workspace: total tokens with a cached/in/out split, one row per agent
  (tokens, context fill, uptime) and the MCP servers enabled for its tiles.
  Shells are not agents: they are left out of the pane, `termdenctl stats`
  and the activity feed (`log_harness` drops them). Everything but the header
  and the MCP block scrolls, so short windows still reach the agents. The
  sidebar footer's STATS button toggles it. Collection covers every workspace, so switching costs
  no wait.
- Plan limits are read, never guessed. Claude: the status line input
  (`rate_limits.five_hour` / `seven_day`, plus `context_window`), saved by
  `termdenctl statusline <dir>/status.json`, which termden sets as the tile's
  `statusLine` in its `--settings` and which then runs the user's own
  `statusLine` command (project, then user settings). The newest file across
  Claude tiles wins. opencode Go: `opencode api --standalone GET
  /api/experimental/usage/limits` (opencode holds the key), at most once a
  minute and only while an opencode tile exists. Never read provider
  credentials from termden.
- Numbers are read, never counted by termden: Claude Code transcripts
  (`~/.claude/projects/*/<session>.jsonl`, summed per assistant message id) and
  opencode's `opencode.db` token columns (`session_v2`, falling back to
  `session`). Shells and pi report none. `core/src/stats.rs` holds all parsing
  and stays GPUI-free.
- Claude's launch settings carry a `SessionStart` hook,
  `termdenctl session-hook <dir>/session.id`, which appends each new session
  id (start, `/clear`, `--resume`) to
  `$XDG_RUNTIME_DIR/termden/harness/<id>/session.id`. A tile's usage is the
  sum over every session it went through, so `/clear` does not erase what the
  cleared conversation cost. The hook must print nothing (its stdout reaches
  the agent's context). Subagent transcripts in `<session>/subagents/` count
  too, deduplicated by message id across files.
- opencode gets **no** session flag: given an unknown `--session`, its TUI
  ignores the id and resumes the previous session (which also reuses that
  session's instructions). Its sessions are found in `opencode.db` by the
  per-harness instructions path recorded in `instruction_state` +
  `instruction_blob` (`stats::opencode_sessions`), every match since the tmux
  session started, so `/new` adds one.
- Token split: "in" is uncached input plus cache writes
  (`Usage::fresh_input`), "cached" is cache reads, the big figure is
  everything. Claude's `input_tokens` alone is near zero with caching on.
- Collection runs on the background executor every 5s (`stats::watch`), never
  on the UI thread: a long Claude transcript is read incrementally by offset and
  deduplicated by message id. Uptime comes from one `tmux list-sessions -F
  '#{session_name} #{session_created}'` call and so survives app restarts.
- MCP names come from the per-process config termden writes, the project
  files the agent loads (`.mcp.json`, `opencode.json[c]`), `~/.claude.json`
  (user scope and the tile's project scope) and the `.mcp.json` / manifest of
  Claude plugins enabled in `~/.claude/settings.json`. claude.ai connectors and
  servers only `opencode mcp list` sees are not listed; do not claim the list
  is exhaustive.
- `termdenctl stats` returns the same data as JSON (`plans`, per-agent
  `context_percent`); `stats on|off` toggles the pane. Keep the JSON and the
  pane in sync.
- Both screens share `tile::screen_frame` (drag, zoom, close); the layout code
  must treat `HarnessId::is_screen()` leaves as non-harnesses.

### State and interaction

- Clicking a workspace activates it; the chevron toggles expansion (separate
  hit targets, no bubbling conflicts).
- Clicking a harness focuses its tile and expands its workspace.
- Ctrl+click on an http(s) URL in a tile opens it with `xdg-open` instead of
  clicking into tmux (`Session::url_at`, single row only).
- `visible_tiles` (zoom-aware) is what renders, hit-tests and owns the
  mouse; `layout_tiles` ignores zoom (focus movement, new splits). Split
  dividers come from the same `canvas::walk`.
- Agents get no control command that moves, resizes or zooms tiles.
- A loaded workspace that is not active, not Home, holds only shells and
  has had no terminal traffic for 30 min unloads itself (`unload_idle`; tmux
  keeps the processes). Terminal events redraw at most every 33ms; the 120ms
  tick draws what was held back.
- New agent harnesses get a unique name and pronouns from a pool at
  creation (`pick_identity`); the agent only sets its tag and title (no MCP
  tools for name or pronouns; `termdenctl rename|pronouns` stay for the user). `/clear` keeps name and pronouns. The join line is logged on the
  first sign of work.
- Closing a tile from the UI needs a second click/press within 3s.
- Dragging a tile header starts a move after an 8px threshold. Edge zones split;
  centre swaps. `LayoutNode::move_leaf` performs remove-then-split; do not
  duplicate leaves.
- The panel header (logo + wordmark) moves the borderless window via
  `window.start_window_move()`; double-click maximizes.
- `Config::title_bar` (auto/system/none) picks server or client decorations.
  GPUI reports "server" whenever it was asked for, even where the compositor
  cannot draw it (GNOME, Weston), so `decorations.rs` probes for
  xdg-decoration first. With client decorations, `own_chrome` adds
  minimize/maximize buttons, plus resize edges unless the window is tiled.
  GNOME reports maximized/snapped windows as tiled, so tiling must never hide
  the buttons. `termdenctl state` -> `window` shows these values; ask users
  for it. Weston's kiosk shell (headless-shot) tiles the window like a
  maximized GNOME one; `--shell=desktop` gives a floating one.
- Settings popup (theme, text size) writes `~/.config/termden/config.toml`. Icons are Material Symbols Rounded codepoints (`widgets::icons`), from a bundled subset: add new codepoints to it (`crates/app/assets/fonts/README.md`). Keep config fields
  serde-defaulted so old files keep working.

### Themes

51 themes (36 dark, 15 light) live in the generated `app/src/themes.rs`.
To add one: put its Ghostty theme file name, id and display name in
`THEMES` in `scripts/gen-themes.py` and rerun it (it reads
`/usr/share/ghostty/themes`, the iTerm2-Color-Schemes collection).

- `ThemeId` is the theme's id string; unknown ids fall back to the first.
- `theme::derive` builds the UI palette from background/foreground/ANSI:
  shades are mixes, accents come from ANSI and are pushed to readable
  contrast (`readable`); terminals use the theme's own 16 colors and cursor.
- Catppuccin Mocha and Everforest keep hand-tuned palettes (`for_id`).
- `theme::tests::every_theme_is_usable` checks ids, contrast and cycling;
  keep it passing. Keep the accent order: workspaces store an index into it.

### Phone

- `termdenctl remote serve` is the PC end, run detached by `remote start`
  (which `pair` and the daemon's startup call when `remote.json` exists; not
  in test instances, which set `TERMDEN_CONTROL_SOCKET`). A flock on
  `remote.lock` keeps one per user; `start` replaces a server whose binary
  was rebuilt since, so a new daemon brings it up to date. It talks to the
  daemon, so the phone works with the window closed. It dials the relay as host under
  the code in `state_dir()/remote.json` (0600: host keys, pinned devices,
  pairing tokens), serves each phone on a thread and dials again. Each phone
  message is one control line, checked against `remote::ALLOWED`; the reply
  is the control output. The app tags them `#<id> <line>`: each runs on its
  own thread and the reply comes back tagged the same, so requests overlap
  (one reader thread on the phone routes replies by id; untagged lines are
  answered in order, for older apps). The app awaits each typing reply
  before sending the next, which keeps typed text in order. Keep that allowlist free of layout, reload, update,
  settings and naming commands. `send`/`key` go through `Session::input`, so
  phone typing counts as human input for the mail draft guard.
- Pairing code (QR): `TD1:<relay>/<CODE>/<base32(token, fingerprint)>`, all in
  the QR alphanumeric set so it stays about 41x21 characters. The PC's keys
  are not in it: `session` sends them (u32 length + JSON bundle) before every
  handshake, and the phone checks them against the fingerprint (SHA-256,
  first 16 bytes), later against its pinned copy.
- Crypto, invites, the link and the relay dial come from the public `tether`
  crates (git dep by tag; source in `/mnt/Projects/tether`). The relay is
  `tether-relay` (private, `/mnt/Projects/tether-relay`, deploy with its
  `scripts/deploy.sh`) on rivy-heart:443, shared with Ivy Screen. Change the
  protocol in tether, tag it, then bump the tag here and in `mobile/`.
- `remote::answer` serves some phone requests itself, off termden's UI thread:
  `screen|history ... ansi` (tmux `capture-pane -e`), `prompt <h>` (the
  question or permission prompt waiting on a tile, read off its screen by
  `termden_core::prompt`, each choice with the control lines that pick it), `conversation <h> [n]
  [etag]` (`termden_core::conversation`: Claude transcript tail or opencode's
  `session_message`, as JSON turns with thinking, tool input/output and
  images; with an etag the reply is `same` or `<etag>\n<json>`), `image <h>
  <key>` (images travel as keys and are fetched once), and two long polls
  that replace polling from the phone: `wait-state <etag>` (held on the
  daemon's `watch` stream, answers `active` + `workspaces` the moment they
  change) and `conversation <h> <n> <etag> wait` (rechecks every second).
  Both answer `same` after 25 s, under the relay's 45 s silence limit.
- Alerts: the core's `Phone::watch` thread polls `state` and `inbox` every
  10 s and posts what changed (needs-input, error, working to idle, new mail
  to the user) through the Kotlin `Alerts` callback while the app is not on
  screen. A turn shorter than 10 s can start and end between two looks. `TermdenService` (foreground service,
  type remoteMessaging) keeps the app alive in the background and stops on
  swipe-away (`onTaskRemoved`). Mail to `user` is an activity entry
  (`log_to_user`), read by the `inbox` control verb.
- App updates do not go through the PC: `scripts/android.sh` uploads aarch64
  builds (`termden.apk`, then `build.json` with build = commit count, ABI,
  sha256) to `rivy-heart:/var/lib/termden-app`, which Caddy serves on :80 at
  `/termden/` (Caddyfile `handle_path`). The app fetches them over plain HTTP
  from the relay's host, checks the sha256, and installs via `install()` in
  `Termden.kt` (FileProvider + package installer); Android only accepts it when signed with
  the same key. x86_64 (emulator) builds are not uploaded unless
  `TERMDEN_APP_DEST` is set.
- Share links: `remote` `share <id> <hours> wait` POSTs the set (JSON manifest
  line, then the files and a generated `index.html`) with `curl` to
  `https://share.rivynaut.com/upload`, signed with the PC's relay identity
  key, so any user's PC can share and nobody needs ssh. The server side is
  `scripts/share-server` (deploy with its `deploy.sh`): `share-upload`
  (Python, 127.0.0.1:8124, user `share`) checks the signature, clock (5 min),
  1/24/168 h, 95 MiB per set, 500 MiB live per key and 10 GiB in total, then
  moves the set from `/var/lib/share/.tmp` (same mount: systemd's
  `ReadWritePaths` makes each path its own) into `/var/lib/share/<random>/`
  with `expires` and `owner`;
  `share-sweep.timer` deletes it when expired. Keys are free to mint, so the
  total cap is the real abuse limit. Caddyfile, inside `handle @share`:
  `@upload path /upload` + `handle @upload { request_body { max_size 96MiB }
  reverse_proxy 127.0.0.1:8124 }`, and `@expires path */expires */owner
  /.tmp/*` so none of those is served. Cloudflare sits in front: bodies over 100 MB are
  refused there, hence `MAX_SHARE` = 90 MiB.
- Tile view: chat only (no terminal); shells are left out of the phone
  entirely. A waiting question or permission prompt shows its choices as
  buttons, from `prompt`: asked when the tile opens, its status or turns
  change, and after a pick or a model switch (Claude's model confirm and its
  questions ring no bell, so the PC also counts numbered choices at the very
  bottom of the screen). The header's menu (also a long press on a home row)
  has Model (`models`/`model`), Start again (`restart`, only once the agent
  exited), mute, put away and Close. Home lists put-away (unloaded) and empty
  workspaces folded; tapping one `activate`s it. Workspaces are created by
  the Home agent, not from the phone.
- Chat input: a Claude prompt typed while it works is a `queue-operation`
  in the transcript (shown as a queued user turn until `remove`d mid-turn or
  `dequeue`d into a plain prompt). Holding Send offers "Interrupt and send":
  Esc (twice for opencode, like urgent mail) only while the tile is working,
  then the text and Enter. Lines of a message are joined with `ctrl-j`, a
  newline in both Claude's and opencode's prompt.
- The phone app redials a link that died before a send, but never resends a
  line whose reply was lost (it may already have been typed).
- `cargo run -p termden --example remote_join -- <pairing text> <line>...`
  stands in for the phone when testing `remote serve` (use a throwaway
  `XDG_STATE_HOME` and a fresh headless instance).
- The app's release build has R8 off: UniFFI's bindings reach the Rust
  library through JNA by reflection. Pairing scans with the bundled
  zxing-android-embedded (asks for the camera itself; its CaptureActivity is
  overridden to follow the phone's orientation). Not Google's code scanner:
  that one downloads a Play services module on first use, which can fail.
- The app keeps `pairing.json` and `muted.json` in `context.dataDir`, where
  the earlier Tauri app kept them, so updating over it keeps the pairing.
- Build the APK with `scripts/android.sh [aarch64|x86_64]` (Rust core with the
  NDK's clang, UniFFI bindings into `app/build/generated/uniffi`, then
  Gradle; one ABI per APK); the release key is
  `~/.config/termden/android-release.jks` (outside the repo). Test in the
  `rhodon` AVD headless (`emulator -no-window`), never a window on the desktop.

## Gotchas (learned the hard way)

- **Headless shots must not recurse.** `termdenctl screenshot` runs
  `headless-shot.sh` itself. The script unsets `TERMDEN_SHOT_SETUP` after
  reading it; an inherited SETUP that calls `screenshot` once fork-bombed the
  machine (one claude + Weston + termden per level) until systemd-oomd killed
  the Hyprland session. Keep that unset, and run experiments that spawn agents
  under `systemd-run --user --scope -p MemoryMax=4G`.

- **libc pin:** `gpui 0.2.2 -> gpui_http_client -> zed-async-tar -> xattr 0.2.3`
  references `libc::ENOATTR`, which libc removed for Linux in 0.2.190. Removing
  the `=0.2.189` pin breaks the build with `ENOATTR` not found.
- **GPUI versions:** crates.io `gpui 0.2.2` is the stable snapshot. The
  `gpui-component 0.9` ecosystem is built on `gpui-pre 0.3.11`. They cannot be
  mixed.
- **Wayland cannot embed kitty.** Foreign-window embedding is unavailable, and
  clients cannot position themselves. That is why the product plan is
  daemon-owned tmux sessions rendered by an embedded terminal surface, with
  `kitty attach` as the escape hatch.
- **GPUI `Application::headless()` cannot open windows** on Linux, so it is
  useless for screenshots. The script uses a private Weston compositor instead.
- **Headless Weston needs all four:** `--fake-seat` (or GPUI panics on
  `seat.unwrap()`), the lavapipe ICD (or blade fails with
  `ERROR_SURFACE_LOST_KHR`), `--debug` (or `weston-screenshooter` reports
  `unauthorized`), and a transparent cursor theme (or host cursor art is
  captured).
- **`on_click` requires an id.** `div().id(...)` returns `Stateful<Div>`;
  returning `Div` from a helper after `.id()` will not compile.
- **GPUI defaults:** Wayland/X11/font-kit/blade are already default features.
  Default fonts (`Noto Sans`, `JetBrainsMono Nerd Font`) and the icon font are
  bundled and registered in `main.rs`; without them GPUI panics at startup
  ("failed to resolve font") on machines that lack them.

## Product constraints for the next phases

- **Sessions:** daemon owns `tmux -L termden` sessions so app/daemon restarts do
  not kill harnesses. Use `window-size latest` / `largest` for kitty attach.
- **Adapters:** Claude Code via `--settings` hooks; opencode via our config +
  its SSE event stream. Never edit `~/.claude` or the user's global opencode
  config.
- **Memory:** when `rhodon-mcp` is on `PATH`, claude/opencode tiles in a non-Home workspace get a `rhodon` MCP server that is `termdenctl memory <folder name>`, a proxy pinning every call to that project folder of the Rhodon agent vault (hides `project`/`*`, adds `compact`) plus one prompt sentence. Tools only: agents with a shell can still read the vault on disk.
- **Messaging:** hybrid. Every agent has a mailbox; messages have a
  `kind` (`MailKind`: info never wakes, ask wakes an idle agent, urgent also
  interrupts a busy one with Esc after a 3s grace). Claude
  tiles get unread mail as `additionalContext` from `PostToolUse` and
  `UserPromptSubmit` hooks (`termdenctl mail hook`), mid-turn, no typing. opencode tiles load a
  per-tile plugin (`crates/engine/assets/opencode-mail`, registered in the tile's
  `OPENCODE_CONFIG`) that polls `mail-pull`, hands mail to the live session
  with `session.prompt` (steer) / `session.interrupt` and only then `mail-ack`s
  it (hooks do the same with `mail-peek`/`mail-ack`, so a failed handover loses
  nothing); it also reports the real run state (`mail-status`), which replaces
  the output-activity guess for that tile. While it polls (6s), termden does not
  type for that tile. For idle agents (and as fallback)
  `mail::compose` types one `📬 from X: text` line
  with the full text (<= 500 chars, marked read when typed; longer ones are a
  preview + `termden_read_mail`). Cross-workspace messages are allowed but
  explicitly addressed. Typing happens only into a prompt that is empty and has been quiet for a
  while (`Session::draft`, `Session::last_human`, `Session::prompt_is_empty`):
  the human's unsent draft must never be merged with typed mail or submitted by it,
  and the activity feed says when mail is being held for that reason.
- **Control plane:** unix socket at `$XDG_RUNTIME_DIR/termden/sock` (0700, peer
  credentials checked), served by `termdend`, wrapped by `termdenctl` and an MCP
  server.
- **Permissions:** agents may spawn/kill harnesses in their own workspace,
  create workspaces under an allowed root, and message anyone. They may not
  move/resize tiles; destructive workspace deletion needs UI confirmation.

## Roadmap

1. **Terminal + daemon** — done: `alacritty_terminal` PTY + tmux private
   server, reattach on restart; `termdend` owns sessions, state and mail.
   Next: mouse/scroll and selection.
2. **Adapters** — Claude Code hooks + transcript JSONL; opencode SSE + child
   sessions; subagent tree and unread counts.
3. **Control plane** — socket, `termdenctl`, MCP, hybrid mailbox: done for
   claude/opencode tiles started by termden (mail persisted in state.json;
   MCP tools `termden_agents|send_mail|read_mail|read_screen|set_tag|set_title|show_results`; tiles already
   running keep their old config until restarted). The socket is
   `termdend`'s, with SO_PEERCRED. Next: JSON-RPC.
4. **Polish** — command palette, persistence, optional translucent/blurred
   background (`WindowBackgroundAppearance::Blurred` + Hyprland rules).

## Done checklist

- `cargo check --workspace` clean (the only acceptable warning is the
  `proc-macro-error2` future-incompat note from a dependency).
- `cargo fmt` applied.
- Headless screenshot inspected at 1440x900 and, if layout is involved, at
  980x600 (minimum window size).
- Stats pane: the demo fleet shows tokens, cache, MCPs and uptime at both
  sizes; `termdenctl stats` is non-null for a tile started after this change.
- Mock fleet still demonstrates every state: working, idle, needs-input, error,
  unread mail, live subagents.
- README / AGENTS.md updated when commands or conventions change.
