// The agents' Markdown as DOM. Builds nodes and sets textContent only, never
// innerHTML, so nothing from the PC can inject markup.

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
