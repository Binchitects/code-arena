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

/** The rules of the sheet as [selector, body] pairs (at-rules flattened: their inner rules are read as rules). */
function rules(): [string, string][] {
  return [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => [m[1]!.trim(), m[2]!]);
}

test("sizes are the editor's theme tokens, each with the 1.151 value as its fallback (a webview is not promised them)", () => {
  const root = css.match(/:root\[data-host="vscode"\]\s*\{[^}]*--vs-xs[^}]*\}/)?.[0] ?? "";
  const pinned: Record<string, string> = {
    "--vs-xs": "var(--vscode-cornerRadius-xSmall, 2px)",
    "--vs-sm": "var(--vscode-cornerRadius-small, 4px)",
    "--vs-md": "var(--vscode-cornerRadius-medium, 6px)",
    "--vs-lg": "var(--vscode-cornerRadius-large, 8px)",
    "--vs-xl": "var(--vscode-cornerRadius-xLarge, 12px)",
    "--vs-circle": "var(--vscode-cornerRadius-circle, 9999px)",
    "--vs-stroke": "var(--vscode-strokeThickness, 1px)",
    "--vs-icon": "var(--vscode-codiconFontSize, 16px)",
  };
  for (const [name, value] of Object.entries(pinned)) assert.ok(root.includes(`${name}: ${value};`), `${name}: ${value}`);
  assert.match(root, /--shadow-pop:\s*var\(--vscode-shadow-lg, 0 0 12px/);
  // The page's own radii follow the editor's: controls small, surfaces large.
  assert.match(root, /--r-sm:\s*var\(--vs-sm\)/);
  assert.match(root, /--r-lg:\s*var\(--vs-lg\)/);
});

test("every corner is a size token (or the badge's pill, or nothing): no literal radius of the old flat layer", () => {
  for (const [sel, body] of rules()) {
    for (const r of body.matchAll(/(?:border-radius|--r-[a-z]+):\s*([^;]+);/g)) {
      if (/\.badge\b/.test(sel)) continue;
      const value = r[1]!.trim();
      // Allowed: var(--vs-*), a 3px checkbox corner of the editor's own, 0.
      const ok = /^(?:var\(--vs-(?:xs|sm|md|lg|xl|circle)\)\s*)+$/.test(value) || value === "0" || value === "3px" || /^var\(--vs-[a-z]+\) var\(--vs-[a-z]+\) 0 0$/.test(value);
      assert.ok(ok, `${sel}: ${r[0]}`);
    }
  }
});

test("a secondary button's edge is the theme's secondary border, not the primary's; the primary keeps its own", () => {
  const base = css.match(/:where\(:root\[data-host="vscode"\]\) button \{[^}]*\}/)?.[0] ?? "";
  assert.match(base, /border: var\(--vs-stroke\) solid var\(--vscode-button-secondaryBorder, var\(--vscode-button-border/);
  assert.match(base, /padding: 4px 8px/);
  assert.match(base, /font-size: 12px/);
  assert.match(base, /border-radius: var\(--vs-sm\)/);
  assert.match(css, /button\.primary,[^{]*\{[^}]*border-color: var\(--vscode-button-border/);
  assert.match(css, /\.vs-button\.secondary \{[^}]*border-color: var\(--vscode-button-secondaryBorder/);
});

test("the chat input is one rounded container with a round Send, and its focus is the container's border alone", () => {
  const box = css.match(/:root\[data-host="vscode"\] \.box \{[^}]*\}/)?.[0] ?? "";
  assert.match(box, /border: var\(--vs-stroke\) solid var\(--vs-input-edge\)/);
  assert.match(box, /border-radius: var\(--vs-lg\)/);
  const focus = css.match(/\.box:focus-within \{[^}]*\}/)?.[0] ?? "";
  assert.match(focus, /border-color: var\(--vscode-focusBorder\)/);
  assert.doesNotMatch(focus, /outline/);
  const send = css.match(/\.box > button \{[^}]*\}/)?.[0] ?? "";
  assert.match(send, /width: var\(--vs-control\)/);
  assert.match(send, /border-radius: var\(--vs-circle\)/);
  assert.match(css, /--vs-control: 22px/);
  assert.match(css, /:not\(\.box textarea\):focus-visible/, "the textarea of the box draws no ring of its own");
});

test("a container the page focuses only to move the keyboard into it draws no ring", () => {
  assert.match(css, /\[tabindex\]:not\(\[tabindex="-1"\]\)/);
  assert.match(css, /\[tabindex="-1"\]:focus-visible \{\s*outline-style: none;/);
});

test("menus are the editor's widgets: the large radius, a 1px edge, the soft shadow token, rows of the medium radius", () => {
  const menu = css.match(/\.menu,\s*:root\[data-host="vscode"\] \.mm-menu,[^{]*\{[^}]*\}/)?.[0] ?? "";
  assert.match(menu, /border-radius: var\(--vs-lg\)/);
  assert.match(menu, /box-shadow: var\(--shadow-pop\)/);
  assert.match(menu, /padding: 4px/);
  assert.match(css, /\.mm-row \{[^}]*border-radius: var\(--vs-md\)/);
  assert.match(css, /--vs-popup-edge:\s*var\(--vscode-editorHoverWidget-border/);
});

test("the dropdown and the checkbox are drawn, in the editor's colours, whatever the platform", () => {
  const select = [...css.matchAll(/:root\[data-host="vscode"\] select \{[^}]*\}/g)].map((m) => m[0]).find((r) => /appearance/.test(r)) ?? "";
  assert.match(select, /appearance: none/);
  assert.match(select, /--vscode-dropdown-background/);
  assert.match(select, /padding: 3px 23px 3px 8px/);
  const box = css.match(/input\[type="checkbox"\] \{[^}]*\}/)?.[0] ?? "";
  assert.match(box, /appearance: none/);
  assert.match(box, /width: 18px/);
  assert.match(box, /--vscode-checkbox-border/);
  assert.match(css, /color-scheme: light/);
});

test("the feature panels are the editor's views: section tabs wrap with an underline, rows have the small radius, the footer menu is above a wrapped footer", () => {
  const nav = css.match(/\.pn-nav \{[^}]*\}/)?.[0] ?? "";
  assert.match(nav, /flex-wrap: wrap/);
  assert.match(css, /\.pn-nav button\.on,[^{]*\{[^}]*border-bottom: 2px solid var\(--vscode-panelTitle-activeBorder/);
  assert.match(css, /\.pn-item,\s*:root\[data-host="vscode"\] \.pn-setting \{[^}]*border-radius: var\(--vs-sm\)/);
  assert.match(css, /@media \(max-width: 560px\)[^{]*\{\s*:root\[data-host="vscode"\] \.pn-menu \{\s*bottom: 68px/);
  // The high-contrast box round every button leaves the section tabs and group headers to their underline.
  assert.match(css, /hc"\] :is\(button:not\([^)]*\.pn-nav button/);
});

test("the bars stack on the chat input only when there are bars and the input follows; the footer dropdown keeps its chevron", () => {
  assert.match(css, /\.bars:not\(:empty\) \+ \.box \{\s*border-top-left-radius: 0/);
  assert.match(css, /\.bars:not\(:has\(\+ \.box\)\) > \.bar:last-child \{\s*border-bottom-left-radius: var\(--vs-lg\)/);
  assert.doesNotMatch(css, /\n\.bars \+ \.box|\) \.bars \+ \.box/);
  assert.match(css, /\.status \.pick select:not\([^{]*\{\s*padding-right: 22px;\s*background-image: var\(--vs-chevron\)/);
});

test("what the browser face shares with the editor's (the state pages' buttons) is only changed under the host's selector", () => {
  assert.match(css, /\n\.vs-button \{\s*width: 100%;\s*text-align: center;\s*line-height: 18px;/);
  assert.match(css, /\n\.state-actions \{[^}]*gap: 6px/);
  assert.match(css, /:root\[data-host="vscode"\] \.vs-button \{\s*line-height: 16px/);
});

test("no control loses its focus ring, and the scrollbar is the webkit one the host styles", () => {
  assert.doesNotMatch(css, /outline:\s*(?:none|0)\b/);
  assert.match(css, /:focus-visible/);
  assert.match(css, /var\(--vscode-focusBorder/);
  // style.css sets thin scrollbars for the browser face, which switches the webkit parts off: here they are auto again.
  for (const m of css.matchAll(/scrollbar-(?:color|width):\s*([^;]+);/g)) assert.equal(m[1], "auto");
  assert.match(css, /::-webkit-scrollbar-thumb:hover/);
  assert.match(css, /::-webkit-scrollbar-button \{\s*display: none/);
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

test("a notice of more than one line keeps its lines", () => {
  assert.match(read("style.css").match(/^\.notice \{[^}]*\}/m)?.[0] ?? "", /white-space:\s*pre-wrap/);
});
