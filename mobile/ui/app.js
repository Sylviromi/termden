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
  list.replaceChildren(
    ...state.workspaces
      .filter((ws) => ws.harnesses.length || ws.id === state.active)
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
  );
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
    if (await refreshState()) renderHome();
    if (tile === null && !$("home").hidden) timer = setTimeout(tick, STATE_EVERY);
  };
  await tick();
}

$("refresh").onclick = goHome;

// Tile: live screen, keys and typing

function renderTileHead() {
  const h = harnessById(tile);
  $("tile-name").textContent = h ? h.name : `#${tile}`;
  $("tile-sub").textContent = h ? [h.status, h.agent_title || h.title].filter(Boolean).join(", ") : "closed";
}

function nearBottom(node) {
  return node.scrollHeight - node.scrollTop - node.clientHeight < 40;
}

async function pollScreen() {
  const id = tile;
  const screen = $("screen");
  try {
    const text = await call(showHistory ? `history ${id} 1000` : `screen ${id}`);
    if (tile !== id) return;
    const stick = nearBottom(screen);
    if (screen.textContent !== text) screen.textContent = text;
    if (stick) screen.scrollTop = screen.scrollHeight;
    $("tile-error").textContent = "";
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
  renderTileHead();
  show("tile");
  history.pushState({ tile: id }, "");
  let last = 0;
  const tick = async () => {
    if (tile !== id) return;
    if (!showHistory) await pollScreen();
    if (Date.now() - last > STATE_EVERY) {
      last = Date.now();
      if (await refreshState()) renderTileHead();
    }
    if (tile === id) timer = setTimeout(tick, SCREEN_EVERY);
  };
  tick();
}

window.addEventListener("popstate", () => {
  if (scanning) cancelScan();
  else if (tile !== null) goHome();
});
$("back").onclick = () => history.back();

$("history").onclick = async () => {
  showHistory = !showHistory;
  $("history").setAttribute("aria-pressed", String(showHistory));
  await pollScreen();
};

// The keyboard opening shrinks the screen: keep the prompt in view.
new ResizeObserver(() => {
  const screen = $("screen");
  screen.scrollTop = screen.scrollHeight;
}).observe($("screen"));

$("fit").onclick = () => {
  const fit = $("screen").classList.toggle("fit");
  $("fit").setAttribute("aria-pressed", String(fit));
};

async function act(...lines) {
  try {
    for (const line of lines) await call(line);
    showHistory = false;
    $("history").setAttribute("aria-pressed", "false");
    setTimeout(pollScreen, 120);
  } catch (e) {
    $("tile-error").textContent = errText(e);
  }
}

for (const button of document.querySelectorAll(".keys button")) {
  const key = button.dataset.key;
  // Digits answer agent menus; typed as text, not as key names.
  button.onclick = () => act(/^\d$/.test(key) ? `send ${tile} ${key}` : `key ${tile} ${key}`);
}

$("say").onsubmit = (event) => {
  event.preventDefault();
  const text = $("say-text").value.replace(/[\r\n]+/g, " ");
  $("say-text").value = "";
  act(...(text.trim() ? [`send ${tile} ${text}`] : []), `key ${tile} enter`);
};

// Start

(async () => {
  try {
    const paired = await invoke("paired");
    if (paired) {
      $("host").textContent = paired.host;
      goHome();
    } else {
      show("pair");
    }
  } catch (e) {
    show("pair");
    $("pair-error").textContent = errText(e);
  }
})();
