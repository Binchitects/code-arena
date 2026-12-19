import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { ICONS } from "../glyphs.ts";
import { SECTIONS } from "./model.ts";

const read = (f: string) => readFileSync(new URL(`./${f}`, import.meta.url), "utf8");
const css = read("panels.css").replace(/\/\*[\s\S]*?\*\//g, "");
const sources = ["view.tsx", "settings-view.tsx", "sections.tsx", "editor.tsx", "parts.tsx"].map((f) => [f, read(f)] as const);

test("the panels' styles hold no colour of their own: every one comes from the page's variables", () => {
  assert.deepEqual(css.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [], [], "hex colours");
  assert.deepEqual(css.match(/\b(?:rgba?|hsla?)\(/g) ?? [], [], "colour functions");
  assert.deepEqual(css.match(/:\s*(?:white|black|red|green|blue|gray|grey|yellow|orange|purple)\b/gi) ?? [], [], "named colours");
});

test("corners are 2 to 4px as VS Code's, a badge's pill and the dots' circles apart", () => {
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (/\.pn-badge|\.pn-dot|\.pn-state/.test(m[1]!)) continue;
    for (const r of m[2]!.matchAll(/border-radius:\s*([^;]+);/g)) for (const px of r[1]!.matchAll(/(\d+)px/g)) assert.ok(Number(px[1]) <= 4 || /var\(/.test(r[1]!), `${m[1]!.trim()}: ${r[0]}`);
  }
});

test("the panels' pages use no inline style (the webview allows it, but the look comes from the classes) and no window.confirm", () => {
  for (const [f, src] of sources) {
    assert.doesNotMatch(src, /\sstyle=/, f);
    assert.doesNotMatch(src, /window\.confirm|\bconfirm\(|\balert\(|\bprompt\(/, f);
  }
});

test("every icon a page names is drawn, and an icon-only button is named for a screen reader", () => {
  for (const [f, src] of sources) {
    for (const m of src.matchAll(/<Icon name="([a-z]+)"/g)) assert.ok(ICONS[m[1]!], `${f}: ${m[1]}`);
    for (const m of src.matchAll(/<button([^>]*)>\s*<Icon[^>]*\/>\s*<\/button>/g)) assert.match(m[1]!, /aria-label=/, f);
  }
  for (const s of SECTIONS) assert.ok(ICONS[s.icon], s.id);
});

test("a provider's key is a password field, is never put in a store or a log, and is emptied once sent", () => {
  const src = read("sections.tsx");
  assert.match(src, /type="password"[^>]*autocomplete="off"|autocomplete="off"[^>]*type="password"/);
  assert.match(src, /setKey\(""\)/);
  assert.doesNotMatch(read("store.ts"), /api_key|console\./);
  assert.doesNotMatch(read("model.ts"), /console\./);
});

test("the More menu is fixed inside the pane whatever its width, and the panels' controls have a look in the browser too", () => {
  const menu = css.match(/\.pn-menu \{[^}]*\}/)?.[0] ?? "";
  assert.match(menu, /position: fixed/);
  assert.match(menu, /max-width: calc\(100vw - 16px\)/);
  assert.match(css, /\.pn-view \.vs-button \{/);
  assert.match(css, /\.pn-view :is\(input\[type="text"\]/);
});

test("a field is sent from its change event only (a blur as well would send it twice), and a refused control goes back", () => {
  const src = read("settings-view.tsx");
  assert.doesNotMatch(src, /onBlur/);
  assert.match(src, /decide\(/);
  assert.match(src, /back\(/);
  assert.match(read("sections.tsx"), /e\.currentTarget\.checked = p\.on/);
});

test("the footer's More menu is a menu button of the page, named, and the host's panel commands are wired from the page", () => {
  const view = read("view.tsx");
  assert.match(view, /aria-haspopup="menu"/);
  assert.match(view, /aria-label="More"/);
  assert.match(view, /aria-modal="true"/);
  const app = readFileSync(new URL("../app.tsx", import.meta.url), "utf8");
  assert.match(app, /wirePanelCommands\(\)/);
  assert.match(app, /<MoreButton \/>/);
  assert.match(app, /<PanelsHost \/>/);
});
