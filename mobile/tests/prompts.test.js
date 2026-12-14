// node --test mobile/tests
const test = require("node:test");
const assert = require("node:assert");
const { promptOptions, opencodePermission } = require("../ui/prompts.js");

test("claude permission prompt in a box", () => {
  const screen = [
    "╭──────────────────────────────────────╮",
    "│ Bash command                         │",
    "│                                      │",
    "│   cargo build -p termden             │",
    "│                                      │",
    "│ Do you want to proceed?              │",
    "│ ❯ 1. Yes                             │",
    "│   2. Yes, and don't ask again        │",
    "│   3. No, and tell Claude what to do differently (esc) │",
    "╰──────────────────────────────────────╯",
  ].join("\n");
  const { options, question } = promptOptions(screen);
  assert.deepStrictEqual(
    options.map((o) => [o.n, o.label]),
    [["1", "Yes"], ["2", "Yes, and don't ask again"], ["3", "No, and tell Claude what to do differently"]],
  );
  assert.strictEqual(question, "Bash command\ncargo build -p termden\nDo you want to proceed?");
});

test("claude question: details and a rule inside the list", () => {
  const screen = [
    "● earlier output, 1. not an option",
    "────────────────────────",
    " ☐ Approach",
    "",
    "Which approach?",
    "",
    "❯ 1. Fast",
    "     Quick but rough",
    "  2. Careful",
    "     Slow",
    "────────────────────────",
    "  3. Chat about this",
  ].join("\n");
  const { options, question } = promptOptions(screen);
  assert.deepStrictEqual(options.map((o) => o.label), ["Fast", "Careful", "Chat about this"]);
  assert.strictEqual(question, "☐ Approach\nWhich approach?");
});

test("claude's model switch dialog, under a block rule", () => {
  const screen = ["● OK", "✻ Sautéed for 7s", "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔", "   Switch model?", "", "   ❯ 1. Yes, switch to Haiku 4.5", "     2. No, go back"].join("\n");
  const { options, question, below } = promptOptions(screen);
  assert.deepStrictEqual(options.map((o) => o.label), ["Yes, switch to Haiku 4.5", "No, go back"]);
  assert.strictEqual(question, "Switch model?");
  assert.strictEqual(below, 0);
});

test("a numbered list in a reply sits above the input box", () => {
  const screen = ["● Two ways:", "  1. Fast", "  2. Careful", "────", "❯ ", "────", "  /mnt/Projects/termden", "  ⏵⏵ auto mode on"].join("\n");
  const { options, below } = promptOptions(screen);
  assert.strictEqual(options.length, 2);
  assert.ok(below > 2);
});

test("no prompt, no options", () => {
  assert.deepStrictEqual(promptOptions("just some output\n> ").options, []);
  assert.strictEqual(opencodePermission("just some output"), null);
});

test("opencode permission, hints on the labels' line", () => {
  const screen = [
    "┃ Permission required",
    "┃",
    "┃ $ rm -rf build",
    "",
    "┃ Allow once   Always allow   Reject        ⇆ select  enter confirm",
  ].join("\n");
  const p = opencodePermission(screen);
  assert.deepStrictEqual(p.options.map((o) => o.label), ["Allow once", "Always allow", "Reject"]);
  assert.deepStrictEqual(p.options[1].keys, ["left", "left", "left", "right", "enter"]);
  assert.strictEqual(p.question, "Permission required\n$ rm -rf build");
});

test("opencode permission, hints wrapped below a narrow tile", () => {
  const screen = ["Permission required", "", "Allow once  Reject", "", "⇆ select  enter confirm"].join("\n");
  const p = opencodePermission(screen);
  assert.deepStrictEqual(p.options.map((o) => o.label), ["Allow once", "Reject"]);
  assert.strictEqual(p.question, "Permission required");
});
