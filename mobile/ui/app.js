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
              ? ws.harnesses.map(harnessRow)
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

function harnessRow(h) {
  const sub = h.agent_title || h.title || (h.kind === "shell" ? "shell" : h.status);
  return el(
    "button",
    { className: "harness", onclick: () => openTile(h.id) },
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

$("refresh").onclick = goHome;

// Tile: chat (agents) or the coloured terminal (for debugging), and typing

const CHAT_EVERY = 1200;
let mode = "term"; // "chat" | "term"
let lastChat = "";
let chatEtag = "-"; // the PC's tag for the turns shown, so unchanged ones are not resent
let chatTurns = [];
const images = new Map(); // image key -> data URL, fetched once
const opened = new Set(); // keys of the thinking and tool turns the user opened
let chatAtEnd = true; // images load late: keep the end in view if it was
$("chat").onscroll = () => (chatAtEnd = nearBottom($("chat")));

function renderTileHead() {
  const h = harnessById(tile);
  $("tile-name").textContent = h ? h.name : `#${tile}`;
  $("tile-sub").textContent = h ? [h.status, h.agent_title || h.title].filter(Boolean).join(", ") : "closed";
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
  const img = el("img", { className: "shot", alt: "Image" });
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
  const node = el("div", { className: `msg ${turn.role}` });
  if (turn.role === "user") node.textContent = turn.text;
  else node.append(markdown(turn.text));
  node.append(...shots);
  if (turn.queued) {
    node.classList.add("queued");
    node.append(el("span", { className: "queued-label", textContent: "Queued" }));
  }
  return node;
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
  const chat = $("chat");
  const key = chatEtag + h?.status;
  if (key !== lastChat) {
    lastChat = key;
    const stick = nearBottom(chat);
    const turns = chatTurns;
    chat.replaceChildren(
      ...(turns.length ? turns.map((t) => turnNode(t, id)) : [el("p", { className: "empty", textContent: "No messages yet." })]),
      ...(h?.status === "working" ? [el("div", { className: "busy", textContent: "Working" })] : []),
    );
    if (stick) chat.scrollTop = chat.scrollHeight;
  }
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
    const tail = screen.split("\n").filter((l) => l.trim()).slice(-8).join("\n");
    $("ask-question").textContent = options.length ? question : tail;
    const choice = (label, ...lines) => el("button", { onclick: () => act(...lines) }, label);
    $("ask-options").replaceChildren(
      ...(options.length
        ? options.map((o) => choice(o.label, `send ${id} ${o.n}`))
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


async function poll() {
  const id = tile;
  try {
    if (mode === "chat") await pollChat();
    else if (!showHistory) await pollScreen();
    if (tile === id) $("tile-error").textContent = "";
  } catch (e) {
    if (tile === id) $("tile-error").textContent = errText(e);
  }
}

function openTile(id) {
  stop();
  tile = id;
  showHistory = false;
  $("history").setAttribute("aria-pressed", "false");
  $("screen").textContent = "";
  $("chat").textContent = "";
  renderTileHead();
  show("tile");
  history.pushState({ tile: id }, "");
  const h = harnessById(id);
  setMode(h && h.kind !== "shell" ? "chat" : "term");
  let last = Date.now();
  const tick = async () => {
    if (tile !== id) return;
    await poll();
    if (Date.now() - last > STATE_EVERY) {
      last = Date.now();
      if (await refreshState()) renderTileHead();
      openTapped();
    }
    if (tile === id) timer = setTimeout(tick, mode === "chat" ? CHAT_EVERY : SCREEN_EVERY);
  };
  timer = setTimeout(tick, mode === "chat" ? CHAT_EVERY : SCREEN_EVERY);
}

window.addEventListener("popstate", () => {
  if (scanning) cancelScan();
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

function say(interrupt) {
  const text = $("say-text").value.replace(/[\r\n]+/g, " ");
  $("say-text").value = "";
  const h = harnessById(tile);
  // Esc stops the turn (opencode wants it twice), as urgent mail does; only
  // while working, since Esc would answer a waiting dialog.
  const stop = interrupt && h?.status === "working" ? (h.kind === "opencode" ? 2 : 1) : 0;
  const esc = Array.from({ length: stop }, () => [`key ${tile} escape`, 150]).flat();
  act(...esc, ...(stop ? [300] : []), ...(text.trim() ? [`send ${tile} ${text}`] : []), `key ${tile} enter`);
}

// Holding Send offers to interrupt the agent first.
let held = false;
let holdTimer = null;
$("say-go").onpointerdown = () => {
  held = false;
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
  say(false);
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

$("update-go").onclick = async () => {
  $("update-go").disabled = true;
  $("update-text").textContent = "Downloading...";
  try {
    await invoke("update");
    $("update-text").textContent = "Confirm the install in the dialog.";
  } catch (e) {
    $("update-text").textContent = `Update failed: ${errText(e)}`;
  } finally {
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
