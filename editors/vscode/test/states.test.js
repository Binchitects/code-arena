"use strict";
// The states of the program as the editor shows them: context keys, status bar, notification, buttons, never a throw.
const test = require("node:test");
const assert = require("node:assert/strict");
const { createExtension: realCreate, activateSafely } = require("../out/controller.js");
const { fakeVscode, deps } = require("./fake-host-vscode.js");
const { nodeSpawn } = require("../out/node-host.js");
const path = require("node:path");
const FAKE = path.join(__dirname, "fake-driver.js");

const live = [];
const create = (...a) => { const e = realCreate(...a); live.push(e); return e; };
test.afterEach(async () => { await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined))); });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 6000) => { const t = Date.now(); while (!f()) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(10); } };
const ctxOf = (f) => ({ extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] });
// helloMs is far longer than silenceMs: a program slow to start (node on a loaded Windows machine) is not a silent one.
const fast = { checkMs: 20, silenceMs: 150, helloMs: 5000, backoff: () => 10, quitMs: 300 };
// A crash is told by the end of the program, and a loaded Windows machine tells that late: meanwhile it is not a silent one.
const dying = { ...fast, silenceMs: 5000 };
const withMode = (mode, extra = {}) => deps({
  timing: mode.startsWith("crash") ? dying : fast,
  spawn: (cli, args, cwd) => { process.env.FAKE_MODE = mode; try { return nodeSpawn(process.execPath, [FAKE, ...args], cwd); } finally { delete process.env.FAKE_MODE; } },
  ...extra,
});
const start = (f, d) => { const e = create(f.vs, ctxOf(f), d); f.resolve(); return e; };

test("nofolder: context keys, status bar with the open-folder action, nothing started", async () => {
  const f = fakeVscode({ folders: [] });
  let spawned = 0;
  start(f, deps({ spawn: () => { spawned++; throw new Error("no"); } }));
  assert.equal(f.contexts["codeArena.state"], "nofolder");
  assert.equal(f.contexts["codeArena.problem"], true);
  assert.equal(f.bar.visible, true);
  assert.equal(f.bar.command, "workbench.action.files.openFolder");
  assert.match(f.bar.text, /\$\(folder\)/);
  assert.match(f.bar.tooltip, /Open a folder/);
  assert.match(f.tree.description, /Open a folder/);
  assert.equal(spawned, 0);
});

test("nocli (no program on this machine): the guidance view, its words and the context keys", async () => {
  const f = fakeVscode();
  start(f, deps({ findProgram: () => null }));
  assert.equal(f.contexts["codeArena.state"], "nocli");
  assert.equal(f.contexts["codeArena.hostKind"], "local");
  assert.equal(f.contexts["codeArena.installOs"], "unix");
  assert.equal(f.contexts["codeArena.needsUpdate"], false);
  assert.equal(f.bar.command, "codeArena.problem.focus");
  assert.match(f.bar.text, /Not found/);
  assert.equal(f.contexts["codeArena.notInstalled"], true);
  assert.equal(f.bar.backgroundColor.id, "statusBarItem.warningBackground");
  assert.match(f.tree.description, /^Code Arena is not installed on this computer\. Install Code Arena on the machine where your folder is, then open this view\./);
  assert.match(f.bar.tooltip, /not installed on this computer/);
});

test("nocli with a program that was found but cannot run is not \"not installed\"", async () => {
  const f = fakeVscode();
  start(f, deps({ getVersion: async () => { throw Object.assign(new Error("spawn /x EACCES"), { code: "EACCES" }); } }));
  await until(() => f.contexts["codeArena.state"] === "nocli");
  assert.equal(f.contexts["codeArena.notInstalled"], false, "the install guidance is for no program at all");
  assert.match(f.tree.description, /permission denied/);
});

test("a program that came with the extension and is gone: reinstall the extension, not the install command", async () => {
  const f = fakeVscode();
  start(f, deps({ findProgram: () => null, insideGone: () => "lost" }));
  assert.equal(f.contexts["codeArena.state"], "nocli");
  assert.equal(f.contexts["codeArena.notInstalled"], false);
  assert.equal(f.contexts["codeArena.insideGone"], "lost");
  assert.match(f.tree.description, /came with this extension is no longer there.*Reinstall the Code Arena extension/);
});

test("a package made for another system says so, and neither to reinstall nor the install view", async () => {
  const f = fakeVscode();
  start(f, deps({ findProgram: () => null, insideGone: () => "foreign" }));
  assert.equal(f.contexts["codeArena.state"], "nocli");
  assert.equal(f.contexts["codeArena.notInstalled"], false);
  assert.equal(f.contexts["codeArena.insideGone"], "foreign", "the view's own words are chosen by it");
  assert.match(f.tree.description, /made for another system.*Install the extension's package for this system/);
  assert.doesNotMatch(f.tree.description, /virus scanner|Reinstall/);
});

test("nocli names the kind of machine, and Windows gets the PowerShell command", async () => {
  for (const [remoteName, kind, words] of [["ssh-remote", "ssh", /on the SSH host/], ["wsl", "wsl", /in WSL/], ["dev-container", "container", /in the container/]]) {
    const f = fakeVscode({ remoteName });
    start(f, deps({ findProgram: () => null }));
    assert.equal(f.contexts["codeArena.hostKind"], kind);
    assert.match(f.tree.description, words);
  }
  const w = fakeVscode();
  start(w, deps({ findProgram: () => null, platform: "win32" }));
  assert.equal(w.contexts["codeArena.installOs"], "windows");
});

test("a program older than the extension needs: refused with the versions and the update command, never started", async () => {
  const f = fakeVscode({ remoteName: "ssh-remote" });
  let spawned = 0;
  start(f, deps({ getVersion: async () => "1.7.0", spawn: () => { spawned++; throw new Error("no"); } }));
  await until(() => f.contexts["codeArena.state"] === "refused");
  assert.equal(f.contexts["codeArena.needsUpdate"], true);
  assert.equal(spawned, 0);
  assert.match(f.out.lines.join("\n"), /Code Arena 1\.7\.0 is installed on the SSH host, but this extension needs 1\.8\.0 or newer\./);
  assert.match(f.bar.tooltip, /install\.sh/);
  assert.equal(f.errors.length, 0);
  // a newer program (the fake says 9.9.9) works, and the key is false again
  const g = fakeVscode();
  start(g, deps({ timing: fast, getVersion: async () => "9.9.9" }));
  await until(() => g.contexts["codeArena.state"] === "ready");
  assert.equal(g.contexts["codeArena.needsUpdate"], false);
});

test("nocli (the program is missing or not runnable) shows words, not the system's message", async () => {
  for (const [code, re] of [["ENOENT", /was not found/], ["EACCES", /permission denied/], ["ENOEXEC", /wrong platform/]]) {
    const f = fakeVscode();
    start(f, deps({ getVersion: async () => { throw Object.assign(new Error(`spawn /x ${code} at Object.<anonymous> (file.js:1:1)`), { code }); } }));
    await until(() => f.contexts["codeArena.state"] === "nocli");
    assert.match(f.tree.description, re);
    assert.ok(!f.posted.some((m) => m.t === "status" && /spawn|file\.js/.test(m.text)), "nothing raw in the page");
    assert.equal(f.errors.length, 0, "no notification for a missing program");
  }
});

test("ready: the bar follows the statusBar setting (problems hides it, always shows it, never hides it)", async () => {
  const f = fakeVscode();
  start(f, deps({ timing: fast }));
  await until(() => f.contexts["codeArena.state"] === "ready");
  assert.equal(f.contexts["codeArena.problem"], false);
  assert.equal(f.bar.visible, false, "default: problems only");
  f.cfg.statusBar = "always";
  f.listeners.config({ affectsConfiguration: (k) => k === "codeArena.statusBar" });
  assert.equal(f.bar.visible, true);
  assert.equal(f.bar.command, "codeArena.openChat");
  assert.match(f.bar.text, /comment-discussion/);
  f.cfg.statusBar = "never";
  f.listeners.config({ affectsConfiguration: (k) => k === "codeArena.statusBar" });
  assert.equal(f.bar.visible, false);
  f.cfg.statusBar = "nonsense";
  f.listeners.config({ affectsConfiguration: (k) => k === "codeArena.statusBar" });
  assert.equal(f.bar.visible, false, "an unknown value means problems, so ready is hidden");
});

test("silent: restarted once, then the state silent with one notification; Restart in it starts again", async () => {
  const f = fakeVscode({ runCommands: true });
  let n = 0;
  const base = withMode("silent");
  const d = { ...base, spawn: (...a) => { n++; return base.spawn(...a); } };
  start(f, d);
  await until(() => f.contexts["codeArena.state"] === "silent");
  assert.equal(n, 2);
  assert.equal(f.contexts["codeArena.problem"], true);
  assert.equal(f.bar.command, "codeArena.restart");
  assert.equal(f.bar.backgroundColor.id, "statusBarItem.errorBackground");
  assert.match(f.tree.description, /does not answer/);
  assert.equal(f.errors.length, 1);
  assert.deepEqual(f.errors[0].items, ["Restart", "Show Log"]);
  await sleep(300);
  assert.equal(f.errors.length, 1, "no storm");
  assert.equal(n, 2);
});

test("crashed: three automatic restarts, then crashed with a single notification and no more starts", async () => {
  const f = fakeVscode({ runCommands: true });
  let n = 0;
  const base = withMode("crash-always");
  // The second one is slow to be gone; that is no start more.
  const spawn = (...a) => { if (++n === 2) process.env.FAKE_END_MS = "300"; try { return base.spawn(...a); } finally { delete process.env.FAKE_END_MS; } };
  start(f, { ...base, spawn });
  await until(() => f.contexts["codeArena.state"] === "crashed", 10000);
  assert.equal(n, 4);
  assert.equal(f.errors.length, 1);
  assert.match(f.errors[0].m, /stopped and could not be restarted automatically/);
  assert.deepEqual(f.errors[0].items, ["Restart", "Show Log"]);
  await sleep(400);
  assert.equal(n, 4);
  assert.equal(f.errors.length, 1);
  // Several status replays (the page asking again) never notify again.
  f.send({ t: "ready" });
  f.send({ t: "ready" });
  assert.equal(f.errors.length, 1);
});

test("the notification's Restart button runs the restart, and a later failure may notify again", async () => {
  const f = fakeVscode({ runCommands: true, errorAnswer: "Restart" });
  let n = 0;
  const base = withMode("crash-always");
  start(f, { ...base, spawn: (...a) => { n++; return base.spawn(...a); } });
  await until(() => f.errors.length === 2, 15000);
  assert.ok(n >= 5);
  assert.ok(f.executed.some(([id]) => id === "codeArena.restart"));
});

test("the notification's Show Log button shows the log", async () => {
  const f = fakeVscode({ runCommands: true, errorAnswer: "Show Log" });
  start(f, withMode("exit-early"));
  await until(() => f.errors.length === 1, 10000);
  await until(() => f.out.shown === true);
});

test("refused is final, shown in words, never notified, never retried", async () => {
  const f = fakeVscode();
  let n = 0;
  const base = withMode("refuse");
  start(f, { ...base, spawn: (...a) => { n++; return base.spawn(...a); } });
  await until(() => f.contexts["codeArena.state"] === "refused");
  await sleep(300);
  assert.equal(n, 1);
  assert.equal(f.errors.length, 0);
  assert.equal(f.bar.command, "codeArena.restart");
  assert.match(f.tree.description, /does not match/);
});

test("starting and reconnecting count as starting (the chat view stays)", async () => {
  const f = fakeVscode();
  let n = 0;
  const base = withMode("crash-always", { timing: { ...dying, backoff: () => 400 } });
  start(f, { ...base, spawn: (...a) => { n++; return base.spawn(...a); } });
  await until(() => f.posted.some((m) => m.state === "dropped"));
  assert.equal(f.contexts["codeArena.state"], "starting");
  assert.equal(f.contexts["codeArena.problem"], false);
});

test("the page's message buttons run only the commands on the list", async () => {
  const f = fakeVscode({ runCommands: true });
  start(f, deps({ timing: fast }));
  await until(() => f.contexts["codeArena.state"] === "ready");
  f.executed.length = 0;
  for (const id of ["showLog", "chooseProgram", "openFolder"]) f.send({ t: "command", id });
  assert.deepEqual(f.executed.map((x) => x[0]), ["codeArena.showLog", "codeArena.chooseProgram", "workbench.action.files.openFolder"]);
  f.executed.length = 0;
  for (const id of ["workbench.action.terminal.new", "__proto__", "toString", 5, undefined]) f.send({ t: "command", id });
  assert.deepEqual(f.executed, []);
  assert.ok(f.out.lines.some((l) => /unknown/.test(l)));
});

test("Choose the program writes codeArena.cliPath (global); cancelling writes nothing", async () => {
  const f = fakeVscode();
  start(f, deps({ timing: fast }));
  f.cfg.cliPath = "";
  await f.cmds["codeArena.chooseProgram"]();
  assert.deepEqual(f.updates, []);
  const g = fakeVscode({ picked: [{ fsPath: "/opt/ca/code-arena" }] });
  start(g, deps({ timing: fast }));
  await g.cmds["codeArena.chooseProgram"]();
  assert.deepEqual(g.updates, [["cliPath", "/opt/ca/code-arena", 1]]);
});

test("the install buttons: copy the command, a terminal with it typed and not run, the install page; nothing is downloaded", async () => {
  const f = fakeVscode({ remoteName: "wsl" });
  start(f, deps({ findProgram: () => null }));
  assert.equal(f.cmds["codeArena.downloadProgram"], undefined);
  await f.cmds["codeArena.copyInstallCommand"]();
  assert.deepEqual(f.clipboard, ["curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh"]);
  assert.equal(f.infos.length, 1);
  await f.cmds["codeArena.openInstallTerminal"]();
  assert.equal(f.terminals.length, 1);
  assert.deepEqual(f.terminals[0].sent, [["curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh", false]], "typed, Enter not sent");
  assert.equal(f.terminals[0].shown, true);
  assert.equal(f.terminals[0].o.shellPath, undefined);
  await f.cmds["codeArena.openInstallPage"]();
  assert.deepEqual(f.opened, ["https://github.com/Binchitects/code-arena#install"]);
  const w = fakeVscode();
  start(w, deps({ findProgram: () => null, platform: "win32" }));
  await w.cmds["codeArena.copyInstallCommand"]();
  await w.cmds["codeArena.openInstallTerminal"]();
  assert.deepEqual(w.clipboard, ["irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex"]);
  assert.equal(w.terminals[0].o.shellPath, "powershell.exe");
  assert.deepEqual(w.terminals[0].sent, [[w.clipboard[0], false]]);
});

test("Check again looks for the program again: once it is installed the chat starts", async () => {
  const f = fakeVscode({ runCommands: true });
  let there = null;
  start(f, deps({ timing: fast, findProgram: () => there }));
  assert.equal(f.contexts["codeArena.state"], "nocli");
  there = { path: "/home/ann/.code-arena/bin/code-arena" };
  await f.cmds["codeArena.checkAgain"]();
  await until(() => f.contexts["codeArena.state"] === "ready");
});

test("a rejected command, listener or notification never becomes an unhandled rejection", async () => {
  const seen = [];
  const on = (e) => seen.push(e);
  process.on("unhandledRejection", on);
  try {
    const f = fakeVscode({ runCommands: true });
    f.vs.window.showOpenDialog = async () => { throw new Error("dialog broke"); };
    f.vs.env.openExternal = async () => { throw new Error("no browser"); };
    f.vs.window.showErrorMessage = () => Promise.reject(new Error("no ui"));
    start(f, withMode("crash-always"));
    await until(() => f.contexts["codeArena.state"] === "crashed", 10000);
    await f.cmds["codeArena.chooseProgram"]();
    await f.cmds["codeArena.openInstallPage"]();
    await sleep(100);
    assert.deepEqual(seen, []);
    assert.ok(f.out.lines.some((l) => /dialog broke/.test(l)));
  } finally { process.off("unhandledRejection", on); }
});

test("no timer of ours is live after stop (fake clock)", async () => {
  const live2 = [];
  const clock = { now: () => Date.now(), setTimeout: (fn, ms) => { const h = { dead: false, ms }; h.t = setTimeout(() => { h.dead = true; fn(); }, ms); live2.push(h); return h; }, clearTimeout: (h) => { h.dead = true; clearTimeout(h.t); } };
  const f = fakeVscode();
  const e = realCreate(f.vs, ctxOf(f), deps({ clock }));
  f.resolve();
  await until(() => f.contexts["codeArena.state"] === "ready");
  await e.stop();
  assert.deepEqual(live2.filter((h) => !h.dead).map((h) => h.ms), []);
});

// ---- activation never throws ----
const everythingThrows = () => {
  const boom = () => { throw new Error("the host is broken\n    at secret (stack.js:1:1)"); };
  const handler = { get: (t, k) => (k === "then" ? undefined : new Proxy(boom, handler)), apply: boom, construct: boom };
  return new Proxy(boom, handler);
};

test("activateSafely: a host that throws on everything gives no exception, no rejection, and one message", async () => {
  const seen = [];
  const on = (e) => seen.push(e);
  process.on("unhandledRejection", on);
  try {
    const vs = everythingThrows();
    const ctx = { extensionUri: {}, extensionPath: "/e", subscriptions: [] };
    assert.doesNotThrow(() => assert.equal(activateSafely(vs, ctx, deps()), null));
    await sleep(50);
    assert.deepEqual(seen, []);
  } finally { process.off("unhandledRejection", on); }
});

test("activateSafely: a host that throws at createOutputChannel still gives no exception; the failure is logged where it can be and shown once", async () => {
  const f = fakeVscode();
  const order = [];
  const real = f.vs.window.createOutputChannel;
  let calls = 0;
  f.vs.window.createOutputChannel = (n) => { calls++; if (calls === 1) throw new Error("channel broke"); return real(n); };
  f.vs.window.showErrorMessage = async (m, ...items) => { order.push([m, items]); return "Reload Window"; };
  f.vs.commands.executeCommand = async (id, ...a) => { order.push(id); };
  const ctx = ctxOf(f);
  assert.equal(activateSafely(f.vs, ctx, deps()), null);
  await sleep(20);
  assert.ok(f.out.lines.some((l) => /could not start: channel broke/.test(l)), "logged to the Code Arena channel");
  assert.equal(order.filter((o) => Array.isArray(o)).length, 1);
  assert.match(order.find(Array.isArray)[0], /could not start \(channel broke\)/);
  assert.deepEqual(order.find(Array.isArray)[1], ["Reload Window", "Show Log"]);
  assert.ok(order.includes("workbench.action.reloadWindow"));
  assert.ok(order.includes("setContext"));
  // The fallback commands answer instead of "command not found".
  assert.equal(typeof f.cmds["codeArena.restart"], "function");
  assert.equal(typeof f.cmds["codeArena.showLog"], "function");
  await f.cmds["codeArena.restart"]();
});

test("activateSafely: whatever a single vscode function throws, activation does not throw", async () => {
  const names = [
    ["window", "createStatusBarItem"], ["window", "registerWebviewViewProvider"], ["window", "createTreeView"],
    ["commands", "registerCommand"], ["commands", "executeCommand"], ["workspace", "getConfiguration"],
    ["workspace", "onDidChangeConfiguration"], ["workspace", "onDidChangeWorkspaceFolders"], ["window", "showErrorMessage"],
  ];
  for (const [ns, fn] of names) {
    const f = fakeVscode();
    f.vs[ns][fn] = () => { throw new Error(`${fn} broke`); };
    assert.doesNotThrow(() => { const e = activateSafely(f.vs, ctxOf(f), deps({ timing: fast })); if (e) live.push(e); }, `${ns}.${fn}`);
  }
});

test("the real extension.js activate/deactivate never throw or reject with a broken vscode module", async () => {
  const Module = require("node:module");
  const orig = Module._load;
  const vs = everythingThrows();
  Module._load = function (req, ...r) { return req === "vscode" ? vs : orig.call(this, req, ...r); };
  const seen = [];
  const on = (e) => seen.push(e);
  process.on("unhandledRejection", on);
  try {
    delete require.cache[require.resolve("../out/extension.js")];
    const ext = require("../out/extension.js");
    assert.doesNotThrow(() => ext.activate({ extension: { id: "a.b" }, extensionUri: {}, extensionPath: "/e", subscriptions: [] }));
    await ext.deactivate();
    await sleep(30);
    assert.deepEqual(seen, []);
  } finally { Module._load = orig; process.off("unhandledRejection", on); delete require.cache[require.resolve("../out/extension.js")]; }
});

test("a webview that cannot be set up shows a themed message, not a blank view", async () => {
  const f = fakeVscode();
  start(f, deps({ timing: fast }));
  Object.defineProperty(f.webview, "html", { set() { throw new Error("html broke"); }, get() { return ""; }, configurable: true });
  assert.doesNotThrow(() => f.resolve());
  assert.ok(f.out.lines.some((l) => /showing the chat page failed: html broke/.test(l)));
});

test("missing page files: the message page names the problem", async () => {
  const f = fakeVscode();
  start(f, deps({ timing: fast, readFile: () => { throw new Error("ENOENT"); } }));
  assert.match(f.webview.html, /missing from this install/);
});
