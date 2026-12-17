"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { McpBroker } = require("../out/mcp.js");
const { HostCore } = require("../out/host.js");
const { createExtension: realCreate } = require("../out/controller.js");
// Whatever a test leaves running (a failed assertion skips its own stop) is ended after it, so a failure cannot hang the file.
const live = [];
const createExtension = (...a) => { const e = realCreate(...a); live.push(e); return e; };
test.afterEach(async () => { await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined))); });

const { nodeSpawn } = require("../out/node-host.js");
const P = require("../out/protocol.js");
const { fakeVscode } = require("./fake-vscode.js");

const FAKE = path.join(__dirname, "fake-driver.js");
const KEY = "sk-fakekey0000test";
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

const reply = (o) => JSON.stringify({ to_face: 1, ...o });
const ITEMS = { type: "editor_mcp", items: [{ id: "arena", label: "Arena tools", url: "https://a.test/mcp", scope: null }, { id: "coreIntel", label: "Core", url: "https://c.test/mcp", scope: "s1" }], reason: null };

// ---- protocol ----

test("hello says mcp only when asked; mcp lines are told apart by their type, with a to_face prefix", () => {
  assert.deepEqual(JSON.parse(P.helloLine("1.0.0")).can, ["context", "diff", "open"]);
  assert.deepEqual(JSON.parse(P.helloLine("1.0.0", true)).can, ["context", "diff", "open", "mcp"]);
  assert.ok(P.isMcpLine(reply({ type: "editor_mcp", items: [] })));
  assert.ok(P.isMcpLine(reply({ type: "editor_mcp_resolve", id: "arena", headers: {} })));
  assert.ok(P.isMcpLine('{"type":"editor_mcp_resolve","id":"x"}'));
  assert.ok(P.isMcpLine('{"id":"arena","type":"editor_mcp_resolve"}'), "type need not come first");
  assert.ok(!P.isMcpLine('{"id":"editor_mcp","type":"echo"}'));
  assert.ok(!P.isMcpLine(reply({ type: "echo", line: '{"type":"editor_mcp_resolve"}' })));
  assert.ok(!P.isMcpLine(reply({ type: "editor_mcp_other" })));
  assert.ok(!P.isMcpLine(reply({ type: "editor_state" })));
  assert.ok(P.isErrorLine(reply({ type: "error", message: "x" })));
});

// ---- broker ----

function broker(over = {}) {
  const clock = fakeClock();
  const sent = [];
  const logs = [];
  const b = new McpBroker((o) => { sent.push(o); return over.send ? over.send(o) : true; }, clock, (t) => logs.push(t));
  return { b, clock, sent, logs };
}

test("broker: waits for ready, asks once, caches until the next ready, reads the items", async () => {
  const { b, sent } = broker();
  const p = b.items();
  assert.equal(sent.length, 0, "not ready: nothing sent");
  b.setReady(true);
  assert.deepEqual(sent, [{ type: "editor_mcp" }]);
  b.onLine(reply(ITEMS));
  const items = await p;
  assert.deepEqual(items.map((i) => [i.id, i.label, i.url, i.scope]), [["arena", "Arena tools", "https://a.test/mcp", null], ["coreIntel", "Core", "https://c.test/mcp", "s1"]]);
  assert.equal(await b.items(), items, "cached");
  assert.equal(sent.length, 1);
  b.invalidate();
  const p2 = b.items();
  assert.equal(sent.length, 2);
  b.onLine(reply({ type: "editor_mcp", items: [], reason: "Not signed in" }));
  assert.deepEqual(await p2, []);
  b.setReady(false);
  b.setReady(true);
  void b.items();
  assert.equal(sent.length, 3, "a new ready asks again");
});

test("broker: 5 s to get a list (counting the wait for ready), 10 s for a key; a timeout is not cached", async () => {
  const { b, clock, sent } = broker();
  const p = b.items();
  p.catch(() => {});
  clock.tick(4999);
  b.setReady(true);
  clock.tick(1);
  await assert.rejects(p, /did not answer/);
  assert.equal(clock.pending(), 0);
  const q = b.items();
  assert.equal(sent.length, 2, "asks again after a timeout");
  b.onLine(reply(ITEMS));
  assert.equal((await q).length, 2);
  const r = b.resolve("arena");
  r.catch(() => {});
  clock.tick(9999);
  clock.tick(1);
  await assert.rejects(r, /did not answer/);
  assert.equal(clock.pending(), 0, "no timer left behind");
});

test("broker: resolve is matched by id, gives string headers only; an error line or a missing headers member refuses", async () => {
  const { b, sent, clock } = broker();
  b.setReady(true);
  const a = b.resolve("arena");
  const c = b.resolve("coreIntel");
  assert.deepEqual(sent, [{ type: "editor_mcp_resolve", id: "arena" }, { type: "editor_mcp_resolve", id: "coreIntel" }]);
  b.onLine(reply({ type: "editor_mcp_resolve", id: "coreIntel", headers: { Authorization: `Bearer ${KEY}`, "Core-Intel-Scope": "s1", n: 5 } }));
  b.onLine(reply({ type: "editor_mcp_resolve", id: "arena", headers: { Authorization: `Bearer ${KEY}` } }));
  assert.deepEqual(await c, { Authorization: `Bearer ${KEY}`, "Core-Intel-Scope": "s1" });
  assert.deepEqual(await a, { Authorization: `Bearer ${KEY}` });
  const e = b.resolve("arena");
  b.onError(reply({ type: "error", of: "editor_mcp_resolve", id: "arena", text: `No Arena key ${KEY}` }));
  await assert.rejects(e, (err) => /No Arena key/.test(err.message) && !err.message.includes(KEY));
  const g = b.resolve("arena");
  b.onLine(reply({ type: "editor_mcp_resolve", id: "arena" }));
  await assert.rejects(g, /no access/);
  b.onLine(reply({ type: "editor_mcp_resolve", id: "ghost", headers: {} }));
  b.onError(reply({ type: "error", message: "stray" }));
  b.onLine("not json");
  // an error of another request does not fail a pending resolve; one naming another id does not either
  const u = b.resolve("arena");
  let failed = false;
  u.catch(() => { failed = true; });
  b.onError(reply({ type: "error", of: "diff_get", id: "arena", text: "gone" }));
  b.onError(reply({ type: "error", text: "no of" }));
  b.onError(reply({ type: "error", of: "editor_mcp_resolve", id: "coreIntel", text: "other id" }));
  await Promise.resolve();
  assert.equal(failed, false, "unrelated errors leave it pending");
  b.onError(reply({ type: "error", of: "editor_mcp_resolve", text: "no id" }));
  await assert.rejects(u, /no id/);
  const k = b.resolve("coreIntel");
  const l = b.resolve("arena");
  b.onError(reply({ type: "error", of: "editor_mcp_resolve", id: "arena", text: "just arena" }));
  await assert.rejects(l, /just arena/);
  b.onLine(reply({ type: "editor_mcp_resolve", id: "coreIntel", headers: {} }));
  await k;
  assert.equal(clock.pending(), 0);
});

test("broker: losing ready fails what waits; a write that fails fails the ask", async () => {
  const x = broker();
  x.b.setReady(true);
  const p = x.b.resolve("arena");
  x.b.setReady(false);
  await assert.rejects(p, /not connected/);
  const y = broker({ send: () => false });
  y.b.setReady(true);
  await assert.rejects(y.b.items(), /not connected/);
  assert.equal(y.clock.pending(), 0);
});

// ---- host core ----

function child() {
  const c = { written: [], out: () => {}, write: (s) => c.written.push(s), end() {}, onStdout: (cb) => { c.out = cb; }, onStderr() {}, onExit() {}, onError() {}, kill() {} };
  return c;
}

test("host: an editor_mcp* reply goes to onMcpLine only, never onLine nor the log; the page cannot send those types", async () => {
  const c = child();
  const lines = [], mcp = [], logs = [];
  const h = new HostCore({
    cli: "x", cwd: "/", spawn: () => c, getVersion: async () => "1.2.3",
    onLine: (l) => lines.push(l), onMcpLine: (l) => mcp.push(l), onStatus() {}, log: (t) => logs.push(t), mcp: () => true, quitMs: 10,
  });
  h.start();
  await until(() => c.written.length === 1);
  assert.deepEqual(JSON.parse(c.written[0]).can, ["context", "diff", "open", "mcp"]);
  c.out('{"type":"remote_hello"}\n');
  const secret = reply({ type: "editor_mcp_resolve", id: "arena", headers: { Authorization: `Bearer ${KEY}` } });
  c.out(secret + "\n" + reply({ type: "editor_mcp", items: [] }) + "\n" + reply({ type: "notice", text: "hi" }) + "\n");
  assert.deepEqual(mcp, [secret, reply({ type: "editor_mcp", items: [] })]);
  assert.equal(lines.length, 1);
  assert.ok(!lines.join().includes(KEY) && !logs.join().includes(KEY));
  assert.match(h.fromPage('{"type":"editor_mcp_resolve","id":"arena"}'), /host's own/);
  assert.match(h.fromPage('{"type":"editor_mcp"}'), /host's own/);
  assert.match(h.fromPage('{"id":"arena","type":"editor_mcp_resolve"}'), /host's own/, "field order does not matter");
  assert.equal(h.fromPage('{"type":"editor_mcp"}', true), null, "the host's own send passes");
  assert.equal(c.written.length, 2);
  await h.quit();
});

test("host: without the setting the hello has no mcp", async () => {
  const c = child();
  const h = new HostCore({ cli: "x", cwd: "/", spawn: () => c, getVersion: async () => "1.2.3", onLine() {}, onStatus() {}, log() {}, quitMs: 10 });
  h.start();
  await until(() => c.written.length === 1);
  assert.deepEqual(JSON.parse(c.written[0]).can, ["context", "diff", "open"]);
  await h.quit();
});

// ---- the extension, a real (fake) driver, a fake vscode.lm ----

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "ca-mcp-"));
const mk = (f) => createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, {
  spawn: (cli, args, cwd) => nodeSpawn(process.execPath, [FAKE, ...args], cwd),
  getVersion: async () => "9.9.9",
  resolveCli: () => "/bundled/code-arena",
  readFile: () => "<html></html>",
  chmodExec: () => {},
  platform: "linux", arch: "x64",
});

async function session(opts = {}, env = {}) {
  const mlog = path.join(tmp, `m-${Math.random().toString(36).slice(2)}`);
  fs.writeFileSync(mlog, "");
  const f = fakeVscode({ root: tmp, ...opts });
  const posted = [], msgs = [];
  const webview = {
    options: null, html: "", cspSource: "cs:", asWebviewUri: (u) => ({ toString: () => "wv:" + u.fsPath }),
    postMessage: async (m) => { posted.push(m); return true; }, onDidReceiveMessage: (fn) => { msgs.push(fn); return { dispose() {} }; },
  };
  const all = { FAKE_MCP_LOG: mlog, ...env };
  const saved = {};
  for (const [k, v] of Object.entries(all)) { saved[k] = process.env[k]; process.env[k] = v; }
  const ext = mk(f);
  f.st.view.resolveWebviewView({ webview, visible: true, onDidDispose: () => ({}), onDidChangeVisibility: () => ({}) });
  await until(() => posted.some((m) => m.t === "status" && m.state === "ready"));
  const driverGot = () => fs.readFileSync(mlog, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
  const logText = () => f.vs.window.createOutputChannel().lines;
  return { f, ext, posted, msgs, driverGot, restore: () => { for (const k of Object.keys(all)) { if (saved[k] === undefined) delete process.env[k]; else process.env[k] = saved[k]; } } };
}

test("setting off (default): no provider, no request, hello without mcp", async () => {
  const s = await session();
  await sleep(200);
  assert.equal(s.f.st.mcp.length, 0);
  assert.deepEqual(s.driverGot(), []);
  await s.ext.stop();
  s.restore();
});

test("setting on: provider registered; definitions carry no headers; resolve gives the key to the definition only", async () => {
  const s = await session({ config: { registerMcpServers: true } });
  assert.equal(s.f.st.mcp.length, 1);
  assert.equal(s.f.st.mcp[0].id, "codeArena.farzan");
  const p = s.f.st.mcp[0].p;
  let changes = 0;
  p.onDidChangeMcpServerDefinitions(() => changes++);
  const defs = await p.provideMcpServerDefinitions({});
  assert.deepEqual(defs.map((d) => [d.label, d.uri.toString(), d.headers]), [["Arena tools", "https://arena.test/mcp", {}], ["Core Intel tools", "https://core.test/mcp", {}]]);
  assert.ok(!JSON.stringify(defs).includes(KEY));
  await p.provideMcpServerDefinitions({});
  assert.equal(s.driverGot().filter((m) => m.type === "editor_mcp").length, 1, "cached per ready");
  assert.deepEqual(s.driverGot()[0].can.includes("mcp"), true);
  const r = await p.resolveMcpServerDefinition(defs[1], {});
  assert.deepEqual(r.headers, { Authorization: `Bearer ${KEY}`, "Core-Intel-Scope": "scope-1" });
  assert.equal(r.label, "Core Intel tools");
  assert.equal(r.uri.toString(), "https://core.test/mcp");
  assert.deepEqual(defs[1].headers, {}, "the listed definition is not changed");
  await assert.rejects(p.resolveMcpServerDefinition(new s.f.vs.McpHttpServerDefinition("x", s.f.vs.Uri.parse("https://x.test/"), {}), {}), /refresh/);
  // the key reached neither the page nor the log
  assert.ok(!JSON.stringify(s.posted).includes(KEY), "the page never sees the key");
  assert.ok(!JSON.stringify(s.posted).includes("editor_mcp"));
  assert.ok(!s.f.vs.window.createOutputChannel().lines.join("\n").includes(KEY));
  // refresh command: fires the change event and asks again
  await s.f.st.cmds["codeArena.refreshMcpServers"]();
  assert.equal(changes, 1);
  await p.provideMcpServerDefinitions({});
  assert.equal(s.driverGot().filter((m) => m.type === "editor_mcp").length, 2);
  await s.ext.stop();
  assert.ok(s.f.st.mcp[0].disposed, "stop drops the registration");
  s.restore();
});

test("setting on: a refusal by the driver throws a short error without the key; not signed in gives an empty list", async () => {
  const s = await session({ config: { registerMcpServers: true } }, { FAKE_MCP: "off" });
  const p = s.f.st.mcp[0].p;
  assert.deepEqual(await p.provideMcpServerDefinitions({}), []);
  const def = new s.f.vs.McpHttpServerDefinition("A", s.f.vs.Uri.parse("https://arena.test/mcp"), {});
  // the id is learned from a list; with an empty one nothing is known
  await assert.rejects(p.resolveMcpServerDefinition(def, {}), /refresh/);
  await s.ext.stop();
  s.restore();
});

test("setting on: an error from the driver for a resolve is shown short, with no key", async () => {
  const s = await session({ config: { registerMcpServers: true } }, { FAKE_MCP: "nope" });
  const p = s.f.st.mcp[0].p;
  const defs = await p.provideMcpServerDefinitions({});
  assert.equal(defs.length, 1);
  await assert.rejects(p.resolveMcpServerDefinition(defs[0], {}), (e) => e.message === "No Arena key");
  assert.ok(!s.f.st.posted?.some?.((x) => /No Arena key/.test(JSON.stringify(x))) , "the consumed error is not relayed");
  await s.ext.stop();
  s.restore();
});

test("changing the setting registers or drops the provider and restarts with the new can", async () => {
  const s = await session();
  assert.equal(s.f.st.mcp.length, 0);
  s.f.st.config.registerMcpServers = true;
  s.f.ev.config.fire({ affectsConfiguration: (k) => k === "codeArena.registerMcpServers" });
  await until(() => s.f.st.mcp.length === 1);
  await sleep(200);
  const defs = await s.f.st.mcp[0].p.provideMcpServerDefinitions({});
  assert.equal(defs.length, 2);
  assert.ok(s.driverGot()[0].can.includes("mcp"));
  s.f.st.config.registerMcpServers = false;
  s.f.ev.config.fire({ affectsConfiguration: (k) => k === "codeArena.registerMcpServers" });
  await until(() => s.f.st.mcp[0].disposed);
  await s.ext.stop();
  s.restore();
});

test("a VS Code without the API: logged once, hello without mcp, nothing registered", async () => {
  const s = await session({ config: { registerMcpServers: true }, noMcp: true });
  await sleep(100);
  const lines = s.f.vs.window.createOutputChannel().lines;
  assert.equal(lines.filter((l) => /no MCP server provider API/.test(l)).length, 1);
  assert.equal(s.f.st.mcp.length, 0);
  assert.deepEqual(s.driverGot(), []);
  s.f.ev.config.fire({ affectsConfiguration: (k) => k === "codeArena.registerMcpServers" });
  await sleep(200);
  assert.equal(s.f.vs.window.createOutputChannel().lines.filter((l) => /no MCP server provider API/.test(l)).length, 1, "once");
  await s.ext.stop();
  s.restore();
});
