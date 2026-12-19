"use strict";
// The commands that open the page's feature panels, and the lines the panels send, against the fake driver and a fake editor.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { createExtension: realCreate } = require("../out/controller.js");
const { PANEL_COMMANDS, PanelOpener } = require("../out/panels.js");
const { fakeVscode, deps } = require("./fake-host-vscode.js");
const pkg = JSON.parse(fs.readFileSync(path.join(__dirname, "..", "package.json"), "utf8"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 5000) => {
  const t = Date.now();
  while (!f()) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(10); }
};
const live = [];
test.afterEach(async () => {
  await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined)));
  for (const k of ["FAKE_VIEWS", "FAKE_REQ_LOG"]) delete process.env[k];
});
async function setup() {
  const log = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "panels-")), "req.log");
  process.env.FAKE_VIEWS = "1";
  process.env.FAKE_REQ_LOG = log;
  const f = fakeVscode();
  const ext = realCreate(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
  live.push(ext);
  const reqs = () => (fs.existsSync(log) ? fs.readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
  return { f, ext, reqs, log };
}

test("each panel command is in the manifest with a title, a codicon, an activation event and an entry under the chat's More menu", () => {
  const ids = PANEL_COMMANDS.map((c) => `codeArena.${c.id}`);
  assert.deepEqual(ids, ["codeArena.openSettings", "codeArena.openSkills", "codeArena.openMemory", "codeArena.openHooks", "codeArena.openPlugins", "codeArena.openProviders", "codeArena.openMcpServers", "codeArena.openPermissions"]);
  for (const id of ids) {
    const c = pkg.contributes.commands.find((x) => x.command === id);
    assert.ok(c, id);
    assert.match(c.title, /^Open /);
    assert.ok(pkg.activationEvents.includes(`onCommand:${id}`), id);
    const m = pkg.contributes.menus["view/title"].find((x) => x.command === id);
    assert.ok(m, `${id} is in the view's menu`);
    assert.equal(m.when, "view == codeArena.chat");
    assert.ok(!m.group.startsWith("navigation"), `${id} stays under the native "…" menu`);
  }
  assert.deepEqual(new Set(PANEL_COMMANDS.map((c) => c.section)).size, 8);
});

test("a command brings the chat forward and tells the page its section", async () => {
  const { f } = await setup();
  f.resolve();
  f.send({ t: "ready" });
  await until(() => f.posted.some((m) => m.t === "status" && m.state === "ready"));
  f.posted.length = 0;
  await f.cmds["codeArena.openSkills"]();
  assert.ok(f.executed.some((e) => e[0] === "codeArena.chat.focus"));
  assert.deepEqual(f.posted.filter((m) => m.t === "panel"), [{ t: "panel", section: "skills" }]);
  await f.cmds["codeArena.openSettings"]();
  assert.deepEqual(f.posted.filter((m) => m.t === "panel").at(-1), { t: "panel", section: "settings" });
});

test("a command before the page has loaded is kept and told when the page says it is ready (the last one asked)", async () => {
  const { f } = await setup();
  await f.cmds["codeArena.openMemory"]();
  await f.cmds["codeArena.openHooks"]();
  f.resolve();
  assert.deepEqual(f.posted.filter((m) => m.t === "panel"), []);
  f.send({ t: "ready" });
  assert.deepEqual(f.posted.filter((m) => m.t === "panel"), [{ t: "panel", section: "hooks" }]);
  f.send({ t: "ready" });
  assert.equal(f.posted.filter((m) => m.t === "panel").length, 1, "told once");
});

test("the opener, alone: a page not ready waits, a ready one is told at once", () => {
  const seen = [];
  let ready = false;
  const o = new PanelOpener({ focus: () => seen.push("focus"), post: (m) => seen.push(m), pageReady: () => ready });
  o.open("servers");
  assert.deepEqual(seen, ["focus"]);
  o.flush();
  assert.deepEqual(seen.slice(1), [{ t: "panel", section: "servers" }]);
  ready = true;
  o.open("memory");
  assert.deepEqual(seen.at(-1), { t: "panel", section: "memory" });
  o.flush();
  assert.equal(seen.length, 4);
  assert.equal(PanelOpener.sectionOf("openPlugins"), "plugins");
  assert.equal(PanelOpener.sectionOf("restart"), undefined);
});

test("the panels' requests reach the driver as they are and their replies come back to the page", async () => {
  const { f, reqs } = await setup();
  f.resolve();
  f.send({ t: "ready" });
  await until(() => f.posted.some((m) => m.t === "status" && m.state === "ready"));
  f.send({ t: "out", line: '{"type":"hello"}' });
  await until(() => f.posted.some((m) => m.t === "in" && m.line.includes('"state"')));
  f.send({ t: "out", line: '{"type":"skills","key":"panel:skills"}' });
  f.send({ t: "out", line: '{"type":"settings_schema","key":"panel:settings"}' });
  await until(() => f.posted.some((m) => m.t === "in" && m.line.includes('"settings_schema"')));
  const back = f.posted.filter((m) => m.t === "in").map((m) => JSON.parse(m.line));
  assert.equal(back.find((m) => m.type === "skills").key, "panel:skills");
  assert.equal(back.find((m) => m.type === "skills").groups[0].skills[0].name, "tests");
  assert.equal(back.find((m) => m.type === "settings_schema").entries[0].key, "agent.mode");
  assert.ok(reqs().some((r) => r.type === "skills"));
});

test("a provider's key goes to the driver and is in no log of the extension", async () => {
  const { f, reqs } = await setup();
  f.resolve();
  f.send({ t: "ready" });
  await until(() => f.posted.some((m) => m.t === "status" && m.state === "ready"));
  f.send({ t: "out", line: '{"type":"hello"}' });
  await until(() => f.posted.some((m) => m.t === "in" && m.line.includes('"state"')));
  f.send({ t: "out", line: JSON.stringify({ type: "provider_add", key: "panel:providers", name: "groq", api_key: "sk-test-not-a-real-key" }) });
  await until(() => f.posted.some((m) => m.t === "in" && m.line.includes('"provider_added"')));
  assert.equal(reqs().find((r) => r.type === "provider_add").api_key, "sk-test-not-a-real-key");
  const reply = f.posted.filter((m) => m.t === "in").map((m) => m.line).join("\n");
  assert.ok(!reply.includes("sk-test"), "the reply never says the key");
  assert.ok(!f.out.lines.join("\n").includes("sk-test"), "the extension's log never has it");
  // Nor is it kept for a line the extension drops.
  f.send({ t: "out", line: '{"type":"provider_add","api_key":"sk-test-dropped"' });
  assert.ok(!f.out.lines.join("\n").includes("sk-test"));
});
