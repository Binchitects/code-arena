import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { ASKS, FIRST_MESSAGES, KEY_ROWS, welcomeLine } from "./empty-words.ts";
import icons from "./generated/icons.json" with { type: "json" };
import native from "./generated/native.json" with { type: "json" };
import { PANEL_ICONS, SIGNS } from "./icon-names.ts";
import { VIEWS } from "./layout.ts";
import { MESSAGES_NOT_YET, VIEWS_NOT_YET } from "./not-yet.ts";
import { actionOf } from "./panels.ts";
import { SECTIONS, sectionOf } from "./panels/model.ts";
import * as PHONE_SIGNS from "./phone/signs.ts";
import { OVER_THE_CHAT, PLACES } from "./places.ts";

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

/** The text of every source under a folder of the repository (their tests apart), or none when it is not there. */
function sources(dir: string, ends: string[]): string[] {
  const at = new URL(dir, root);
  if (!existsSync(at)) return [];
  return readdirSync(at, { recursive: true, encoding: "utf8" })
    .map((f) => f.replaceAll("\\", "/"))
    // The Android app's page speaks to its engine in words of its own: what it says is not said by this page.
    .filter((f) => ends.some((e) => f.endsWith(e)) && !f.includes(".test.") && !f.startsWith("phone/"))
    .map((f) => readFileSync(new URL(f, at), "utf8").replaceAll("\r", "").replace(/\n#\[cfg\(test\)\]\nmod tests[\s\S]*$/, ""));
}

const found = (texts: string[], what: RegExp) => new Set(texts.flatMap((t) => [...t.matchAll(what)].map((m) => m[1]!)));

test("each of the window's views has a place in the page, or a line saying why not and when", () => {
  assert.equal(native.views.length, 26);
  for (const v of native.views) {
    const [place, later] = [PLACES[v.id], VIEWS_NOT_YET[v.id]];
    assert.ok(!place !== !later, `${v.id}: a place in places.ts or a line in not-yet.ts, and not both`);
    if (later) assert.ok(later.why && later.release, v.id);
  }
  const ids = new Set(native.views.map((v) => v.id));
  for (const id of [...Object.keys(PLACES), ...Object.keys(VIEWS_NOT_YET)]) assert.ok(ids.has(id), `${id} is no view of the window's`);
});

test("a view of the page is called, drawn and opened by the keys as the window's, and its place is there", () => {
  for (const v of native.views) {
    const place = PLACES[v.id];
    if (!place) continue;
    if ("view" in place) {
      const here = VIEWS[place.view];
      assert.deepEqual({ title: here.title, icon: here.icon, keys: here.keys ?? "" }, { title: v.title, icon: v.icon, keys: v.keys });
    } else if ("panel" in place) assert.equal(actionOf({ open: place.panel }, "k", false).go, "panel", v.id);
    else if ("section" in place) assert.equal(sectionOf(place.section), place.section);
  }
  // Those the activity bar opens over the chat: the window's of the side bar, in its order.
  const side = native.views.filter((v) => v.home === "side" && PLACES[v.id] && !("view" in PLACES[v.id]!));
  assert.deepEqual(OVER_THE_CHAT, side.map((v) => ({ title: v.title, icon: v.icon, place: PLACES[v.id] })));
});

test("each message only the window sends is named in not-yet.ts, and no other", () => {
  const rust = sources("crates/ca-cli/src/", [".rs"]);
  if (!rust.length) return; // the page built apart from the program's sources
  const answered = new Set<string>();
  for (const text of rust)
    for (const table of text.matchAll(/const MESSAGES:[^=]*=\s*&?\[([\s\S]*?)\n?\s*\];/g))
      for (const m of table[1]!.matchAll(/\(\s*"([a-z_]+)",/g)) answered.add(m[1]!);
  const window = found(sources("crates/ca-native/src/", [".rs"]), /"type":\s*"([a-z_]+)"/g);
  const page = found(sources("web/src/", [".ts", ".tsx"]), /(?:\btype:\s*|\bk\()"([a-z_]+)"/g);
  assert.ok(answered.size > 250 && window.size > 200 && page.size > 80, "the tables are read");
  const only = [...answered].filter((m) => window.has(m) && !page.has(m)).sort();
  const said = MESSAGES_NOT_YET.flatMap((g) => g.names).sort();
  assert.deepEqual(said.filter((m) => !only.includes(m)), [], "the page sends these now, or the driver answers them no more: take them out");
  assert.deepEqual(only.filter((m) => !said.includes(m)), [], "the page lacks these: name each with why and when");
  assert.equal(new Set(said).size, said.length, "each once");
});

test("every icon the page draws is one it has the window's character for", () => {
  const has = (name: string, where: string) => assert.ok(name in icons, `${name} (${where}): add it to icons-used.json, then write the lists again (crates/ca-native/src/page_lists.rs)`);
  for (const name of [...Object.values(SIGNS), ...Object.values(PANEL_ICONS)]) has(name, "icon-names.ts");
  for (const v of Object.values(VIEWS)) has(v.icon, "layout.ts");
  for (const o of OVER_THE_CHAT) has(o.icon, "places.ts");
  for (const m of FIRST_MESSAGES) has(m.icon, "empty-words.ts");
  const named = new Set<string>();
  for (const text of sources("web/src/", [".tsx"])) {
    // By name, by one of two names, and the activity bar's own buttons.
    for (const m of text.matchAll(/<Codicon name="([^"]+)"/g)) named.add(m[1]!);
    for (const m of text.matchAll(/<Codicon name=\{[^}]*\}/g)) for (const n of m[0].matchAll(/"([a-z-]+)"/g)) named.add(n[1]!);
    for (const m of text.matchAll(/<Button icon="([^"]+)"/g)) named.add(m[1]!);
    // A panel's icon goes by the panels' own names.
    for (const m of text.matchAll(/<Icon name="([^"]+)"/g)) assert.ok(m[1]! in PANEL_ICONS, m[1]);
  }
  assert.ok(named.size >= 6, "the page's sources are read");
  for (const name of named) has(name, "a page's source");
  for (const s of SECTIONS) assert.ok(s.icon in PANEL_ICONS, s.icon);
  // The Android app's page: its own signs, and those its views name.
  const phone = Object.values(PHONE_SIGNS).flatMap((of) => Object.values(of));
  const views = readdirSync(new URL("./phone", import.meta.url), { recursive: true, encoding: "utf8" }).filter((f) => f.endsWith(".tsx"));
  for (const text of views.map((f) => readFileSync(new URL(`./phone/${f.replaceAll("\\", "/")}`, import.meta.url), "utf8")))
    for (const m of text.matchAll(/<(?:Codicon name|Fact icon|LinkRow icon|IconButton icon|Round [^>]*icon)=(?:"([^"]+)"|\{[^}]*\})/g)) phone.push(...(m[1] ? [m[1]] : [...m[0].matchAll(/"([a-z-]+)"/g)].map((q) => q[1]!)));
  for (const name of phone) has(name, "the app's page");
  // No more than it draws: a name with no use is taken out of icons-used.json.
  const used = new Set([...Object.values(SIGNS), ...Object.values(PANEL_ICONS), ...Object.values(VIEWS).map((v) => v.icon), ...OVER_THE_CHAT.map((o) => o.icon), ...FIRST_MESSAGES.map((m) => m.icon), ...named, ...phone]);
  assert.deepEqual(Object.keys(icons).filter((n) => !used.has(n)), []);
});

test("the empty pages say what the window's say", () => {
  const composer = driver("crates/ca-native/src/agent/composer.rs");
  const watermark = driver("crates/ca-native/src/editor/watermark.rs");
  if (composer === null || watermark === null) return;
  assert.ok(composer.includes(`"${ASKS}"`));
  for (const m of FIRST_MESSAGES) assert.ok(composer.includes(`"${m.icon}", "${m.text}"`), m.text);
  for (const mode of ["ask", "auto-edit", "plan", "yolo"]) {
    const lets = welcomeLine("/a/work", mode).split(` Mode ${mode[0]!.toUpperCase()}${mode.slice(1)}: `)[1]!.replace(/\.$/, "");
    assert.ok(composer.includes(`"${lets}"`), lets);
  }
  assert.match(welcomeLine("C:\\src\\work\\", "ask"), /the code in work, and runs commands\. Mode Ask: edits/);
  assert.match(welcomeLine("", "none"), /the code in this folder, and runs commands\.$/);
  for (const r of KEY_ROWS) assert.ok(watermark.includes(`"${r.what}"`), r.what);
});

test("what only the page in a browser wears stands under its own root, and holds no colour of its own", () => {
  for (const f of ["./browser.css", "./generated/look.css"]) {
    const css = readFileSync(new URL(f, import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\/|@import [^;]*;/g, "");
    for (const m of css.replace(/@font-face\s*\{[^}]*\}/g, "").matchAll(/([^{}]+)\{/g)) {
      const head = m[1]!.trim();
      if (/^(?:@media|@supports|@keyframes|from$|to$|\d+%)/.test(head)) continue;
      for (const one of head.split(/,(?![^(]*\))/)) assert.ok(one.trim().startsWith(':root[data-host="browser"]'), one.trim());
    }
    assert.deepEqual(css.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [], []);
    assert.doesNotMatch(css, /outline:\s*(?:none|0)\b/);
    assert.doesNotMatch(css, /blur\([^)0]/);
  }
});
