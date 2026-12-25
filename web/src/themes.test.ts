import assert from "node:assert/strict";
import { test } from "node:test";
import { type Theme, UNTOLD, cssVars, monacoRules, monacoTokens, terminalColors } from "./themes.ts";

test("the two themes in the page give every colour it uses", () => {
  for (const th of Object.values(UNTOLD)) {
    for (const [n, v] of Object.entries(cssVars(th))) assert.match(v, /^#[0-9a-f]{8}$/, `${th.name} ${n}`);
    assert.ok(monacoRules(th).length > 5);
  }
  assert.deepEqual([UNTOLD.dark.name, UNTOLD.dark.type, UNTOLD.light.name, UNTOLD.light.type], ["Code Arena Dark", "dark", "Code Arena Light", "light"]);
  assert.equal(cssVars(UNTOLD.dark)["--c-side-bg"], "#12151bff");
  assert.equal(terminalColors(UNTOLD.dark).brightGreen, "#23D18B");
  assert.equal(terminalColors(UNTOLD.dark).background, "#12151bff");
});

test("a theme of one's own with few colours takes the rest from its type", () => {
  const mine: Theme = { id: "mine", name: "Mine", type: "light", colors: { "editor.background": "#fafafa", bogus: "red" }, tokenColors: [] };
  const v = cssVars(mine);
  assert.equal(v["--bg"], "#fafafaff");
  assert.equal(v["--panel"], "#f3f3f3ff", "the window's own default for a light theme");
});

test("a high contrast theme's pane tabs are in its text colour, the shown one lined in its border", () => {
  const hc: Theme = { id: "hc", name: "HC", type: "hcLight", colors: { foreground: "#292929", contrastBorder: "#0F4A85" }, tokenColors: [] };
  const v = cssVars(hc);
  assert.deepEqual([v["--pane-tab"], v["--pane-tab-muted"], v["--pane-tab-line"]], ["#292929ff", "#292929ff", "#0f4a85ff"]);
  const dark: Theme = { id: "d", name: "D", type: "dark", colors: {}, tokenColors: [] };
  assert.equal(cssVars(dark)["--pane-tab-muted"], "#e7e7e799");
});

test("TextMate scopes become Monaco's tokens", () => {
  assert.deepEqual(monacoTokens("comment.line.double-slash"), ["comment"]);
  assert.deepEqual(monacoTokens("keyword.control.flow"), ["keyword.flow", "keyword.control"]);
  assert.deepEqual(monacoTokens("entity.name.type.class"), ["type", "type.identifier"]);
  assert.deepEqual(monacoTokens("meta.something.else"), []);
  const rules = monacoRules({
    id: "x",
    name: "X",
    type: "dark",
    colors: {},
    tokenColors: [{ scope: ["string", "constant.numeric"], settings: { foreground: "#ff0000", fontStyle: "italic" } }, { scope: "comment", settings: { foreground: "not a colour" } }],
  });
  assert.deepEqual(rules, [
    { token: "string", foreground: "ff0000", fontStyle: "italic" },
    { token: "number", foreground: "ff0000", fontStyle: "italic" },
  ]);
});
