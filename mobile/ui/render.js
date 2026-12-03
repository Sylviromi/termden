// PC output as DOM: terminal colours (the SGR escapes tmux sends) and the
// agents' Markdown. Builds nodes and sets textContent only, never innerHTML,
// so nothing from the PC can inject markup.

// Catppuccin Mocha's terminal colours, the same 16 termden uses.
const ANSI = [
  "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
  "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
];

function color256(n) {
  if (n < 16) return ANSI[n];
  if (n < 232) {
    const level = [0, 95, 135, 175, 215, 255];
    n -= 16;
    return `rgb(${level[Math.floor(n / 36)]},${level[Math.floor(n / 6) % 6]},${level[n % 6]})`;
  }
  const g = 8 + 10 * (n - 232);
  return `rgb(${g},${g},${g})`;
}

// Apply one `ESC [ ... m` to the pen.
function sgr(pen, params) {
  const codes = params ? params.split(";").map(Number) : [0];
  for (let i = 0; i < codes.length; i++) {
    const c = codes[i];
    if (c === 0) for (const k of Object.keys(pen)) delete pen[k];
    else if (c === 1) pen.bold = true;
    else if (c === 2) pen.dim = true;
    else if (c === 3) pen.italic = true;
    else if (c === 4) pen.underline = true;
    else if (c === 7) pen.inverse = true;
    else if (c === 22) pen.bold = pen.dim = false;
    else if (c === 23) pen.italic = false;
    else if (c === 24) pen.underline = false;
    else if (c === 27) pen.inverse = false;
    else if (c >= 30 && c <= 37) pen.fg = ANSI[c - 30];
    else if (c >= 90 && c <= 97) pen.fg = ANSI[c - 82];
    else if (c >= 40 && c <= 47) pen.bg = ANSI[c - 40];
    else if (c >= 100 && c <= 107) pen.bg = ANSI[c - 92];
    else if (c === 39) delete pen.fg;
    else if (c === 49) delete pen.bg;
    else if (c === 38 || c === 48) {
      const key = c === 38 ? "fg" : "bg";
      if (codes[i + 1] === 5) {
        pen[key] = color256(codes[i + 2]);
        i += 2;
      } else if (codes[i + 1] === 2) {
        pen[key] = `rgb(${codes[i + 2]},${codes[i + 3]},${codes[i + 4]})`;
        i += 4;
      }
    }
  }
}

function styled(text, pen) {
  if (!Object.values(pen).some(Boolean)) return document.createTextNode(text);
  const span = document.createElement("span");
  span.textContent = text;
  const fg = pen.inverse ? pen.bg || "var(--base)" : pen.fg;
  const bg = pen.inverse ? pen.fg || "var(--text)" : pen.bg;
  if (fg) span.style.color = fg;
  if (bg) span.style.backgroundColor = bg;
  if (pen.bold) span.style.fontWeight = "bold";
  if (pen.dim) span.style.opacity = "0.6";
  if (pen.italic) span.style.fontStyle = "italic";
  if (pen.underline) span.style.textDecoration = "underline";
  return span;
}

// Terminal text with SGR escapes, as coloured nodes.
function ansiNodes(text) {
  const out = document.createDocumentFragment();
  const pen = {};
  const escape = /\x1b\[([0-9;]*)m/g;
  let last = 0;
  for (let m; (m = escape.exec(text)); last = escape.lastIndex) {
    if (m.index > last) out.append(styled(text.slice(last, m.index), pen));
    sgr(pen, m[1]);
  }
  if (last < text.length) out.append(styled(text.slice(last), pen));
  return out;
}

// `code` and **bold** inside a line.
function inline(text, parent) {
  for (const part of text.split(/(`[^`]+`|\*\*[^*]+\*\*)/)) {
    if (!part) continue;
    if (part.startsWith("`") && part.endsWith("`") && part.length > 2) {
      parent.append(Object.assign(document.createElement("code"), { textContent: part.slice(1, -1) }));
    } else if (part.startsWith("**") && part.endsWith("**") && part.length > 4) {
      parent.append(Object.assign(document.createElement("strong"), { textContent: part.slice(2, -2) }));
    } else {
      parent.append(part);
    }
  }
}

// The Markdown agents write: fenced code, headings, lists, paragraphs.
function markdown(text) {
  const out = document.createDocumentFragment();
  let code = null; // open fenced block
  let list = null; // open list
  let para = null; // open paragraph
  const close = () => (list = para = null);
  for (const line of text.split("\n")) {
    if (/^\s*```/.test(line)) {
      if (code) {
        code = null;
      } else {
        close();
        code = Object.assign(document.createElement("pre"), { className: "md-code" });
        out.append(code);
      }
      continue;
    }
    if (code) {
      code.textContent += (code.textContent ? "\n" : "") + line;
      continue;
    }
    const heading = line.match(/^#{1,6}\s+(.*)/);
    const item = line.match(/^\s*(?:[-*]|\d+[.)])\s+(.*)/);
    if (!line.trim()) {
      close();
    } else if (heading) {
      close();
      const h = Object.assign(document.createElement("p"), { className: "md-h" });
      inline(heading[1], h);
      out.append(h);
    } else if (item) {
      para = null;
      if (!list) out.append((list = document.createElement("ul")));
      const li = document.createElement("li");
      inline(item[1], li);
      list.append(li);
    } else {
      list = null;
      if (para) para.append(" ");
      else out.append((para = document.createElement("p")));
      inline(line.trim(), para);
    }
  }
  return out;
}
