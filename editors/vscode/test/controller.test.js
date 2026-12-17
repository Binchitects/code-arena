"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const os = require("node:os");
const path = require("node:path");
const { createExtension: realCreate } = require("../out/controller.js");
// Whatever a test leaves running (a failed assertion skips its own stop) is ended after it, so a failure cannot hang the file.
const live = [];
const createExtension = (...a) => { const e = realCreate(...a); live.push(e); return e; };
test.afterEach(async () => { await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined))); });

const { nodeSpawn } = require("../out/node-host.js");
const { pageHtml, csp } = require("../out/html.js");

const FAKE = path.join(__dirname, "fake-driver.js");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 5000) => {
  const t = Date.now();
  while (!f()) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(10); }
};

function fakeVscode(opts = {}) {
  const cmds = {}, listeners = {}, posted = [], warnings = [];
  const msgHandlers = [];
  const out = { lines: [], appendLine(s) { this.lines.push(s); }, show() { this.shown = true; }, dispose() {} };
  const bar = { text: "", show() {}, hide() {}, dispose() {} };
  let provider = null;
  const uri = (p) => ({ fsPath: p, toString: () => "vsc://" + p });
  const folders = opts.folders === undefined ? [{ uri: uri(os.tmpdir()), name: "t" }] : opts.folders;
  const cfg = { cliPath: opts.cliPath ?? "", startOnOpen: opts.startOnOpen ?? true };
  const none = () => ({ dispose() {} });
  const vs = {
    languages: { getDiagnostics: () => [], onDidChangeDiagnostics: none },
    StatusBarAlignment: { Left: 1, Right: 2 },
    Uri: { file: uri, joinPath: (b, ...p) => uri(path.join(b.fsPath, ...p)) },
    window: {
      createOutputChannel: () => out,
      showWarningMessage: async (m) => { warnings.push(m); return undefined; },
      createStatusBarItem: () => bar,
      activeTextEditor: undefined, onDidChangeActiveTextEditor: none, onDidChangeTextEditorSelection: none,
      tabGroups: { all: [], onDidChangeTabs: none },
      registerWebviewViewProvider: (id, p, o) => { vs.registered = { id, o }; provider = p; return { dispose() {} }; },
    },
    commands: {
      registerCommand: (id, fn) => { cmds[id] = fn; return { dispose() {} }; },
      executeCommand: async (id) => { cmds.executed = id; },
    },
    workspace: {
      get workspaceFolders() { return folders; },
      getConfiguration: () => ({ get: (k) => cfg[k] }),
      onDidChangeConfiguration: (fn) => { listeners.config = fn; return { dispose() {} }; },
      textDocuments: [], onDidChangeTextDocument: none, onDidSaveTextDocument: none, onDidCloseTextDocument: none,
      registerTextDocumentContentProvider: none,
      onDidChangeWorkspaceFolders: (fn) => { listeners.folders = fn; return { dispose() {} }; },
    },
  };
  const webview = {
    options: null, html: "", cspSource: "vsc-cs:",
    asWebviewUri: (u) => ({ toString: () => "wv:" + u.fsPath.replace(/\\/g, "/") }),
    postMessage: async (m) => { posted.push(m); return true; },
    onDidReceiveMessage: (fn) => { msgHandlers.push(fn); return { dispose() {} }; },
  };
  const view = { webview, visible: true, onDidDispose: () => ({}), onDidChangeVisibility: () => ({}) };
  return { vs, cmds, listeners, posted, warnings, out, bar, view, webview, send: (m) => msgHandlers.forEach((f) => f(m)), resolve: () => provider.resolveWebviewView(view), cfg };
}

function deps(extra = {}) {
  return {
    spawn: (cli, args, cwd) => nodeSpawn(process.execPath, [FAKE, ...args], cwd),
    getVersion: async () => "9.9.9",
    resolveCli: (s) => s || "/bundled/code-arena",
    readFile: () => '<html><head><meta http-equiv="Content-Security-Policy" content="x"><script type="module" src="./assets/a.js"></script></head></html>',
    chmodExec: () => {},
    platform: "linux", arch: "x64",
    clock: undefined,
    ...extra,
  };
}

test("view is wired, page ready gets status and state, out lines reach the driver", async () => {
  const f = fakeVscode();
  const ext = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
  assert.equal(f.vs.registered.id, "codeArena.chat");
  assert.equal(f.vs.registered.o.webviewOptions.retainContextWhenHidden, true);
  f.resolve();
  assert.equal(f.webview.options.enableScripts, true);
  assert.deepEqual(f.webview.options.localResourceRoots.map((u) => u.fsPath.replace(/\\/g, "/")), ["/ext/media"]);
  assert.ok(f.webview.html.includes('src="wv:/ext/media/page/assets/a.js"'));
  assert.ok(f.webview.html.includes("default-src 'none'"));
  await until(() => f.posted.some((m) => m.t === "status" && m.state === "ready"));
  f.send({ t: "out", line: '{"type":"hello"}' });
  await until(() => f.posted.some((m) => m.t === "in" && m.line.includes('"state"')));
  f.posted.length = 0;
  f.send({ t: "ready" });
  assert.ok(f.posted.filter((m) => m.t === "in" && m.line === '{"to_face":1,"type":"state","n":1}').length >= 1);
  f.send({ t: "out", line: '{"type":"ping"}' });
  await until(() => f.posted.some((m) => m.t === "in" && m.line.includes('"echo"')));
  f.send({ t: "out", line: "garbage" });
  f.send({ t: "weird" }); f.send(null); f.send("s");
  assert.ok(f.out.lines.some((l) => l.includes("dropped a line from the page")));
  assert.ok(!f.out.lines.join("\n").includes("ping"), "page lines are not logged");
  await ext.stop();
});

test("no folder: nofolder status, nothing started", async () => {
  const f = fakeVscode({ folders: [] });
  let spawned = 0;
  const ext = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps({ spawn: () => { spawned++; } }));
  f.resolve();
  f.send({ t: "ready" });
  assert.ok(f.posted.some((m) => m.t === "status" && m.state === "nofolder"));
  assert.equal(spawned, 0);
  await ext.stop();
});

test("no program: nocli status", async () => {
  const f = fakeVscode();
  const ext = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps({ resolveCli: () => null }));
  f.resolve();
  assert.ok(f.posted.some((m) => m.state === "nocli" && /cliPath/.test(m.text)));
  await ext.stop();
});

test("startOnOpen false waits for the view; commands work", async () => {
  const f = fakeVscode({ startOnOpen: false });
  let spawned = 0;
  const d = deps({ spawn: (...a) => { spawned++; return nodeSpawn(process.execPath, [FAKE, ...a[1]], a[2]); } });
  const ext = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, d);
  await sleep(50);
  assert.equal(spawned, 0);
  f.resolve();
  await until(() => spawned === 1);
  await until(() => f.posted.some((m) => m.state === "ready"));
  await f.cmds["codeArena.restart"]();
  await until(() => spawned === 2);
  f.cmds["codeArena.showLog"]();
  assert.equal(f.out.shown, true);
  await f.cmds["codeArena.openChat"]();
  assert.equal(f.cmds.executed, "codeArena.chat.focus");
  await ext.stop();
});

test("a changed cliPath restarts with the new program", async () => {
  const f = fakeVscode();
  const seen = [];
  const d = deps({ resolveCli: (s) => s || "/bundled", getVersion: async (c) => { seen.push(c); return "9.9.9"; } });
  const ext = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, d);
  await until(() => seen.length === 1);
  f.cfg.cliPath = "/mine";
  f.listeners.config({ affectsConfiguration: (s) => s === "codeArena.cliPath" });
  await until(() => seen.length === 2);
  assert.deepEqual(seen, ["/bundled", "/mine"]);
  await sleep(100);
  await ext.stop();
});

const mk = (f, d) => createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, d);
const counting = (counter) => deps({ spawn: (cli, args, cwd) => { counter.n++; counter.live++; const c = nodeSpawn(process.execPath, [FAKE, ...args], cwd); c.onExit(() => counter.live--); return c; } });

test("restart race: overlapping restarts and view resolves start exactly one host at a time", async () => {
  const f = fakeVscode();
  const c = { n: 0, live: 0, maxLive: 0 };
  const d = counting(c);
  const sp = d.spawn;
  d.spawn = (...a) => { const r = sp(...a); c.maxLive = Math.max(c.maxLive, c.live); return r; };
  const ext = mk(f, d);
  f.resolve();
  await until(() => f.posted.some((m) => m.state === "ready"));
  f.cfg.cliPath = "/other";
  const p = [];
  for (let i = 0; i < 4; i++) { f.listeners.config({ affectsConfiguration: () => true }); p.push(f.cmds["codeArena.restart"]()); }
  f.resolve(); f.resolve();
  await Promise.all(p);
  await until(() => f.posted.filter((m) => m.state === "ready").length >= 2);
  await sleep(300);
  assert.equal(c.maxLive, 1, "never two drivers at once");
  assert.equal(c.live, 1);
  assert.equal(c.n, 2, "one start before, one after the burst");
  await ext.stop();
  await sleep(100);
  assert.equal(c.live, 0);
});

test("stop during a pending restart leaves nothing running and nothing starts after", async () => {
  const f = fakeVscode();
  const c = { n: 0, live: 0 };
  const ext = mk(f, counting(c));
  f.resolve();
  await until(() => f.posted.some((m) => m.state === "ready"));
  f.cfg.cliPath = "/other";
  f.listeners.config({ affectsConfiguration: () => true });
  await ext.stop();
  f.resolve();
  await sleep(400);
  assert.equal(c.live, 0);
  assert.equal(c.n, 1);
});

test("a refused driver is not restarted; the Restart command starts it again", async () => {
  const f = fakeVscode();
  const c = { n: 0, live: 0 };
  const d = counting(c);
  const sp = d.spawn;
  let mode = "refuse";
  d.spawn = (cli, args, cwd) => { process.env.FAKE_MODE = mode; try { return sp(cli, args, cwd); } finally { delete process.env.FAKE_MODE; } };
  const ext = mk(f, d);
  f.resolve();
  await until(() => f.posted.some((m) => m.state === "refused"));
  await sleep(1300);
  assert.equal(c.n, 1);
  mode = "normal";
  await f.cmds["codeArena.restart"]();
  await until(() => f.posted.some((m) => m.state === "ready"));
  assert.equal(c.n, 2);
  await ext.stop();
});

test("pageHtml: CSP replaced, assets through the webview, absolute URLs kept", () => {
  const h = pageHtml('<head><meta http-equiv="Content-Security-Policy" content="x"><link href="/a.css" rel="stylesheet"><a href="#x"></a><a href="https://e.com"></a><script src="./b.js"></script></head>', "CS", (r) => "U/" + r);
  assert.ok(h.includes('href="U/a.css"') && h.includes('src="U/b.js"'));
  assert.ok(h.includes('href="#x"') && h.includes('href="https://e.com"'));
  assert.equal((h.match(/Content-Security-Policy/g) || []).length, 1);
  assert.equal(csp("CS"), "default-src 'none'; script-src CS; style-src CS 'unsafe-inline'; font-src CS; img-src CS data:; worker-src blob:");
});

const ctxOf = (f) => ({ extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] });

test("bundled program without the execute bit is chmod'ed once; with it, not at all", async () => {
  const calls = [];
  let exec = false;
  const f = fakeVscode();
  const ext = createExtension(f.vs, ctxOf(f), deps({ chmodExec: (p) => { calls.push(p); }, isExecutable: () => exec }));
  f.resolve();
  await until(() => f.posted.some((m) => m.state === "ready"));
  await f.cmds["codeArena.restart"]();
  await until(() => f.posted.filter((m) => m.state === "ready").length >= 1);
  assert.deepEqual(calls, ["/bundled/code-arena"], "once, although the program started twice");
  assert.equal(f.warnings.length, 0);
  await ext.stop();
  const g = fakeVscode();
  const calls2 = [];
  const ext2 = createExtension(g.vs, ctxOf(g), deps({ chmodExec: (p) => { calls2.push(p); }, isExecutable: () => true }));
  g.resolve();
  await until(() => g.posted.some((m) => m.state === "ready"));
  assert.equal(calls2.length, 0);
  await ext2.stop();
});

test("chmod failure is shown in words and logged; on win32 or with cliPath nothing is touched", async () => {
  const f = fakeVscode();
  const ext = createExtension(f.vs, ctxOf(f), deps({ chmodExec: () => { throw new Error("EPERM: read-only file system"); }, isExecutable: () => false }));
  f.resolve();
  await until(() => f.warnings.length === 1);
  assert.match(f.warnings[0], /could not make its bundled program executable \(EPERM/);
  assert.ok(f.out.lines.some((l) => l.includes("could not make the bundled program executable")));
  await ext.stop();
  for (const [opts, extra] of [[{}, { platform: "win32" }], [{ cliPath: "/mine/code-arena" }, {}]]) {
    const g = fakeVscode(opts);
    let n = 0;
    const e = createExtension(g.vs, ctxOf(g), deps({ chmodExec: () => { n++; }, isExecutable: () => false, ...extra }));
    g.resolve();
    await sleep(50);
    assert.equal(n, 0);
    await e.stop();
  }
});
