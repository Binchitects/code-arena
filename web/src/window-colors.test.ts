import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import native from "./generated/native.json" with { type: "json" };
import { NOTHING_ASKED, accessible, hex, windowColors } from "./window-colors.ts";

const themes = new URL("../../crates/ca-themes/themes/", import.meta.url);
const read = (id: string) => JSON.parse(readFileSync(new URL(`${id}.json`, themes), "utf8"));

test("every built-in theme has the window's own colours in the page", () => {
  if (!existsSync(themes)) return; // the page built apart from the program's sources
  assert.equal(Object.keys(native.themes).length, 34);
  for (const [id, sum] of Object.entries(native.themes)) {
    // The sum the window's side writes (FNV-1a, 32 bits, `page_lists.rs`).
    let h = 0x811c9dc5;
    for (const [name, c] of Object.entries(windowColors(read(id))))
      for (const byte of new TextEncoder().encode(`${name}=${c};`)) h = Math.imul(h ^ byte, 0x01000193) >>> 0;
    assert.equal(h, sum, id);
  }
});

test("a colour as VS Code writes them, whole", () => {
  assert.equal(hex("#fff"), "#ffffffff");
  assert.equal(hex("#FFF8"), "#ffffff88");
  assert.equal(hex("#0078D4"), "#0078d4ff");
  assert.equal(hex("#FFFFFF12"), "#ffffff12");
  for (const no of ["red", "#12345", "", null, 7]) assert.equal(hex(no), undefined);
});

test("more contrast, a strong ring and colours for every eye are laid over the theme's", () => {
  const th = { type: "dark", colors: { foreground: "#ffffff", descriptionForeground: "#999999", "editor.background": "#000000" } };
  const c = windowColors(th);
  assert.deepEqual(accessible(c, NOTHING_ASKED, true), c);
  const more = accessible(c, { ...NOTHING_ASKED, contrast: true }, true);
  assert.deepEqual([more.desc, more.focus, more.widget_border], ["#ffffffff", "#ffffffff", "#8c8c8cff"]);
  const ring = accessible(c, { ...NOTHING_ASKED, focus: true }, true);
  assert.deepEqual([ring.focus, ring.desc], ["#ffffffff", "#999999ff"]);
  const safe = accessible(c, { ...NOTHING_ASKED, colors: true }, true);
  assert.notEqual(safe.ok, c.ok);
  assert.notEqual(safe.ok, safe.removed_fg);
});
