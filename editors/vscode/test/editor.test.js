"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { Tracker } = require("../out/editor.js");
const { EditorActions } = require("../out/editor-actions.js");
const { createExtension: realCreate } = require("../out/controller.js");
// Whatever a test leaves running (a failed assertion skips its own stop) is ended after it, so a failure cannot hang the file.
const live = [];
const createExtension = (...a) => { const e = realCreate(...a); live.push(e); return e; };
test.afterEach(async () => { await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined))); });

const { nodeSpawn } = require("../out/node-host.js");
const P = require("../out/protocol.js");
const { fakeVscode, Position, Range } = require("./fake-vscode.js");

const FAKE = path.join(__dirname, "fake-driver.js");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 5000) => {
  const t = Date.now();
  while (!f()) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(10); }
};

function fakeClock() {
  let now = 0, id = 0;
  const timers = new Map();
  return {
    now: () => now,
    setTimeout: (fn, ms) => { const h = ++id; timers.set(h, { at: now + ms, fn }); return h; },
    clearTimeout: (h) => timers.delete(h),
    tick(ms) {
      const end = now + ms;
      for (;;) {
        const due = [...timers.entries()].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
        if (!due) break;
        timers.delete(due[0]); now = due[1].at; due[1].fn();
      }
      now = end;
    },
    pending: () => timers.size,
  };
}

const sel = (l1, c1, l2, c2) => new Range(new Position(l1, c1), new Position(l2, c2));
const tab = (fsPath) => ({ input: { uri: { scheme: "file", fsPath } } });

function tracker(opts = {}) {
  const f = fakeVscode(opts);
  const clock = fakeClock();
  const sent = [];
  const t = new Tracker(f.vs, (o) => sent.push(o), clock);
  t.start();
  t.setReady(true);
  return { f, clock, sent, t };
}

test("protocol helpers: relPath, safeRel, pagePath, capUtf8", () => {
  assert.equal(P.relPath("/w/p", "/w/p/src/a.ts"), "src/a.ts");
  assert.equal(P.relPath("/w/p/", "/w/p/a.ts"), "a.ts");
  assert.equal(P.relPath("/w/p", "/w/other/a.ts"), null);
  assert.equal(P.relPath("/w/p", "/w/pp/a.ts"), null, "a sibling that shares a prefix is outside");
  assert.equal(P.relPath("/w/p", "/w/p"), null);
  assert.equal(P.relPath("C:\\work\\proj", "c:\\work\\proj\\src\\a.ts"), "src/a.ts");
  assert.equal(P.relPath("C:\\work\\proj", "D:\\work\\proj\\a.ts"), null);
  assert.equal(P.safeRel("a/b.ts"), "a/b.ts");
  assert.equal(P.safeRel("a\\b.ts"), "a/b.ts");
  for (const bad of ["../a", "a/../b", "/etc/passwd", "C:\\x", "", "a//b", "./a", "a\0b", 5, null]) assert.equal(P.safeRel(bad), null, String(bad));
  assert.equal(P.pagePath("/w/p", "/w/p/a/b.ts"), "a/b.ts");
  assert.equal(P.pagePath("/w/p", "/etc/passwd"), null);
  assert.equal(P.pagePath("/w/p", "..\\x"), null);
  const c = P.capUtf8("é".repeat(10), 5);
  assert.deepEqual(c, { text: "éé", truncated: true });
  assert.deepEqual(P.capUtf8("abc", 5), { text: "abc", truncated: false });
  assert.equal(P.capUtf8("a😀b", 4).text, "a", "a 4-byte character is not split");
  assert.ok(P.isDiffContentLine('{"to_face":1,"type":"diff_content","call":"x"}'));
  assert.ok(!P.isDiffContentLine('{"to_face":1,"type":"echo","line":"{\\"type\\":\\"diff_content\\"}"}'));
});

test("state is debounced 150 ms, diagnostics 300 ms", () => {
  const { f, clock, sent } = tracker();
  const d = f.doc(path.join(f.root, "a.ts"), "hello world\nline two");
  f.st.activeTextEditor = { document: d, selection: sel(0, 0, 0, 5) };
  f.ev.selection.fire({});
  clock.tick(100);
  f.ev.selection.fire({});
  clock.tick(100);
  assert.equal(sent.length, 0, "the second event restarted the wait");
  clock.tick(60);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].type, "editor_state");
  assert.equal(sent[0].file, "a.ts");
  assert.equal(sent[0].language, "typescript");
  assert.equal(sent[0].text, "hello");
  assert.deepEqual(sent[0].selection, { start: { line: 1, col: 1 }, end: { line: 1, col: 6 } });
  f.st.diagnostics.set(d.uri.fsPath, [{ range: sel(1, 2, 1, 3), message: "bad", severity: 0, source: "ts" }]);
  f.ev.diagnostics.fire({ uris: [d.uri] });
  clock.tick(299);
  assert.equal(sent.length, 1);
  clock.tick(1);
  assert.deepEqual(sent[1], { type: "editor_diagnostics", file: "a.ts", items: [{ line: 2, col: 3, severity: "error", message: "bad", source: "ts" }] });
  f.ev.diagnostics.fire({ uris: [f.vs.Uri.file("/other/x.ts")] });
  assert.equal(clock.pending(), 0, "another file's diagnostics change schedules nothing");
});

test("an unchanged state is not sent twice; resend sends both again; nothing is sent when not ready", () => {
  const { f, clock, sent, t } = tracker();
  f.st.activeTextEditor = { document: f.doc(path.join(f.root, "a.ts"), "x"), selection: sel(0, 0, 0, 0) };
  f.ev.selection.fire({}); clock.tick(150);
  f.ev.selection.fire({}); clock.tick(150);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].text, null, "an empty selection has no text");
  t.resend();
  assert.deepEqual(sent.map((m) => m.type), ["editor_state", "editor_state", "editor_diagnostics"]);
  t.setReady(false);
  f.ev.selection.fire({});
  assert.equal(clock.pending(), 0);
  t.resend();
  clock.tick(1000);
  assert.equal(sent.length, 3);
});

test("paths: outside the folder is null or dropped; Windows backslashes become /", () => {
  const { f, sent, t } = tracker({ root: "C:\\work\\proj" });
  f.st.activeTextEditor = { document: f.doc("c:\\work\\proj\\src\\a.ts", "x"), selection: sel(0, 0, 0, 0) };
  f.st.textDocuments = [
    f.doc("c:\\work\\proj\\src\\a.ts", "x", { isDirty: true }),
    f.doc("c:\\elsewhere\\b.ts", "x", { isDirty: true }),
    f.doc("c:\\work\\proj\\clean.ts", "x"),
    f.doc("/x", "x", { isDirty: true, scheme: "untitled" }),
  ];
  f.st.tabGroups.all = [{ tabs: [tab("c:\\work\\proj\\src\\a.ts"), tab("c:\\elsewhere\\b.ts"), { input: {} }, { input: null }] }];
  t.resend();
  assert.equal(sent[0].file, "src/a.ts");
  assert.deepEqual(sent[0].dirty, ["src/a.ts"]);
  assert.deepEqual(sent[0].open, ["src/a.ts"]);
  f.st.activeTextEditor = { document: f.doc("c:\\elsewhere\\b.ts", "x"), selection: sel(0, 0, 0, 1) };
  sent.length = 0;
  t.resend();
  assert.equal(sent[0].file, null);
  assert.equal(sent[0].selection, null);
  assert.equal(sent[0].text, null);
  assert.equal(sent.filter((m) => m.type === "editor_diagnostics").length, 0, "no active file in the folder, no diagnostics");
});

test("caps: 50 open, 50 dirty, 50 diagnostics of 300 chars, selection 8 KiB cut on a character", () => {
  const { f, sent, t } = tracker();
  const big = "é".repeat(6000);
  const d = f.doc(path.join(f.root, "a.ts"), big);
  f.st.activeTextEditor = { document: d, selection: sel(0, 0, 0, 6000) };
  f.st.tabGroups.all = [{ tabs: Array.from({ length: 80 }, (_, i) => tab(path.join(f.root, `f${i}.ts`))) }];
  f.st.textDocuments = Array.from({ length: 70 }, (_, i) => f.doc(path.join(f.root, `d${i}.ts`), "x", { isDirty: true }));
  f.st.diagnostics.set(d.uri.fsPath, Array.from({ length: 90 }, (_, i) => ({ range: sel(i, 0, i, 1), message: "m".repeat(400), severity: i % 4, source: "s" })));
  t.resend();
  const s = sent.find((m) => m.type === "editor_state");
  assert.equal(s.open.length, 50);
  assert.equal(s.dirty.length, 50);
  assert.equal(s.truncated, true);
  assert.equal(Buffer.byteLength(s.text, "utf8"), 8192);
  assert.equal(s.text, "é".repeat(4096));
  const dg = sent.find((m) => m.type === "editor_diagnostics");
  assert.equal(dg.items.length, 50);
  assert.ok(dg.items.every((i) => i.message.length === 300));
  assert.deepEqual(dg.items.slice(0, 2).map((i) => i.severity), ["error", "error"], "errors come first");
  assert.deepEqual(new Set(dg.items.map((i) => i.severity)), new Set(["error", "warning", "info"]), "the cap drops the least severe");
});

test("no file contents are sent beyond the selection", () => {
  const { f, sent, t } = tracker();
  const text = "SECRET-TOP\nvisible part\nSECRET-BOTTOM";
  const d = f.doc(path.join(f.root, "a.ts"), text);
  f.st.activeTextEditor = { document: d, selection: sel(1, 0, 1, 12) };
  f.st.textDocuments = [f.doc(path.join(f.root, "b.ts"), "SECRET-OTHER", { isDirty: true })];
  f.st.diagnostics.set(d.uri.fsPath, []);
  t.resend();
  const all = JSON.stringify(sent);
  assert.ok(all.includes("visible part"));
  assert.ok(!all.includes("SECRET"));
});

test("typing in a clean document schedules a state send; typing in a dirty one does not", () => {
  const { f, clock, sent } = tracker();
  const a = f.doc(path.join(f.root, "a.ts"), "x");
  f.st.textDocuments = [a];
  f.ev.change.fire({ document: a });
  assert.equal(clock.pending(), 0, "clean and still clean");
  a.isDirty = true;
  f.ev.change.fire({ document: a });
  clock.tick(150);
  assert.deepEqual(sent[0].dirty, ["a.ts"]);
  f.ev.change.fire({ document: a });
  assert.equal(clock.pending(), 0, "already known dirty");
});

// ---- the extension with a real (fake) driver ----

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "ca-ed-"));
const mk = (f, d = {}) => createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, {
  spawn: (cli, args, cwd) => nodeSpawn(process.execPath, [FAKE, ...args], cwd),
  getVersion: async () => "9.9.9",
  findProgram: () => ({ path: "/usr/local/bin/code-arena" }),
  readFile: () => "<html></html>",
  platform: "linux",
  ...d,
});

async function session(opts = {}, env = {}) {
  const log = path.join(tmp, `log-${Math.random().toString(36).slice(2)}`);
  fs.writeFileSync(log, "");
  const f = fakeVscode({ root: tmp, ...opts });
  const posted = [];
  const msgs = [];
  const webview = {
    options: null, html: "", cspSource: "cs:",
    asWebviewUri: (u) => ({ toString: () => "wv:" + u.fsPath }),
    postMessage: async (m) => { posted.push(m); return true; },
    onDidReceiveMessage: (fn) => { msgs.push(fn); return { dispose() {} }; },
  };
  const saved = {};
  for (const [k, v] of Object.entries({ FAKE_LOG: log, ...env })) { saved[k] = process.env[k]; process.env[k] = v; }
  const pre = opts.pre; if (pre) pre(f);
  const ext = mk(f);
  f.st.view.resolveWebviewView({ webview, visible: true, onDidDispose: () => ({}), onDidChangeVisibility: () => ({}) });
  await until(() => posted.some((m) => m.t === "status" && m.state === "ready"));
  for (const k of Object.keys({ FAKE_LOG: 1, ...env })) { if (saved[k] === undefined) delete process.env[k]; else process.env[k] = saved[k]; }
  const page = (m) => msgs.forEach((fn) => fn(m));
  const driverGot = () => fs.readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
  return { f, ext, posted, page, driverGot, webview };
}

test("on ready the editor state and diagnostics are sent, and again on the page's hello", async () => {
  const s = await session({ pre: (f) => {
    const d = f.doc(path.join(tmp, "a.ts"), "abc def");
    f.st.activeTextEditor = { document: d, selection: sel(0, 0, 0, 3) };
    f.st.diagnostics.set(d.uri.fsPath, [{ range: sel(0, 0, 0, 1), message: "w", severity: 1 }]);
  } });
  await until(() => s.driverGot().length >= 2);
  const got = s.driverGot();
  assert.deepEqual(got.map((m) => m.type), ["editor_state", "editor_diagnostics"]);
  assert.equal(got[0].text, "abc");
  assert.equal(got[1].items[0].severity, "warning");
  s.page({ t: "out", line: '{"type":"hello"}' });
  await until(() => s.driverGot().length >= 4);
  assert.deepEqual(s.driverGot().slice(2).map((m) => m.type), ["editor_state", "editor_diagnostics"]);
  assert.ok(!s.posted.some((m) => m.t === "in" && /editor_/.test(m.line)), "editor_* is accepted silently");
  // a live change goes out after the debounce
  s.f.st.activeTextEditor = { document: s.f.st.activeTextEditor.document, selection: sel(0, 4, 0, 7) };
  s.f.ev.selection.fire({});
  await until(() => s.driverGot().length >= 5);
  assert.equal(s.driverGot()[4].text, "def");
  await s.ext.stop();
});

test("diff flow: page asks, driver answers, a virtual document and vscode.diff open", async () => {
  const s = await session();
  s.page({ t: "diff", call: "c1", path: "src/a.ts" });
  await until(() => s.f.st.executed.length === 1);
  assert.deepEqual(s.driverGot().find((m) => m.type === "diff_get"), { type: "diff_get", call: "c1", path: "src/a.ts" });
  const [id, left, right, title] = s.f.st.executed[0];
  assert.equal(id, "vscode.diff");
  assert.equal(left.toString(), "code-arena-before:/c1/src/a.ts");
  assert.equal(right.fsPath.replace(/\\/g, "/"), path.join(tmp, "src/a.ts").replace(/\\/g, "/"));
  assert.equal(title, "src/a.ts (Code Arena change)");
  assert.equal(s.f.st.providers["code-arena-before"].provideTextDocumentContent(left), "before of src/a.ts");
  assert.ok(s.posted.some((m) => m.t === "in" && m.line.includes('"diff_content"')), "the page still gets it");
  // closing the virtual document drops its text
  s.f.ev.close.fire({ uri: left });
  assert.equal(s.f.st.providers["code-arena-before"].provideTextDocumentContent(left), "");
  // errors: told, no diff
  s.page({ t: "diff", call: "c2", path: "gone.txt" });
  await until(() => s.f.st.infos.length === 1);
  assert.match(s.f.st.infos[0], /no longer has/);
  s.page({ t: "diff", call: "c3", path: "big.txt" });
  await until(() => s.f.st.infos.length === 2);
  assert.match(s.f.st.infos[1], /too big/);
  assert.equal(s.f.st.executed.length, 1);
  // bad requests never reach the driver
  const n = s.driverGot().length;
  s.page({ t: "diff", call: "c4", path: "../escape" });
  s.page({ t: "diff", call: "", path: "a" });
  s.page({ t: "diff", call: { x: 1 }, path: "a" });
  s.page({ t: "diff", call: 7, path: "a" });
  await sleep(100);
  assert.equal(s.driverGot().length, n);
  await s.ext.stop();
});

test("a diff_content nobody asked for opens nothing; only 60 diffs are kept", () => {
  const f = fakeVscode();
  const sent = [];
  const a = new EditorActions(f.vs, { send: (o) => { sent.push(o); return true; }, log() {}, insert() {} });
  a.register();
  a.onDiffContent({ call: "x", path: "a.ts", before: "b", after: "a", created: false, key: "x" });
  assert.equal(f.st.executed.length, 0);
  for (let i = 0; i < 65; i++) {
    a.fromPage({ t: "diff", call: `k${i}`, path: "a.ts" });
    a.onDiffContent({ call: `k${i}`, path: "a.ts", before: `text ${i}`, after: "", created: false, key: `k${i}` });
  }
  assert.equal(sent.length, 65);
  const p = f.st.providers["code-arena-before"];
  const u = (i) => f.vs.Uri.from({ scheme: "code-arena-before", path: `/k${i}/a.ts` });
  assert.equal(p.provideTextDocumentContent(u(0)), "", "the oldest was dropped");
  assert.equal(p.provideTextDocumentContent(u(4)), "");
  assert.equal(p.provideTextDocumentContent(u(5)), "text 5");
  assert.equal(p.provideTextDocumentContent(u(64)), "text 64");
  // the same request answered twice opens one diff
  const before = f.st.executed.length;
  a.onDiffContent({ call: "k64", path: "a.ts", before: "again", after: "", created: false });
  assert.equal(f.st.executed.length, before);
});

test("revert asks first: yes writes diff_revert, no writes nothing", async () => {
  const s = await session();
  s.f.st.warnAnswer = undefined;
  s.page({ t: "revert", call: "c1", path: "src/a.ts" });
  await until(() => s.f.st.warnings.length === 1);
  assert.equal(s.f.st.warnings[0].m, "Revert Code Arena's change to src/a.ts?");
  assert.deepEqual(s.f.st.warnings[0].items, [{ modal: true }, "Revert"]);
  await sleep(100);
  assert.ok(!s.driverGot().some((m) => m.type === "diff_revert"));
  s.f.st.warnAnswer = "Revert";
  s.page({ t: "revert", call: "c1", path: "src/a.ts" });
  await until(() => s.driverGot().some((m) => m.type === "diff_revert"));
  assert.deepEqual(s.driverGot().find((m) => m.type === "diff_revert"), { type: "diff_revert", call: "c1", path: "src/a.ts" });
  await until(() => s.posted.some((m) => m.t === "in" && m.line.includes("diff_reverted")));
  s.page({ t: "revert", call: "c1", path: "../x" });
  await sleep(50);
  assert.equal(s.f.st.warnings.length, 2, "a bad path is not even asked about");
  await s.ext.stop();
});

test("changed: a dirty open document gets the warning, a clean one does not", () => {
  const f = fakeVscode();
  const a = new EditorActions(f.vs, { send: () => true, log() {}, insert() {} });
  f.st.textDocuments = [f.doc(path.join(f.root, "src/a.ts"), "x", { isDirty: true }), f.doc(path.join(f.root, "b.ts"), "x")];
  a.fromPage({ t: "changed", path: "src/a.ts" });
  assert.equal(f.st.warnings.length, 1);
  assert.equal(f.st.warnings[0].m, "src/a.ts has unsaved changes in the editor, and Code Arena changed it on disk: save or revert in the editor to choose which to keep.");
  a.fromPage({ t: "changed", path: "b.ts" });
  a.fromPage({ t: "changed", path: "nothing.ts" });
  a.fromPage({ t: "changed", path: "../a" });
  assert.equal(f.st.warnings.length, 1);
});

test("open: inside the folder opens at the line; escapes and untrusted are refused", async () => {
  const f = fakeVscode();
  const logs = [];
  const a = new EditorActions(f.vs, { send: () => true, log: (t) => logs.push(t), insert() {} });
  a.fromPage({ t: "open", path: "src/a.ts", line: 12 });
  await until(() => f.st.shown.length === 1);
  assert.equal(f.st.opened[0].fsPath, "/work/proj/src/a.ts");
  assert.equal(f.st.shown[0].o.selection.start.line, 11);
  a.fromPage({ t: "open", path: "/work/proj/b.ts" });
  await until(() => f.st.shown.length === 2);
  assert.equal(f.st.shown[1].o.selection.start.line, 0);
  for (const bad of ["../x", "a/../../x", "/etc/passwd", "..\\x", "C:\\Windows\\x", "", 7, null, "/work/proj/../x", "/work/proj"]) a.fromPage({ t: "open", path: bad });
  await sleep(50);
  assert.equal(f.st.opened.length, 2, "nothing else was opened");
  f.st.isTrusted = false;
  a.fromPage({ t: "open", path: "src/a.ts" });
  await sleep(20);
  assert.equal(f.st.opened.length, 2);
  f.st.isTrusted = true;
  f.st.throwOpen = true;
  a.fromPage({ t: "open", path: "src/gone.ts" });
  await until(() => f.st.warnings.length === 1);
  assert.equal(f.st.warnings[0].m, "Cannot open src/gone.ts.");
});

test("addSelection and addFile post {t:insert} to the page, after its ready", async () => {
  const s = await session({ pre: (f) => {
    const d = f.doc(path.join(tmp, "src/a.ts"), "one\ntwo\nthree");
    f.st.activeTextEditor = { document: d, selection: sel(1, 0, 2, 5) };
  } });
  s.page({ t: "ready" });
  s.f.st.cmds["codeArena.addSelection"]();
  assert.deepEqual(s.f.st.executed.at(-1), ["codeArena.chat.focus"]);
  const ins = s.posted.filter((m) => m.t === "insert");
  assert.equal(ins.length, 1);
  assert.equal(ins[0].text, "@src/a.ts:2-3\n```typescript\ntwo\nthree\n```\n");
  s.f.st.cmds["codeArena.addFile"]();
  assert.equal(s.posted.filter((m) => m.t === "insert")[1].text, "@src/a.ts ");
  s.f.st.cmds["codeArena.addFile"]({ fsPath: path.join(tmp, "x/y.ts") });
  assert.equal(s.posted.filter((m) => m.t === "insert")[2].text, "@x/y.ts ");
  s.f.st.cmds["codeArena.addFile"]({ fsPath: "/elsewhere/y.ts" });
  assert.equal(s.posted.filter((m) => m.t === "insert").length, 3);
  assert.equal(s.f.st.infos.length, 1);
  // an empty selection says so
  s.f.st.activeTextEditor = { document: s.f.st.activeTextEditor.document, selection: sel(0, 1, 0, 1) };
  s.f.st.cmds["codeArena.addSelection"]();
  assert.equal(s.f.st.infos.length, 2);
  await s.ext.stop();
});

test("an insert asked before the page is ready waits for its ready; a long selection is cut at 8 KiB; a fence in it is outgrown", async () => {
  const s = await session({ pre: (f) => {
    const d = f.doc(path.join(tmp, "a.md"), "```\n" + "x".repeat(10000));
    f.st.activeTextEditor = { document: d, selection: sel(0, 0, 0, 20000) };
  } });
  s.f.st.cmds["codeArena.addSelection"]();
  assert.equal(s.posted.filter((m) => m.t === "insert").length, 0);
  s.page({ t: "ready" });
  const t = s.posted.find((m) => m.t === "insert").text;
  assert.ok(t.startsWith("@a.md:1-1\n````"));
  assert.ok(t.length < 8192 + 100);
  assert.ok(t.includes("(cut: the selection is longer)"));
  await s.ext.stop();
});

test("a driver that is not an editor client answers with a notice and the host carries on", async () => {
  const s = await session({}, { FAKE_CLIENT: "other" });
  s.page({ t: "out", line: '{"type":"editor_state","file":null}' });
  await until(() => s.posted.some((m) => m.t === "in" && m.line.includes("Only an editor client")));
  s.page({ t: "diff", call: "c", path: "a.ts" });
  await until(() => s.posted.filter((m) => m.t === "in" && m.line.includes("Only an editor client")).length >= 2);
  assert.equal(s.f.st.executed.length, 0, "no diff opens without diff_content");
  await s.ext.stop();
});

test("the driver is told whether the person is at the window, when that changes and when it starts again", () => {
  const { InFront } = require("../out/in-front.js");
  let heard;
  const w = { state: { focused: true, active: true }, onDidChangeWindowState: (f) => { heard = f; return { dispose() {} }; } };
  const sent = [];
  const seat = new InFront({ window: w }, (o) => sent.push(o));
  seat.start();
  heard();
  assert.deepEqual(sent, [], "no driver yet");
  seat.setReady(true);
  heard();
  assert.deepEqual(sent, [{ type: "in_front", front: true }]);
  w.state = { focused: true, active: false };
  heard();
  w.state = { focused: false, active: false };
  heard();
  assert.deepEqual(sent.map((m) => m.front), [true, false]);
  seat.setReady(false);
  seat.setReady(true);
  assert.deepEqual(sent.map((m) => m.front), [true, false, false], "the new driver is told");
  // An editor that does not say has nothing said for it.
  const none = new InFront({ window: {} }, (o) => sent.push(o));
  assert.deepEqual(none.start(), []);
  none.setReady(true);
  assert.equal(sent.length, 3);
});

test("change paths: from the repository's top to the open folder, by the driver's prefix or the nearest .git", () => {
  assert.deepEqual(P.changePath("/r/pkg", "pkg/", "pkg/src/a.rs"), { sent: "pkg/src/a.rs", file: "src/a.rs" });
  assert.deepEqual(P.changePath("/r/pkg", "pkg/", "other/a.rs"), { sent: "other/a.rs", file: null });
  assert.deepEqual(P.changePath("/r/pkg", "pkg/", "pkgs/a.rs"), { sent: "pkgs/a.rs", file: null });
  assert.deepEqual(P.changePath("/r/pkg", "pkg/", "/r/pkg/a.rs"), { sent: "pkg/a.rs", file: "a.rs" });
  assert.deepEqual(P.changePath("/r", "", "a.rs"), { sent: "a.rs", file: "a.rs" });
  for (const bad of ["../a", "/etc/passwd", "", 4, "a/../b"]) assert.equal(P.changePath("/r/pkg", "pkg/", bad), null, String(bad));
  assert.deepEqual(["", "pkg/", "a/b/", "pkg", "../x/", "/r/", 3, undefined].map(P.changePrefix), ["", "pkg/", "a/b/", null, null, null, null, null]);
  const has = (...p) => (x) => p.includes(x);
  assert.equal(P.prefixByGit("/r/a/b", has("/r/.git")), "a/b/");
  assert.equal(P.prefixByGit("/r/a/b", has("/r/.git", "/r/a/b/.git")), "", "the nearest");
  assert.equal(P.prefixByGit("/r/a", has()), "");
  assert.equal(P.prefixByGit("C:\\r\\pkg", has("C:/r/.git")), "pkg/");
});

for (const [how, dep] of [["the driver's prefix", { prefix: () => "pkg/" }], ["an older driver, by .git", { prefix: () => null, exists: (p) => p === "/r/.git" }]]) {
  test(`a folder inside a repository (${how}): the diff, the warning, open and revert are of the right file`, async () => {
    const f = fakeVscode({ root: "/r/pkg" });
    const sent = [];
    const a = new EditorActions(f.vs, { send: (o) => { sent.push(o); return true; }, log() {}, insert() {}, ...dep });
    a.register();
    a.fromPage({ t: "diff", call: "c", path: "pkg/src/a.ts" });
    assert.deepEqual(sent, [{ type: "diff_get", call: "c", path: "pkg/src/a.ts" }], "asked by the driver's name");
    a.onDiffContent({ call: "c", path: "pkg/src/a.ts", before: "b", after: "a", created: false });
    const [cmd, left, right, title] = f.st.executed.at(-1);
    assert.equal(cmd, "vscode.diff");
    assert.equal(right.fsPath, "/r/pkg/src/a.ts");
    assert.equal(left.path, "/c/src/a.ts");
    assert.equal(title, "src/a.ts (Code Arena change)");
    // A change's path is from the top; a link in an answer is from the folder.
    a.fromPage({ t: "open", path: "pkg/src/a.ts", top: true });
    a.fromPage({ t: "open", path: "pkg/src/a.ts" });
    await sleep(5);
    assert.deepEqual(f.st.opened.map((u) => u.fsPath), ["/r/pkg/src/a.ts", "/r/pkg/pkg/src/a.ts"]);
    // Unsaved text in the file: said, and never reverted under it.
    f.st.textDocuments = [f.doc("/r/pkg/src/a.ts", "x", { isDirty: true })];
    f.st.warnAnswer = "Revert";
    a.fromPage({ t: "changed", path: "pkg/src/a.ts" });
    assert.match(f.st.warnings.at(-1).m, /^src\/a\.ts has unsaved changes/);
    a.fromPage({ t: "revert", call: "c", path: "pkg/src/a.ts" });
    await sleep(5);
    assert.match(f.st.warnings.at(-1).m, /was not reverted/);
    assert.equal(sent.length, 1);
    f.st.textDocuments = [];
    a.fromPage({ t: "revert", call: "c", path: "pkg/src/a.ts" });
    await sleep(5);
    assert.deepEqual(sent.at(-1), { type: "diff_revert", call: "c", path: "pkg/src/a.ts" });
    // A file of the repository outside the folder: words, no diff of another file.
    const n = f.st.executed.length;
    a.fromPage({ t: "diff", call: "c", path: "other/b.ts" });
    a.fromPage({ t: "open", path: "other/b.ts", top: true });
    await sleep(5);
    assert.equal(sent.length, 2);
    assert.equal(f.st.executed.length, n);
    assert.equal(f.st.infos.filter((m) => /^other\/b\.ts is outside the folder/.test(m)).length, 2);
  });
}

test("the edits of an answer in one editor: each file once, asked again while the driver is busy, what is gone counted", async () => {
  const f = fakeVscode({ root: "/r" });
  let busy = 1;
  const a = new EditorActions(f.vs, {
    send: (o) => {
      setTimeout(() => {
        if (busy-- > 0) return a.onDiffContent({ call: o.call, path: o.path, error: "busy" });
        a.onDiffContent(o.path === "gone.ts" ? { call: o.call, path: o.path, error: "gone" } : { call: o.call, path: o.path, before: `was ${o.path}`, after: "" });
      }, 1);
      return true;
    },
    log() {}, insert() {}, prefix: () => "",
  });
  a.register();
  await a.showAll([{ call: "1", path: "a.ts" }, { call: "2", path: "gone.ts" }, { call: "3", path: "b.ts" }]);
  const [cmd, title, rows] = f.st.executed.at(-1);
  assert.equal(cmd, "vscode.changes");
  assert.match(title, /^Edits of/, "a command's changes are not in it, so it does not say everything");
  assert.deepEqual(rows.map((r) => [r[1].path, r[2].fsPath]), [["/1/a.ts", "/r/a.ts"], ["/3/b.ts", "/r/b.ts"]]);
  assert.equal(f.st.providers["code-arena-before"].provideTextDocumentContent(rows[1][1]), "was b.ts");
  assert.match(f.st.infos.at(-1), /^1 file of the last answer cannot be shown/);
  await a.showAll([]);
  assert.match(f.st.infos.at(-1), /edited no file/);
});

test("a review's findings are not said to the driver as the file's problems", () => {
  const { f, clock, sent } = tracker();
  f.st.activeTextEditor = { document: f.doc("/work/proj/a.ts", "x"), selection: sel(0, 0, 0, 0) };
  f.st.diagnostics.set("/work/proj/a.ts", [{ range: sel(0, 0, 0, 1), message: "real", severity: 0, source: "ts" }, { range: sel(0, 0, 0, 1), message: "said by the reviewer", severity: 0, source: "Code Arena review" }]);
  f.ev.activeEditor.fire();
  clock.tick(400);
  assert.deepEqual(sent.find((m) => m.type === "editor_diagnostics").items.map((i) => i.message), ["real"]);
});

test("flush says a waiting change of the state at once, and nothing when none waits", () => {
  const { f, clock, sent, t } = tracker();
  clock.tick(400);
  const n = sent.length;
  t.flush();
  assert.equal(sent.length, n);
  f.st.textDocuments = [f.doc("/work/proj/a.ts", "x", { isDirty: true })];
  f.st.activeTextEditor = { document: f.st.textDocuments[0], selection: sel(0, 0, 0, 0) };
  f.ev.activeEditor.fire();
  t.flush();
  assert.deepEqual(sent.filter((m) => m.type === "editor_state").at(-1).dirty, ["a.ts"]);
  const m = sent.length;
  clock.tick(400);
  assert.equal(sent.filter((x, i) => i >= m && x.type === "editor_state").length, 0, "not twice");
});

test("a repository's file outside the open folder with unsaved text is not reverted under it", async () => {
  for (const [root, prefix, path, dirty, reverted] of [
    ["/r/pkg", "pkg/", "other/b.ts", "/r/other/b.ts", false],
    ["/r/pkg", "pkg/", "other/b.ts", "/r/other/c.ts", true],
    ["C:\\r\\Pkg", "Pkg/", "other/b.ts", "c:\\r\\other\\b.ts", false],
    ["/link", "pkg/", "other/b.ts", "/link/other/b.ts", true], // opened by a link: where the top is, is not known
  ]) {
    const f = fakeVscode({ root });
    const sent = [];
    const a = new EditorActions(f.vs, { send: (o) => { sent.push(o); return true; }, log() {}, insert() {}, prefix: () => prefix });
    f.st.textDocuments = [f.doc(dirty, "x", { isDirty: true })];
    f.st.warnAnswer = "Revert";
    a.fromPage({ t: "revert", call: "c", path });
    await sleep(5);
    assert.equal(sent.length, reverted ? 1 : 0, `${root} ${dirty}`);
    if (!reverted) assert.match(f.st.warnings.at(-1).m, /^other\/b\.ts has unsaved changes in the editor, so it was not reverted/);
  }
});

test("the edits of an answer asked for twice at once open once, and none is called missing", async () => {
  const f = fakeVscode({ root: "/r" });
  const a = new EditorActions(f.vs, {
    send: (o) => { setTimeout(() => a.onDiffContent({ call: o.call, path: o.path, before: "b", after: "" }), 2); return true; },
    log() {}, insert() {}, prefix: () => "",
  });
  const list = [{ call: "1", path: "a.ts" }];
  await Promise.all([a.showAll(list), a.showAll(list)]);
  assert.equal(f.st.executed.filter(([c]) => c === "vscode.changes").length, 1);
  assert.deepEqual(f.st.infos, []);
  await a.showAll(list);
  assert.equal(f.st.executed.filter(([c]) => c === "vscode.changes").length, 2, "and again later");
});

test("a line is parsed once for all who read it, and one too large for none", () => {
  const line = '{"type":"state","session":"s"}';
  const m = P.parsedLine(line);
  assert.equal(P.parsedLine(line), m);
  P.lineRead();
  assert.notEqual(P.parsedLine(line), m);
  for (const bad of ["[1]", "null", "{", `{"a":"${"x".repeat(P.MAX_PARSE)}"}`]) assert.equal(P.parsedLine(bad), null);
});
