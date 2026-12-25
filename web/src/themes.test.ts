import assert from "node:assert/strict";
import { test } from "node:test";
import { type Theme, UNTOLD, cssVars, monacoColors, monacoRules, monacoTokens, terminalColors, themeOf } from "./themes.ts";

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

test("a theme that says anything at all is read as far as it is a theme, and the page draws it", () => {
  // As the driver says one (`look`), from a file that may be anybody's.
  const said = {
    type: "look",
    id: 7,
    theme: "Odd",
    kind: "dark",
    colors: { "editor.background": "#101010", "sideBar.background": { red: 1 }, "terminal.ansiRed": ["#f00"], "focusBorder": null, "editor.foreground": 12 },
    tokenColors: [null, 3, "comment", [], { scope: "comment" }, { scope: 5, settings: { foreground: "#aaaaaa" } }, { scope: ["string", null, { a: 1 }], settings: { foreground: "#00ff00", fontStyle: 4, background: {} } }, { scope: "keyword", settings: "bold" }],
  };
  const th = themeOf(said)!;
  assert.deepEqual([th.id, th.name, th.type], ["Odd", "Odd", "dark"]);
  assert.deepEqual(th.colors, { "editor.background": "#101010" });
  assert.deepEqual(th.tokenColors, [{ settings: { foreground: "#aaaaaa" } }, { scope: ["string"], settings: { foreground: "#00ff00" } }]);
  for (const [n, v] of Object.entries(cssVars(th))) assert.match(v, /^#[0-9a-f]{8}$/, n);
  assert.deepEqual(monacoRules(th), [{ token: "string", foreground: "00ff00" }]);
  assert.deepEqual(monacoColors(th), { "editor.background": "#101010" });
  for (const v of Object.values(terminalColors(th))) assert.equal(typeof v, "string");
  // What this browser kept of the last one is read the same way; what is no theme is none.
  const kept = themeOf(JSON.parse(JSON.stringify(UNTOLD.dark)))!;
  assert.deepEqual([kept.id, kept.name, kept.type, kept.colors], [UNTOLD.dark.id, UNTOLD.dark.name, UNTOLD.dark.type, UNTOLD.dark.colors]);
  assert.deepEqual([cssVars(kept), monacoRules(kept)], [cssVars(UNTOLD.dark), monacoRules(UNTOLD.dark)]);
  for (const none of [null, 4, "dark", [], {}, { theme: "A" }, { theme: "A", kind: "pink" }, { name: {}, type: "dark" }]) assert.equal(themeOf(none), undefined);
  assert.deepEqual(themeOf({ name: "A", type: "hcLight", colors: [1], tokenColors: {} }), { id: "A", name: "A", type: "hcLight", colors: {}, tokenColors: [] });
});
