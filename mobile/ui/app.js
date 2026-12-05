// termden on the phone: every action is one control line sent to the PC over
// the encrypted link (see src-tauri/src/lib.rs); replies are the control output.
const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
// Plugin errors arrive as objects, Rust ones as strings.
const errText = (e) => (typeof e === "string" ? e : e?.message ?? JSON.stringify(e));
// Control errors come back as text; surface them as exceptions.
async function call(line) {
  const reply = await invoke("call", { line });
  if (reply.startsWith("error: ")) throw reply.slice(7);
  return reply;
}

const KINDS = [["claude", "Claude"], ["opencode", "opencode"], ["shell", "Shell"]];
const STATE_EVERY = 3000;
const SCREEN_EVERY = 350;

let state = null;
let tile = null; // harness id shown in the tile screen
let showHistory = false;
let timer = null;

function show(screen) {
  for (const s of ["pair", "home", "tile"]) $(s).hidden = s !== screen;
}

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c != null));
  return node;
}

function icon(codepoint) {
  return el("span", { className: "icon", textContent: String.fromCodePoint(codepoint) });
}

function harnessById(id) {
  for (const ws of state?.workspaces ?? []) {
    const h = ws.harnesses.find((h) => h.id === id);
    if (h) return h;
  }
  return null;
}

// Themes: local palettes only, picked from a popup (so each is seen as a
// swatch before choosing) and kept in the webview's storage; the phone
// never reads the PC's theme (see termdenctl remote's ALLOWED list).
const THEME_INFO = {
  mocha: { name: "Mocha", swatch: ["#1e1e2e", "#89b4fa", "#a6e3a1", "#f38ba8"] },
  everforest: { name: "Everforest", swatch: ["#343f44", "#7fbbb3", "#a7c080", "#e67e80"] },
  nord: { name: "Nord", swatch: ["#3b4252", "#81a1c1", "#a3be8c", "#bf616a"] },
  latte: { name: "Latte", swatch: ["#eff1f5", "#1e66f5", "#40a02b", "#d20f39"] },
  graphite: { name: "Graphite", swatch: ["#1c1e22", "#a5c6de", "#b9d5b1", "#f19f9f"] },
  dracula: { name: "Dracula", swatch: ["#282a36", "#d6acff", "#69ff94", "#ff6e6e"] },
  "gruvbox-dark": { name: "Gruvbox Dark", swatch: ["#282828", "#83a598", "#b8bb26", "#fb4934"] },
  "tokyo-night-storm": { name: "Tokyo Night Storm", swatch: ["#24283b", "#7aa2f7", "#9ece6a", "#f7768e"] },
};
const THEMES = Object.keys(THEME_INFO);
function applyTheme(id) {
  document.documentElement.dataset.theme = id === "mocha" ? "" : id;
  localStorage.setItem("theme", id);
}
applyTheme(localStorage.getItem("theme") || "mocha");

// `fromSettings`: swapping straight from the settings popup replaces its
// history entry instead of back()-then-push(), since history.back() fires
// its popstate asynchronously; pushing a new state first and letting that
// stale popstate land afterwards closed the picker it had just opened.
function openThemePicker(fromSettings) {
  const cur = localStorage.getItem("theme") || "mocha";
  $("theme-options").replaceChildren(
    ...THEMES.map((id) => {
      const info = THEME_INFO[id];
      return el(
        "button",
        {
          className: `theme-option${id === cur ? " selected" : ""}`,
          onclick: () => {
            applyTheme(id);
            closeThemePicker();
          },
        },
        el("span", { className: "theme-swatch" }, ...info.swatch.map((c) => el("span", { style: `background:${c}` }))),
        el("span", { className: "theme-name", textContent: info.name }),
      );
    }),
  );
  $("theme-picker").hidden = false;
  if (fromSettings) history.replaceState({ themePicker: true }, "");
  else history.pushState({ themePicker: true }, "");
}
function closeThemePicker() {
  if ($("theme-picker").hidden) return;
  $("theme-picker").hidden = true;
  if (history.state?.themePicker) history.back();
}
$("theme-open").onclick = () => {
  $("settings-picker").hidden = true;
  openThemePicker(true);
};
$("theme-close").onclick = closeThemePicker;
$("theme-picker").onclick = (event) => {
  if (event.target === $("theme-picker")) closeThemePicker();
};

// Settings: a popup, like the theme picker, holding what used to be three
// separate header buttons, plus the account-wide plan limits (the window
// must be open on the PC for these; quietly empty otherwise, like the tile's
// own context reading).
async function openSettings() {
  $("settings-picker").hidden = false;
  history.pushState({ settings: true }, "");
  try {
    const json = JSON.parse(await call("stats"));
    $("settings-plans").replaceChildren(
      ...(json.plans ?? []).flatMap((plan) =>
        plan.limits.map((limit) =>
          el("p", { className: "plan-limit", textContent: `${plan.name} ${limit.label}: ${Math.round(limit.used_percent)}% used` }),
        ),
      ),
    );
  } catch {
    $("settings-plans").replaceChildren();
  }
}
function closeSettings() {
  if ($("settings-picker").hidden) return;
  $("settings-picker").hidden = true;
  if (history.state?.settings) history.back();
}
$("settings-open").onclick = openSettings;
$("settings-close").onclick = closeSettings;
$("settings-picker").onclick = (event) => {
  if (event.target === $("settings-picker")) closeSettings();
};

// Pairing

async function pair(text) {
  $("pair-error").textContent = "";
  $("pair-go").disabled = $("scan").disabled = true;
  try {
    const paired = await invoke("pair", { text, name: $("pair-name").value });
    $("host").textContent = paired.host;
    goHome();
  } catch (e) {
    $("pair-error").textContent = errText(e);
  } finally {
    $("pair-go").disabled = $("scan").disabled = false;
  }
}

$("pair-go").onclick = () => pair($("pair-text").value);
let scanning = false;

async function scan() {
  // The scanner refuses to start until the camera permission was asked for.
  const permission = await invoke("plugin:barcode-scanner|request_permissions");
  if (permission?.camera !== "granted") throw "camera access was not allowed";
  // Windowed: the camera shows behind the page, so Cancel and Back stay ours.
  scanning = true;
  document.documentElement.classList.add("scanning");
  $("scanner").hidden = false;
  history.pushState({ scan: true }, "");
  try {
    return (await invoke("plugin:barcode-scanner|scan", { windowed: true, formats: ["QR_CODE"] })).content;
  } finally {
    scanning = false;
    document.documentElement.classList.remove("scanning");
    $("scanner").hidden = true;
    if (history.state?.scan) history.back();
  }
}

const cancelScan = () => invoke("plugin:barcode-scanner|cancel").catch(() => {});
$("scan-cancel").onclick = cancelScan;

$("scan").onclick = async () => {
  $("pair-error").textContent = "";
  let text;
  try {
    text = await scan();
  } catch (e) {
    if (errText(e) !== "cancelled") {
      $("pair-error").textContent = `Scanning failed: ${errText(e)}. Paste the text instead.`;
    }
    return;
  }
  $("pair-text").value = text;
  await pair(text);
};

$("unpair").onclick = async () => {
  if (!confirm("Unpair this phone? You will need a new pairing code from the PC.")) return;
  closeSettings();
  stop();
  await invoke("forget");
  state = null;
  show("pair");
};

// Home: workspaces and their tiles

async function refreshState() {
  try {
    state = JSON.parse(await call("state"));
    $("home-error").textContent = "";
    $("tile-error").textContent = "";
    return true;
  } catch (e) {
    $("home-error").textContent = errText(e);
    $("tile-error").textContent = errText(e);
    return false;
  }
}

function renderHome() {
  const list = $("workspaces");
  if (!state) return;
  // Put away (unloaded) or empty workspaces fold into one list; tapping one
  // loads it. New workspaces come from the Home agent, not from here.
  const shown = (ws) => !ws.unloaded && (ws.harnesses.length || ws.id === state.active);
  const away = state.workspaces.filter((ws) => !shown(ws));
  list.replaceChildren(
    ...state.workspaces
      .filter(shown)
      .map((ws) =>
        el(
          "section",
          { className: "workspace" },
          el(
            "div",
            { className: "workspace-head" },
            el("h2", { textContent: ws.name }),
            ws.id === state.active ? el("span", { className: "active", textContent: "on screen" }) : null,
          ),
          el(
            "div",
            { className: "tiles" },
            ...(ws.harnesses.length
              ? ws.harnesses.map((h) => harnessRow(h, ws.id))
              : [el("p", { className: "empty", textContent: "No tiles yet." })]),
          ),
          el(
            "div",
            { className: "add-row" },
            ...KINDS.map(([kind, label]) =>
              el("button", { onclick: () => add(kind, ws.id) }, icon(0xe145), label),
            ),
          ),
        ),
      ),
    ...(away.length ? [awayList(away)] : []),
  );
}

let awayOpen = false;
function awayList(away) {
  const list = el(
    "details",
    { className: "away", open: awayOpen },
    el("summary", {}, `Put away (${away.length})`),
    ...away.map((ws) =>
      el(
        "button",
        { className: "harness", onclick: () => load(ws.id) },
        el(
          "div",
          { className: "text" },
          el("div", { className: "name", textContent: ws.name }),
          el("div", {
            className: "sub",
            textContent: ws.harnesses.length ? `${ws.harnesses.length} tiles, put away` : "no tiles",
          }),
        ),
        el("span", { className: "icon chev", textContent: String.fromCodePoint(0xe5cc) }),
      ),
    ),
  );
  list.ontoggle = () => (awayOpen = list.open);
  return list;
}

async function load(ws) {
  try {
    await call(`activate ${ws}`);
    if (await refreshState()) renderHome();
  } catch (e) {
    $("home-error").textContent = errText(e);
  }
}

async function closeHarness(h) {
  if (!confirm(`Close ${h.name}? Its terminal and what runs in it end.`)) return;
  try {
    await call(`close ${h.id}`);
    if (await refreshState()) renderHome();
  } catch (e) {
    $("home-error").textContent = errText(e);
  }
}

async function putAwayWorkspace(ws) {
  try {
    await call(`unload ${ws}`);
    if (await refreshState()) renderHome();
  } catch (e) {
    $("home-error").textContent = errText(e);
  }
}

// Which harnesses have their status alerts (finished/needs-input/error)
// muted on this phone; kept natively (`set_muted`/`muted_list`), since the
// watch thread that posts alerts runs outside the webview.
let mutedIds = new Set();
async function refreshMuted() {
  try {
    mutedIds = new Set(await invoke("muted_list"));
  } catch {
    mutedIds = new Set();
  }
}
async function toggleMute(h) {
  const muted = !mutedIds.has(h.id);
  try {
    await invoke("set_muted", { harness: h.id, value: muted });
  } catch (e) {
    $("home-error").textContent = errText(e);
  }
  await refreshMuted();
  renderHome();
}

// Holding a tile row offers put away (its workspace), muting and closing,
// instead of just closing, like holding Send offers to interrupt: a long
// press is a second, deliberate action, not a mistap.
async function openHarnessMenu(h, ws) {
  await refreshMuted();
  $("harness-menu-name").textContent = h.name;
  const action = (label, fn) =>
    el(
      "button",
      { className: "theme-option", onclick: () => { closeHarnessMenu(); fn(); } },
      el("span", { className: "theme-name", textContent: label }),
    );
  $("harness-menu-options").replaceChildren(
    action("Put away workspace", () => putAwayWorkspace(ws)),
    action(mutedIds.has(h.id) ? "Unmute notifications" : "Mute notifications", () => toggleMute(h)),
    action("Close", () => closeHarness(h)),
  );
  $("harness-menu").hidden = false;
  history.pushState({ harnessMenu: true }, "");
}
function closeHarnessMenu() {
  if ($("harness-menu").hidden) return;
  $("harness-menu").hidden = true;
  if (history.state?.harnessMenu) history.back();
}
$("harness-menu-close").onclick = closeHarnessMenu;
$("harness-menu").onclick = (event) => {
  if (event.target === $("harness-menu")) closeHarnessMenu();
};

function harnessRow(h, ws) {
  const sub = h.agent_title || h.title || (h.kind === "shell" ? "shell" : h.status);
  let held = false;
  let holdTimer = null;
  return el(
    "button",
    {
      className: "harness",
      onclick: () => {
        if (held) {
          held = false;
          return;
        }
        openTile(h.id);
      },
      onpointerdown: () => {
        held = false;
        holdTimer = setTimeout(() => {
          held = true;
          openHarnessMenu(h, ws);
        }, 450);
      },
      onpointerup: () => clearTimeout(holdTimer),
      onpointercancel: () => clearTimeout(holdTimer),
      onpointerleave: () => clearTimeout(holdTimer),
      oncontextmenu: (event) => event.preventDefault(),
    },
    el("span", { className: `dot ${h.status}`, title: h.status }),
    el(
      "div",
      { className: "text" },
      el(
        "div",
        { className: "name" },
        h.name,
        h.tag ? el("span", { className: "tag", textContent: h.tag }) : null,
        h.unread ? el("span", { className: "unread", textContent: `${h.unread} mail` }) : null,
        mutedIds.has(h.id) ? el("span", { className: "icon muted", title: "Notifications muted", textContent: String.fromCodePoint(0xe7f6) }) : null,
      ),
      el("div", { className: "sub", textContent: sub }),
    ),
    el("span", { className: "icon chev", textContent: String.fromCodePoint(0xe5cc) }),
  );
}

async function add(kind, ws) {
  try {
    const id = Number(await call(`add ${kind} ${ws}`));
    await refreshState();
    openTile(id);
  } catch (e) {
    $("home-error").textContent = errText(e);
  }
}

function stop() {
  clearTimeout(timer);
  timer = null;
}

async function goHome() {
  stop();
  tile = null;
  show("home");
  await refreshMuted();
  const tick = async () => {
    if (await refreshState()) {
      renderHome();
      checkUpdate();
    }
    openTapped();
    if (tile === null && !$("home").hidden) timer = setTimeout(tick, STATE_EVERY);
  };
  await tick();
}

$("refresh").onclick = () => {
  closeSettings();
  goHome();
};

// Tile: chat (agents) or the coloured terminal (for debugging), and typing

const CHAT_EVERY = 1200;
let mode = "term"; // "chat" | "term"
let lastChat = "";
let chatEtag = "-"; // the PC's tag for the turns shown, so unchanged ones are not resent
let chatTurns = [];
const images = new Map(); // image key -> data URL, fetched once
const opened = new Set(); // keys of the thinking and tool turns the user opened
const expandedMsgs = new Set(); // keys of long assistant messages the user expanded
let chatAtEnd = true; // images load late: keep the end in view if it was
$("chat").onscroll = () => (chatAtEnd = nearBottom($("chat")));
// Tapping a message or a "Show more" button would otherwise blur the input
// and dismiss the keyboard; mousedown is where that default blur happens,
// and suppressing it there still lets the click (and details toggles) fire.
$("chat").addEventListener("mousedown", (event) => {
  if (document.activeElement === $("say-text")) event.preventDefault();
});

// Context used: read from `stats` (the same figures the PC's own stats pane
// shows), not counted here; null while the PC window is closed or the agent
// is untracked, so it is simply left off rather than shown as 0%.
let tileContextPercent = null;
async function pollStats(id) {
  try {
    const json = JSON.parse(await call("stats"));
    tileContextPercent = json.workspaces
      ?.flatMap((ws) => ws.agents ?? [])
      .find((a) => a.id === id)?.context_percent ?? null;
  } catch {
    tileContextPercent = null;
  }
}

function renderTileHead() {
  const h = harnessById(tile);
  $("tile-name").textContent = h ? h.name : `#${tile}`;
  const ctx = tileContextPercent != null ? `${Math.round(tileContextPercent)}% context` : null;
  $("tile-sub").textContent = h ? [h.status, h.agent_title || h.title, ctx].filter(Boolean).join(", ") : "closed";
  $("tabs").hidden = !h || h.kind === "shell";
}

function nearBottom(node) {
  return node.scrollHeight - node.scrollTop - node.clientHeight < 40;
}

function setMode(next) {
  mode = next;
  $("chat").hidden = mode !== "chat";
  $("screen").hidden = $("fit").hidden = $("history").hidden = mode !== "term";
  $("tab-chat").setAttribute("aria-selected", String(mode === "chat"));
  $("tab-term").setAttribute("aria-selected", String(mode === "term"));
  if (mode !== "chat") $("ask").hidden = true;
  lastChat = "";
  chatEtag = "-";
  poll();
}
$("tab-chat").onclick = () => setMode("chat");
$("tab-term").onclick = () => setMode("term");

async function pollScreen() {
  const id = tile;
  const screen = $("screen");
  const text = await call(showHistory ? `history ${id} 1000 ansi` : `screen ${id} ansi`);
  if (tile !== id) return;
  const stick = nearBottom(screen);
  screen.replaceChildren(ansiNodes(text));
  if (stick) screen.scrollTop = screen.scrollHeight;
}

// An image by key: shown from the cache, or fetched from the PC once.
function imageNode(id, key) {
  const img = el("img", { className: "shot", alt: "Image", onclick: () => openLightbox(img.src) });
  img.onload = () => chatAtEnd && ($("chat").scrollTop = $("chat").scrollHeight);
  img.dataset.key = key;
  if (images.has(key)) img.src = images.get(key);
  else if (!images.has(`${key}?`)) {
    images.set(`${key}?`, true);
    call(`image ${id} ${key}`)
      .then((url) => {
        images.set(key, url);
        for (const node of document.querySelectorAll(`img[data-key="${key}"]`)) node.src = url;
      })
      .catch(() => images.delete(`${key}?`));
  }
  return img;
}

// Thinking and tool calls fold open on tap; the chat is rebuilt on every
// change, so which ones are open is remembered by content.
function foldable(turn, className, summary, ...body) {
  const key = `${turn.role}|${turn.tool ?? ""}|${turn.text.slice(0, 200)}`;
  const node = el("details", { className, open: opened.has(key) }, el("summary", {}, ...summary), ...body);
  node.ontoggle = () => (node.open ? opened.add(key) : opened.delete(key));
  return node;
}

function turnNode(turn, id) {
  const shots = (turn.images ?? []).map((key) => imageNode(id, key));
  if (turn.role === "tool") {
    const head = [
      el("span", { className: "tool-name", textContent: turn.tool }),
      el("span", { className: "tool-text", textContent: turn.text }),
    ];
    const tool = turn.detail
      ? foldable(turn, `tool${turn.error ? " failed" : ""}`, head, el("pre", { className: "md-code", textContent: turn.detail }))
      : el("div", { className: `tool${turn.error ? " failed" : ""}` }, ...head);
    return shots.length ? el("div", { className: "tool-turn" }, tool, ...shots) : tool;
  }
  if (turn.role === "thinking") {
    return foldable(turn, "thinking", [el("span", { textContent: "Thinking" })], el("div", { className: "thought" }, markdown(turn.text)));
  }
  const expandKey = turn.text.slice(0, 200);
  const node = el("div", {
    className: `msg ${turn.role}${turn.role === "assistant" && expandedMsgs.has(expandKey) ? " expanded" : ""}`,
  });
  node.dataset.expandKey = expandKey;
  if (turn.role === "user") node.textContent = turn.text;
  else node.append(el("div", { className: "msg-body" }, markdown(turn.text)));
  node.append(...shots);
  if (turn.queued) {
    node.classList.add("queued");
    node.append(el("span", { className: "queued-label", textContent: "Queued" }));
  }
  return node;
}

// A run of two or more consecutive tool calls collapses into one "N tool
// calls" row; a single tool call still shows inline, as before.
function toolGroup(run, id) {
  const key = `group|${run.map((t) => `${t.tool ?? ""}|${t.text.slice(0, 80)}`).join(",")}`;
  const failed = run.some((t) => t.error);
  const node = el(
    "details",
    { className: `tool-group${failed ? " failed" : ""}`, open: opened.has(key) },
    el("summary", {}, el("span", { className: "tool-name", textContent: `${run.length} tool calls` })),
    el("div", { className: "tool-group-body" }, ...run.map((t) => turnNode(t, id))),
  );
  node.ontoggle = () => (node.open ? opened.add(key) : opened.delete(key));
  return node;
}

function chatNodes(turns, id) {
  const nodes = [];
  for (let i = 0; i < turns.length; ) {
    if (turns[i].role !== "tool") {
      nodes.push(turnNode(turns[i], id));
      i++;
      continue;
    }
    let j = i + 1;
    while (j < turns.length && turns[j].role === "tool") j++;
    const run = turns.slice(i, j);
    nodes.push(run.length > 1 ? toolGroup(run, id) : turnNode(run[0], id));
    i = j;
  }
  return nodes;
}

// A message just typed shows right away, with a small sending/sent icon
// under it, instead of waiting out the round trip to the PC in silence. It
// is dropped once the polled conversation actually contains it.
let pendingMsg = null; // { text, status: "sending" | "sent" }
function pendingNode(p) {
  const node = el("div", { className: "msg user pending" });
  node.textContent = p.text;
  node.append(el("span", { className: `pending-status ${p.status}`, textContent: p.status === "sending" ? "Sending" : "Sent" }));
  return node;
}

function chatKey(h) {
  return `${chatEtag}|${h?.status}|${pendingMsg ? `${pendingMsg.text}|${pendingMsg.status}` : ""}`;
}

function renderChat() {
  const h = harnessById(tile);
  lastChat = chatKey(h);
  if (pendingMsg && chatTurns.some((t) => t.role === "user" && t.text === pendingMsg.text)) pendingMsg = null;
  const chat = $("chat");
  const stick = nearBottom(chat);
  // A queued prompt (typed while the agent was busy) is rendered pinned to
  // the bottom, in the order it was typed, rather than wherever it fell
  // chronologically: otherwise it is stranded above everything the agent
  // does afterward, however long that takes, instead of tracking its real
  // state (still queued, or gone once it is actually taken up).
  const turns = chatTurns.filter((t) => !t.queued);
  const queuedTurns = chatTurns.filter((t) => t.queued);
  chat.replaceChildren(
    ...(turns.length || queuedTurns.length || pendingMsg
      ? chatNodes(turns, tile)
      : [el("p", { className: "empty", textContent: "No messages yet." })]),
    ...queuedTurns.map((t) => turnNode(t, tile)),
    ...(pendingMsg ? [pendingNode(pendingMsg)] : []),
    ...(h?.status === "working" ? [el("div", { className: "busy", textContent: "Working" })] : []),
  );
  // A very long answer shows its first 4 lines (.msg-body's own CSS line
  // clamp); scrollHeight still reports the full, unclamped height, so
  // comparing it to clientHeight finds the ones that are actually cut off.
  // "Show more" sits below the text, in flow, never over it; expanding
  // keeps that spot in place on screen (the new lines appear above it) by
  // scrolling down by exactly the height the message gained.
  for (const msg of chat.querySelectorAll(".msg.assistant:not(.expanded)")) {
    const body = msg.querySelector(".msg-body");
    if (body.scrollHeight > body.clientHeight + 2) {
      const more = el("button", { type: "button", className: "show-more", textContent: "Show more" });
      more.onclick = () => {
        const before = chat.scrollHeight;
        expandedMsgs.add(msg.dataset.expandKey);
        msg.classList.add("expanded");
        more.remove();
        chat.scrollTop += chat.scrollHeight - before;
      };
      msg.append(more);
    }
  }
  if (stick) chat.scrollTop = chat.scrollHeight;
}

async function pollChat() {
  const id = tile;
  const h = harnessById(id);
  const reply = await call(`conversation ${id} 80 ${chatEtag}`);
  if (tile !== id) return;
  if (reply !== "same") {
    const cut = reply.indexOf("\n");
    chatEtag = reply.slice(0, cut);
    chatTurns = JSON.parse(reply.slice(cut + 1));
  }
  if (chatKey(h) !== lastChat) renderChat();
  // A question or permission prompt lives only on the terminal: its choices
  // become buttons. Without numbered choices, Confirm and Cancel stand in.
  // Claude's questions ring no bell: an AskUserQuestion call without an
  // answer yet (its detail has no output after the input) is one too.
  const last = chatTurns[chatTurns.length - 1];
  const pending = last?.tool === "AskUserQuestion" && !last.detail?.includes("\n\n") && h?.status !== "working";
  const asking = h?.status === "needs-input" || pending;
  $("ask").hidden = !asking;
  if (asking) {
    const screen = await call(`screen ${id}`);
    if (tile !== id) return;
    const { options, question } = promptOptions(screen);
    const oc = options.length ? null : opencodePermission(screen);
    const tail = screen.split("\n").filter((l) => l.trim()).slice(-8).join("\n");
    $("ask-question").textContent = options.length ? question : oc ? oc.question : tail;
    const choice = (label, ...lines) => el("button", { onclick: () => act(...lines) }, label);
    $("ask-options").replaceChildren(
      ...(options.length
        ? options.map((o) => choice(o.label, `send ${id} ${o.n}`))
        : oc
          ? oc.options.map((o) => choice(o.label, `key ${id} ${o.keys.join(" ")}`))
          : [choice("Confirm", `key ${id} enter`), choice("Cancel", `key ${id} escape`)]),
    );
  }
}

// The numbered choices of a question or permission prompt on an agent's
// screen, and the lines asking it. Claude numbers its choices (`❯ 1. Yes`),
// for its questions and its permission prompts alike; typing the number picks
// one. Plain text, no colour escapes.
function promptOptions(screen) {
  const lines = screen.split("\n").map((l) => l.replace(/[│┃║╭╮╰╯]/g, "").trimEnd());
  const option = /^\s*(?:[❯›>]\s*)?(\d{1,2})[.)]\s+(.+?)\s*$/;
  const rule = /^\s*[─━═-]{3,}\s*$/;
  let first = -1;
  let last = -1;
  const options = [];
  for (let i = lines.length - 1; i >= 0; i--) {
    const m = lines[i].match(option);
    if (m) {
      if (last < 0) last = i;
      first = i;
      options.unshift({ n: m[1], label: m[2].replace(/\s*\(esc\)$/i, "") });
    } else if (last >= 0 && lines[i].trim() && !/^\s{3,}/.test(lines[i]) && !rule.test(lines[i])) {
      // An unindented line ends the list; indented ones are option details,
      // and rules may split it (Claude's "Chat about this").
      break;
    }
  }
  // The question: the lines above the choices, up to the rule over them.
  const above = first < 0 ? [] : lines.slice(0, first);
  const top = above.findLastIndex((l) => rule.test(l));
  const question = above.slice(top + 1).filter((l) => l.trim()).slice(-6);
  return { options, question: question.map((l) => l.trim()).join("\n") };
}

// opencode's permission prompt has no numbers to type: a single row of
// button-like labels ("Allow once   Always allow   Reject"), picked with
// Left/Right and Enter, identified by opencode's own hint text at the end of
// that row. Without this, it fell through to a raw terminal dump and a
// generic Confirm/Cancel that could not reach "Always allow" at all.
// Which option is already highlighted is not visible in plain (uncoloured)
// text, so every pick first goes all the way left (navigation clamps at the
// first option, it does not wrap) before stepping right to the one wanted.
function opencodePermission(screen) {
  const lines = screen.split("\n").map((l) => l.replace(/[│┃║╭╮╰╯]/g, "").trimEnd());
  // A narrow tile wraps the hints onto their own line below the labels
  // instead of sharing the labels' line; the hints are found either way,
  // and the labels come from whichever of those two lines actually has them.
  const hintRow = lines.findIndex((l) => /select/i.test(l) && /enter\s+confirm\s*$/i.test(l.trim()));
  if (hintRow < 0) return null;
  const stripHints = (l) =>
    l
      .replace(/ctrl\+f\s+fullscreen/gi, "")
      .replace(/⇆\s*select/gi, "")
      .replace(/enter\s+confirm/gi, "")
      .trim();
  let labelRow = hintRow;
  let rest = stripHints(lines[hintRow]);
  if (!rest) {
    labelRow = hintRow - 1;
    while (labelRow >= 0 && !lines[labelRow].trim()) labelRow--;
    rest = labelRow >= 0 ? lines[labelRow].trim() : "";
  }
  const labels = rest.split(/\s{2,}/).map((s) => s.trim()).filter(Boolean);
  if (labels.length < 2) return null;
  const options = labels.map((label, i) => ({
    label,
    keys: [...Array(labels.length).fill("left"), ...Array(i).fill("right"), "enter"],
  }));
  const question = [];
  let gap = 0;
  for (let i = labelRow - 1; i >= 0 && question.length < 4; i--) {
    if (!lines[i].trim()) {
      // One blank line separates "Permission required" from the command;
      // two means the box above it ended.
      if (question.length && ++gap > 1) break;
      continue;
    }
    gap = 0;
    question.unshift(lines[i].trim());
  }
  return { options, question: question.join("\n") };
}


async function poll() {
  const id = tile;
  try {
    if (mode === "chat") await pollChat();
    else if (!showHistory) await pollScreen();
    if (tile === id) $("tile-error").textContent = "";
  } catch (e) {
    if (tile === id) $("tile-error").textContent = errText(e);
  }
  if (tile === id) updateSendButton();
}

function openTile(id) {
  stop();
  tile = id;
  showHistory = false;
  $("history").setAttribute("aria-pressed", "false");
  $("screen").textContent = "";
  $("chat").textContent = "";
  tileContextPercent = null;
  renderTileHead();
  show("tile");
  history.pushState({ tile: id }, "");
  const h = harnessById(id);
  setMode(h && h.kind !== "shell" ? "chat" : "term");
  pendingMsg = null;
  updateSendButton();
  let last = Date.now();
  const tick = async () => {
    if (tile !== id) return;
    await poll();
    if (Date.now() - last > STATE_EVERY) {
      last = Date.now();
      const h2 = harnessById(id);
      if (await refreshState()) renderTileHead();
      if (h2 && h2.kind !== "shell") {
        await pollStats(id);
        if (tile === id) renderTileHead();
      }
      openTapped();
    }
    if (tile === id) timer = setTimeout(tick, mode === "chat" ? CHAT_EVERY : SCREEN_EVERY);
  };
  timer = setTimeout(tick, mode === "chat" ? CHAT_EVERY : SCREEN_EVERY);
}

// Image lightbox: tap a chat image to open it full-screen; pinch (two
// pointers) zooms, drag pans while zoomed, a tap while unzoomed (or no
// movement) closes it.
const lightbox = $("lightbox");
const lightboxImg = $("lightbox-img");
let lbScale = 1;
let lbX = 0;
let lbY = 0;
let lbStart = null;
let lbMoved = false;
const lbPointers = new Map();

function lbApply() {
  lightboxImg.style.transform = `translate(${lbX}px, ${lbY}px) scale(${lbScale})`;
}
function lbSnapshot() {
  const pts = [...lbPointers.values()];
  const dist = pts.length === 2 ? Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y) : null;
  lbStart = {
    cx: pts.reduce((s, p) => s + p.x, 0) / pts.length,
    cy: pts.reduce((s, p) => s + p.y, 0) / pts.length,
    dist,
    scale: lbScale,
    x: lbX,
    y: lbY,
  };
}
function openLightbox(src) {
  lightboxImg.src = src;
  lbScale = 1;
  lbX = lbY = 0;
  lbApply();
  lightbox.hidden = false;
  history.pushState({ lightbox: true }, "");
}
function closeLightbox() {
  if (lightbox.hidden) return;
  lightbox.hidden = true;
  if (history.state?.lightbox) history.back();
}
lightbox.onpointerdown = (event) => {
  lightbox.setPointerCapture(event.pointerId);
  lbPointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
  lbSnapshot();
  lbMoved = false;
};
lightbox.onpointermove = (event) => {
  if (!lbPointers.has(event.pointerId)) return;
  lbPointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
  const pts = [...lbPointers.values()];
  const cx = pts.reduce((s, p) => s + p.x, 0) / pts.length;
  const cy = pts.reduce((s, p) => s + p.y, 0) / pts.length;
  if (pts.length === 2 && lbStart.dist) {
    const dist = Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y);
    lbScale = Math.min(6, Math.max(1, lbStart.scale * (dist / lbStart.dist)));
  }
  if (lbScale > 1.02 || pts.length === 2) {
    lbX = lbStart.x + (cx - lbStart.cx);
    lbY = lbStart.y + (cy - lbStart.cy);
  }
  if (Math.abs(cx - lbStart.cx) + Math.abs(cy - lbStart.cy) > 6) lbMoved = true;
  lbApply();
};
const lbRelease = (event) => {
  lbPointers.delete(event.pointerId);
  if (lbPointers.size) {
    lbSnapshot();
    return;
  }
  if (!lbMoved) {
    if (lbScale > 1.02) {
      lbScale = 1;
      lbX = lbY = 0;
      lbApply();
    } else closeLightbox();
  } else if (lbScale <= 1.02) {
    lbScale = 1;
    lbX = lbY = 0;
    lbApply();
  }
};
lightbox.onpointerup = lbRelease;
lightbox.onpointercancel = lbRelease;

window.addEventListener("popstate", () => {
  if (scanning) cancelScan();
  else if (!lightbox.hidden) lightbox.hidden = true;
  else if (!$("theme-picker").hidden) $("theme-picker").hidden = true;
  else if (!$("settings-picker").hidden) $("settings-picker").hidden = true;
  else if (!$("harness-menu").hidden) $("harness-menu").hidden = true;
  else if (tile !== null) goHome();
});
$("back").onclick = () => history.back();

$("history").onclick = async () => {
  showHistory = !showHistory;
  $("history").setAttribute("aria-pressed", String(showHistory));
  await pollScreen().catch((e) => ($("tile-error").textContent = errText(e)));
};

// The keyboard opening shrinks the view: keep the latest lines in view.
for (const id of ["screen", "chat"]) {
  new ResizeObserver(() => ($(id).scrollTop = $(id).scrollHeight)).observe($(id));
}

$("fit").onclick = () => {
  const fit = $("screen").classList.toggle("fit");
  $("fit").setAttribute("aria-pressed", String(fit));
};

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

// Control lines in order; a number waits that many ms.
async function act(...lines) {
  try {
    for (const line of lines) typeof line === "number" ? await sleep(line) : await call(line);
    showHistory = false;
    $("history").setAttribute("aria-pressed", "false");
    setTimeout(poll, 150);
  } catch (e) {
    $("tile-error").textContent = errText(e);
  }
}

// Closing ends the agent for good (its tmux session is killed).
$("close-tile").onclick = async () => {
  const h = harnessById(tile);
  if (!confirm(`Close ${h?.name ?? "this tile"}? Its terminal and what runs in it end.`)) return;
  try {
    await call(`close ${tile}`);
    history.back();
  } catch (e) {
    $("tile-error").textContent = errText(e);
  }
};

async function say(interrupt) {
  const text = $("say-text").value.replace(/[\r\n]+/g, " ").trim();
  $("say-text").value = "";
  updateSendButton();
  growSayText();
  const h = harnessById(tile);
  // Esc stops the turn (opencode wants it twice), as urgent mail does; only
  // while working, since Esc would answer a waiting dialog.
  const stop = interrupt && h?.status === "working" ? (h.kind === "opencode" ? 2 : 1) : 0;
  const esc = Array.from({ length: stop }, () => [`key ${tile} escape`, 150]).flat();
  if (text) {
    pendingMsg = { text, status: "sending" };
    renderChat();
  }
  await act(...esc, ...(stop ? [300] : []), ...(text ? [`send ${tile} ${text}`] : []), `key ${tile} enter`);
  if (pendingMsg && pendingMsg.text === text) {
    pendingMsg.status = "sent";
    renderChat();
    // A fallback in case the PC never reports this exact text back (it
    // rarely differs, but should not stay "sent" forever if it does).
    const mine = pendingMsg;
    setTimeout(() => {
      if (pendingMsg === mine) {
        pendingMsg = null;
        renderChat();
      }
    }, 2000);
  }
}

// With no text typed, tapping Send interrupts the agent instead (no
// trailing Enter, since that could answer a waiting dialog instead of
// just stopping it). With text typed, tapping sends, as before.
function interruptOnly() {
  const h = harnessById(tile);
  if (h?.status !== "working") return;
  const esc = Array.from({ length: h.kind === "opencode" ? 2 : 1 }, () => [`key ${tile} escape`, 150]).flat();
  act(...esc);
}

function updateSendButton() {
  const h = harnessById(tile);
  const interrupting = !$("say-text").value.trim() && h?.status === "working";
  $("say-go").classList.toggle("interrupt", interrupting);
  $("say-go").setAttribute("aria-label", interrupting ? "Stop the agent" : "Send, hold to interrupt");
  $("say-go").querySelector(".icon").textContent = String.fromCodePoint(interrupting ? 0xe047 : 0xe163);
}

// Grows with the text up to a limit, like Signal, so editing older lines
// does not need to happen inside a one-line sliver; the textarea itself
// scrolls past that limit.
function growSayText() {
  const t = $("say-text");
  t.style.height = "auto";
  t.style.height = `${t.scrollHeight}px`;
}
$("say-text").oninput = () => {
  updateSendButton();
  growSayText();
};

// Holding Send offers to interrupt the agent first; only meaningful with
// text typed, since with none, a tap already interrupts.
let held = false;
let holdTimer = null;
$("say-go").onpointerdown = () => {
  held = false;
  if (!$("say-text").value.trim()) return;
  holdTimer = setTimeout(() => {
    held = true;
    $("send-menu").hidden = false;
  }, 450);
};
$("say-go").onpointerup = $("say-go").onpointercancel = $("say-go").onpointerleave = () => clearTimeout(holdTimer);
$("say-go").oncontextmenu = (event) => event.preventDefault();
$("send-interrupt").onclick = () => {
  $("send-menu").hidden = true;
  say(true);
};
document.addEventListener("pointerdown", (event) => {
  if (!$("send-menu").contains(event.target) && event.target.closest("#say-go") === null) $("send-menu").hidden = true;
});

$("say").onsubmit = (event) => {
  event.preventDefault();
  if (held) {
    held = false;
    return;
  }
  if (!$("say-text").value.trim() && harnessById(tile)?.status === "working") interruptOnly();
  else say(false);
};

// Updates: new builds come from the update server (see src-tauri update).

let updateChecked = 0;
async function checkUpdate() {
  if (Date.now() - updateChecked < 60000) return;
  updateChecked = Date.now();
  try {
    const build = await invoke("update_available");
    $("update").hidden = build == null;
    if (build != null) $("update-text").textContent = `A new version of the app is available (build ${build}).`;
  } catch {
    // Offline: try again on a later refresh.
    updateChecked = 0;
  }
}

// Real bytes read/total from the native download, polled while it runs, so
// "Downloading..." is numbers that move (or, if stuck, visibly don't) instead
// of a static word; the native side also now fails within ~20s of silence
// with a specific reason, instead of hanging up to 120s unreadably.
function formatMB(n) {
  return (n / (1024 * 1024)).toFixed(1);
}
$("update-go").onclick = async () => {
  $("update-go").disabled = true;
  $("update-text").textContent = "Connecting to the update server...";
  const progressTimer = setInterval(async () => {
    try {
      const [read, total] = await invoke("download_progress");
      if (read > 0) {
        $("update-text").textContent = total
          ? `Downloading... ${formatMB(read)} / ${formatMB(total)} MB`
          : `Downloading... ${formatMB(read)} MB`;
      }
    } catch {
      // Keep showing the last known progress.
    }
  }, 400);
  try {
    await invoke("update");
    $("update-text").textContent = "Downloaded. Confirm the install in the dialog.";
  } catch (e) {
    $("update-text").textContent = `Update failed: ${errText(e)}`;
  } finally {
    clearInterval(progressTimer);
    $("update-go").disabled = false;
  }
};

// Alerts: the Rust side posts them only while the page is hidden; a tapped
// one opens its tile.

async function openTapped() {
  const harness = await invoke("take_opened").catch(() => 0);
  if (harness && $("pair").hidden && harness !== tile) openTile(harness);
}

document.addEventListener("visibilitychange", () => {
  invoke("set_visible", { on: !document.hidden });
  if (!document.hidden) openTapped();
});
invoke("set_visible", { on: !document.hidden });

// Start

(async () => {
  try {
    const paired = await invoke("paired");
    if (paired) {
      $("host").textContent = paired.host;
      await goHome();
      openTapped();
    } else {
      show("pair");
    }
  } catch (e) {
    show("pair");
    $("pair-error").textContent = errText(e);
  }
})();
