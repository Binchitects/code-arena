import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { actionOf } from "./panels.ts";

const root = new URL("../../", import.meta.url);
const driver = (f: string) => (existsSync(new URL(f, root)) ? readFileSync(new URL(f, root), "utf8") : null);

test("every view the driver can open with ui_action has a place in the page", () => {
  const src = driver("crates/ca-cli/src/ide_chat/builtins.rs");
  if (src === null) return; // the page built apart from the program's sources
  const names = new Set([...src.matchAll(/Route::Open\("([a-z_]+)"/g)].map((m) => m[1]));
  assert.ok(names.size >= 6, `found ${[...names]}`);
  for (const n of names) {
    for (const editor of [false, true]) {
      const a = actionOf({ type: "ui_action", open: n }, "k", editor);
      assert.notEqual(a.go, "notice", `${n} (editor: ${editor}) has no view`);
    }
  }
});

test("the page's panels stay in the editor's look: small corners, a focus ring, no colour of their own", () => {
  const css = readFileSync(new URL("./panels.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const editor = css.slice(css.indexOf(':root[data-host="vscode"]'));
  // The editor's corners are its size tokens (vscode.css), a literal one only the old 2 to 4px.
  for (const m of editor.matchAll(/border-radius:\s*([^;]+);/g)) {
    if (/^var\(--vs-(?:xs|sm|md|lg|xl)/.test(m[1]!.trim())) continue;
    for (const px of m[1]!.matchAll(/(\d+)px/g)) assert.ok(Number(px[1]) <= 4, m[0]);
  }
  assert.doesNotMatch(css, /outline:\s*(?:none|0)\b/);
  assert.match(css, /:focus-visible/);
  assert.deepEqual(editor.replace(/var\([^;]*\)/g, "").match(/#[0-9a-fA-F]{3,8}\b/g) ?? [], []);
});

test("a bar's answers stay in sight in a narrow column: its words are what gives way", () => {
  const css = readFileSync(new URL("./style.css", import.meta.url), "utf8");
  assert.match(css, /\.bar-line\.static > button \{\s*flex: none;/);
  assert.match(css, /\.bar-line\.static > \.muted \{\s*min-width: 0;\s*overflow: hidden;/);
});

test("the secrets the page sends are named as the driver names them", () => {
  const account = driver("crates/ca-cli/src/ide_account.rs");
  const providers = driver("crates/ca-cli/src/ide_account/providers.rs");
  if (account === null || providers === null) return;
  assert.match(account, /m\["password"\]/);
  assert.match(account, /m\["code"\]/);
  assert.match(providers, /api_key/);
});
