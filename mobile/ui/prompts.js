// Screen scraping for the tile view's answer buttons: a waiting question or
// permission prompt exists only on the agent's terminal, so its choices are
// read off the plain screen text.

// The numbered choices of a question or permission prompt on an agent's
// screen, and the lines asking it. Claude numbers its choices (`❯ 1. Yes`),
// for its questions and its permission prompts alike; typing the number picks
// one. Plain text, no colour escapes. `below`: non-empty lines under them.
function promptOptions(screen) {
  const lines = screen.split("\n").map((l) => l.replace(/[│┃║╭╮╰╯]/g, "").trimEnd());
  const option = /^\s*(?:[❯›>]\s*)?(\d{1,2})[.)]\s+(.+?)\s*$/;
  const rule = /^\s*[─━═▔▁-]{3,}\s*$/;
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
  // Non-empty lines under the choices: a real prompt sits at the bottom, a
  // numbered list in the agent's reply has its input box below it.
  const below = last < 0 ? 0 : lines.slice(last + 1).filter((l) => l.trim()).length;
  return { options, question: question.map((l) => l.trim()).join("\n"), below };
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

if (typeof module !== "undefined") module.exports = { promptOptions, opencodePermission };
