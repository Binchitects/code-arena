import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { GLYPHS, ICONS, glyphOf } from "./glyphs.ts";

const css = readFileSync(new URL("./vscode.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const read = (f: string) => readFileSync(new URL(`./${f}`, import.meta.url), "utf8");

/** The text with every `var(...)` (fallback included) cut out: what remains must hold no colour of its own. */
function withoutVars(text: string): string {
  let out = "";
  for (let i = 0; i < text.length; ) {
    if (text.startsWith("var(", i)) {
      let depth = 0;
      let j = i + 3;
      for (; j < text.length; j++) {
        if (text[j] === "(") depth++;
        else if (text[j] === ")" && --depth === 0) break;
      }
      i = j + 1;
    } else out += text[i++];
  }
  return out;
}

test("vscode.css holds no colour of its own: they come from --vscode-* variables, a literal only as a fallback", () => {
  const rest = withoutVars(css);
  assert.deepEqual(rest.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [], [], "hex colours");
  assert.deepEqual(rest.match(/\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(/g) ?? [], [], "colour functions");
  assert.deepEqual(rest.match(/:\s*(?:white|black|red|green|blue|gray|grey|yellow|orange|purple)\b/gi) ?? [], [], "named colours");
});

test("the fallbacks are only fallbacks: every colour variable the page reads is a --vscode-* one", () => {
  const roots = css.match(/:root\[data-host="vscode"\]\s*\{[^}]*\}/g) ?? [];
  const first = roots[0] ?? "";
  for (const m of first.matchAll(/--(?:bg|panel|text|muted|line|accent|button|user|selection|code|input|danger|ok|warning):\s*([^;]+);/g)) {
    assert.match(m[1]!, /^var\(--vscode-/, m[0]);
  }
});

test("corners are VS Code's 2 to 4px (the badge's pill and the status dot's circle apart)", () => {
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    for (const r of m[2]!.matchAll(/(?:border-radius|--r-[a-z]+):\s*([^;]+);/g)) {
      if (/\.badge\b/.test(m[1]!)) continue;
      for (const px of r[1]!.matchAll(/(\d+(?:\.\d+)?)px/g)) assert.ok(Number(px[1]) <= 4, `${m[1]!.trim()}: ${r[0]}`);
    }
  }
});

test("no control loses its focus ring, and the scrollbar is the webkit one the host styles", () => {
  assert.doesNotMatch(css, /outline:\s*(?:none|0)\b/);
  assert.match(css, /:focus-visible/);
  assert.match(css, /var\(--vscode-focusBorder/);
  assert.doesNotMatch(css, /scrollbar-color|scrollbar-width/, "either switches the webkit scrollbar parts off");
  assert.match(css, /::-webkit-scrollbar-thumb:hover/);
});

test("reduced motion, high contrast and the editor's font are honoured", () => {
  assert.match(css, /@media \(prefers-reduced-motion: reduce\)[\s\S]*animation: none !important/);
  assert.match(css, /data-theme-kind="hc"/);
  assert.match(css, /data-theme-kind="hcLight"/);
  assert.match(css, /--vscode-contrastBorder/);
  assert.match(css, /font:[^;]*var\(--vscode-font-size[^;]*var\(--vscode-font-family/);
});

test("the rows of the page keep their own look: the base button rule has no weight against a class", () => {
  assert.match(css, /:where\(:root\[data-host="vscode"\]\) button \{/);
  assert.match(css, /:where\(:root\[data-host="vscode"\]\) button:hover/);
});

test("narrow panes: the model menu stays inside the pane, the touch heights are dropped, the page wraps", () => {
  const menu = css.match(/:root\[data-host="vscode"\] \.mm-menu \{[^}]*\}/)?.[0] ?? "";
  assert.match(menu, /width: min\(300px, calc\(100% - 16px\)\)/);
  assert.match(menu, /max-width: none/);
  assert.match(css, /@media \(pointer: coarse\)[\s\S]*min-height: 0/);
  assert.match(css, /@media \(max-width: 365px\)/);
  assert.match(css, /\.status \{\s*flex-wrap: wrap/);
  assert.match(css, /\.app\.waiting \.status-row/);
});

test("every text sign the chat writes has an icon, drawn in the 16px box", () => {
  for (const c of ["▸", "▾", "✓", "✗", "✕", "⊘", "ℹ", "◐", "○", "●", "⎇", "›", "?"]) assert.ok(glyphOf(c), c);
  for (const [c, shapes] of Object.entries(GLYPHS)) {
    assert.ok(shapes.length > 0, c);
    for (const s of shapes) assert.match(s.d, /^[MmLlHhVvCcSsQqTtAaZz0-9 .,-]+$/, `${c}: ${s.d}`);
  }
  assert.equal(glyphOf("a"), undefined);
});

test("the signs written as text in the chat's files are all drawn", () => {
  for (const f of ["app.tsx", "metrics-view.tsx", "model-menu-view.tsx"]) {
    const src = read(f);
    for (const m of src.matchAll(/<Glyph c=(?:"([^"]*)"|\{([^}]*)\})/g)) assert.ok(m[1] || m[2], f);
    for (const m of src.matchAll(/<Glyph c="([^"]+)"/g)) assert.ok(glyphOf(m[1]!), `${f}: ${m[1]}`);
  }
  for (const sign of ["▸", "▾", "✕", "⊘", "ℹ"]) assert.doesNotMatch(read("app.tsx").replace(/<Glyph[^>]*>/g, "").replace(/const (?:STEP_MARK|mark)[^\n]*|\(\)\s*=>\s*\(\{[^\n]*\}\)\[[^\n]*|\{ check:[^\n]*/g, ""), new RegExp(`>\\s*${sign}\\s*<`), sign);
});

test("an icon-only button, and the connection dot, are named for a screen reader", () => {
  for (const f of ["app.tsx", "metrics-view.tsx"]) {
    const src = read(f);
    for (const m of src.matchAll(/<button([^>]*)>\s*<Glyph[^>]*\/>\s*<\/button>/g)) assert.match(m[1]!, /aria-label=/, f);
  }
  assert.match(read("app.tsx"), /class="dot"[^>]*role="img"[^>]*aria-label=/);
  assert.match(read("app.tsx"), /<footer class="status">/);
  assert.match(read("model-menu-view.tsx"), /role="menu" aria-label="Models"/);
  assert.match(read("model-menu-view.tsx"), /aria-haspopup="menu"\s+aria-expanded=/);
});

test("the feature panels' icons are drawn in the 16px box with plain path commands", () => {
  for (const name of ["gear", "sparkle", "book", "plug", "extensions", "account", "server", "shield", "more", "back", "search", "trash", "edit", "add", "refresh", "warning", "check", "close"]) {
    const shapes = ICONS[name];
    assert.ok(shapes && shapes.length > 0, name);
    for (const s of shapes) assert.match(s.d, /^[MmLlHhVvCcSsQqTtAaZz0-9 .,-]+$/, `${name}: ${s.d}`);
  }
});
