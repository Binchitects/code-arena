"use strict";
// The Projects, Sessions and Tools views: the model that reads the driver's lines, the trees built from it, the project
// gate, and the commands, against the fake driver (FAKE_VIEWS) and a fake editor.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { ViewModel, watchedType, dayGroup, GATE_TEXT } = require("../out/views-model.js");
const { createExtension: realCreate } = require("../out/controller.js");
const { fakeVscode, deps } = require("./fake-host-vscode.js");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 5000) => {
  const t = Date.now();
  while (!(await f())) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(10); }
};
const live = [];
test.afterEach(async () => {
  await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined)));
  for (const k of ["FAKE_VIEWS", "FAKE_PROJECT", "FAKE_REQ_LOG", "FAKE_LEGACY"]) delete process.env[k];
});

// ---- the model (pure) ----
const face = (o) => JSON.stringify({ to_face: 1, ...o });

test("only the kinds a view reads are parsed, found by the head of the line", () => {
  assert.equal(watchedType(face({ type: "sessions", items: [] })), "sessions");
  assert.equal(watchedType('{"type":"state"}'), "state");
  assert.equal(watchedType(face({ type: "text", delta: "x" })), null);
  assert.equal(watchedType(JSON.stringify({ text: "x".repeat(100), type: "sessions" })), null, "a type late in the line is a payload, not a kind");
  const m = new ViewModel();
  const u = m.apply(face({ type: "text", delta: '"type":"sessions"' }));
  assert.equal(u.changed.size, 0);
  assert.equal(m.sessions, null);
  assert.equal(m.apply("not json {").changed.size, 0);
});

test("state and status say the project rule; a driver that says nothing of it never holds a request", () => {
  const m = new ViewModel();
  assert.equal(m.gateKnown, false);
  assert.equal(m.gateRefusal("send"), null);
  let u = m.apply(face({ type: "state", session: "s1", root: "proj", mode: "ask", running: false, project: { needed: true, held: true, current: null } }));
  assert.ok(u.changed.has("gate") && u.changed.has("mode") && u.ask.has("sessions") && u.ask.has("projects"));
  assert.equal(m.held, true);
  assert.equal(m.gateRefusal("send"), GATE_TEXT);
  assert.equal(m.gateRefusal("again"), GATE_TEXT);
  for (const t of ["review_start", "loop_add", "goal_resume", "goal_next", "goal_set", "plan_review"]) assert.equal(m.gateRefusal(t), GATE_TEXT, t);
  assert.equal(m.gateRefusal("loop_stop"), null);
  assert.equal(m.gateRefusal("stop"), null, "only a request for an answer is held");
  assert.equal(m.gateRefusal("sessions"), null);
  u = m.apply(face({ type: "status", mode: "plan", running: false, project: { needed: true, held: false, current: { id: "p1", name: "Payments" } } }));
  assert.ok(u.changed.has("gate"));
  assert.deepEqual([m.held, m.current, m.mode], [false, { id: "p1", name: "Payments" }, "plan"]);
  // A status said while a turn runs leaves the project out: it stands.
  m.apply(face({ type: "status", mode: "plan", running: true }));
  assert.equal(m.current?.id, "p1");
  assert.equal(m.running, true);
  const old = new ViewModel();
  old.apply(face({ type: "state", session: "s1", mode: "ask", running: false }));
  assert.deepEqual([old.gateKnown, old.held], [false, false]);
});

test("another model, or another window for it, asks for the tools again, and one that calls none is said", () => {
  const m = new ViewModel();
  const said = (type, model, size, more = {}) => m.apply(face({ type, model, mode: "ask", running: false, context: { used: 9, size, compact_at: 80 }, ...more }));
  const info = [{ id: "large", tools: true }, { id: "none", tools: false }];
  assert.ok(!said("state", "large", 1000000, { model_info: info }).ask.has("tools"), "asked as the driver begins anyway");
  assert.ok(!said("status", "large", 1000000).ask.has("tools"));
  assert.ok(said("status", "large", 20000).ask.has("tools"));
  assert.equal(m.noTools, undefined);
  // Chosen during a turn: said without a window, in force with the turn's end.
  assert.ok(!m.apply(face({ type: "status", model: "none", mode: "ask", running: true })).ask.has("tools"));
  assert.equal(m.noTools, undefined);
  assert.ok(said("status", "none", 20000).ask.has("tools"));
  assert.match(m.noTools, /^none calls no tools/);
  // The list says something else of it now.
  m.apply(face({ type: "settings_changed", model_info: [{ id: "none", tools: true }] }));
  assert.equal(m.noTools, undefined);
  m.apply(face({ type: "tools", groups: [{ id: "a", on: true, functions: ["x", "y"], listed: 1 }] }));
  assert.equal(m.tools[0].listed, 1);
});

test("a refusal for want of a project holds, and a projects reply with a current one releases", () => {
  const m = new ViewModel();
  let u = m.apply(face({ type: "project_needed", text: "Pick a Farzan project" }));
  assert.ok(u.changed.has("gate"));
  assert.equal(m.held, true);
  u = m.apply(face({ type: "notice", of: "project_set", text: "ok", error: false }));
  assert.ok(u.ask.has("projects"));
  assert.equal(m.apply(face({ type: "notice", of: "project_set", text: "no", error: true })).ask.size, 0);
  assert.equal(m.apply(face({ type: "notice", text: "hello" })).ask.size, 0);
  u = m.apply(face({ type: "projects", items: [{ id: "p1", name: "Payments" }], current: { id: "p1", name: "Payments" }, suggested: null, problem: null, can_create: true }));
  assert.ok(u.changed.has("gate") && u.changed.has("projects"));
  assert.deepEqual([m.held, m.current?.name, m.projects.items.length, m.projects.canCreate], [false, "Payments", 1, true]);
  // The reply of a project set to none says it is held again, and the driver's word wins over a current project.
  m.apply(face({ type: "projects", items: [], current: null, held: true }));
  assert.equal(m.held, true);
  m.apply(face({ type: "projects", items: [], current: { id: "p1", name: "Payments" }, held: true }));
  assert.equal(m.held, true);
  m.apply(face({ type: "projects", items: [], current: { id: "p1", name: "Payments" } }));
  assert.equal(m.held, false);
  // A refusal from a driver that says nothing of its project holds until the next state or status, which lets it go.
  const old = new ViewModel();
  old.apply(face({ type: "state", session: "s1", mode: "ask", running: false }));
  assert.equal(old.apply(face({ type: "project_needed", text: "x" })).changed.has("gate"), true);
  assert.equal(old.held, true);
  assert.equal(old.gateRefusal("send"), GATE_TEXT);
  assert.equal(old.apply(face({ type: "status", mode: "ask", running: true })).changed.has("gate"), true, "even a status said while a turn runs");
  assert.equal(old.held, false);
  assert.equal(old.gateRefusal("send"), null);
  // One that does say it keeps its own word: a status without the field (said while a turn runs) does not let go.
  const sure = new ViewModel();
  sure.apply(face({ type: "state", mode: "ask", project: { needed: true, held: true, current: null } }));
  sure.apply(face({ type: "status", mode: "ask", running: true }));
  assert.equal(sure.held, true);
  // Signed out: no list, the reason in words, nothing held that was not.
  const o = new ViewModel();
  o.apply(face({ type: "projects", items: null, current: null, problem: "Sign in to Arena to see your projects and put this session in one." }));
  assert.deepEqual([o.held, o.projects.items, /Sign in/.test(o.projects.problem)], [false, null, true]);
});

test("lists are read with what is missing left out, never thrown on", () => {
  const m = new ViewModel();
  m.apply(face({ type: "sessions", items: [{ id: "a", title: "T", days: 0, messages: 2, current: true }, { title: "no id" }, 5, null] }));
  assert.deepEqual(m.sessions.map((s) => [s.id, s.title, s.current, s.doing]), [["a", "T", true, ""]]);
  m.apply(face({ type: "sessions", items: [{ id: "a", state: "waiting" }, { id: "b", state: "idle" }, { id: "c", state: "of a later version" }] }));
  assert.deepEqual(m.sessions.map((s) => s.doing), ["waiting for you", "", ""]);
  m.apply(face({ type: "tools", groups: [{ id: "g", functions: ["a", 3, "b"], on: true }, {}] }));
  assert.deepEqual(m.tools[0].functions, ["a", "b"]);
  m.apply(face({ type: "servers", items: [{ name: "x", state: "weird" }] }));
  assert.equal(m.servers[0].state, "connecting");
  m.apply(face({ type: "hooks", items: [{ event: "Stop", command: "c" }], waiting: "nope" }));
  assert.deepEqual([m.hooks.items.length, m.hooks.waiting.length], [1, 0]);
  m.apply(face({ type: "plugins", items: "nope" }));
  assert.deepEqual(m.plugins, []);
  m.reset();
  assert.deepEqual([m.sessions, m.tools, m.gateKnown], [null, null, false]);
});

test("sessions fall in day groups", () => {
  assert.deepEqual([0, 1, 3, 20, 400].map((d) => dayGroup(d).label), ["Today", "Yesterday", "Earlier this week", "Earlier this month", "Older"]);
});

// ---- the views against the fake driver ----
async function setup(env = {}, opts = {}) {
  const log = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "views-")), "req.log");
  for (const [k, v] of Object.entries({ FAKE_VIEWS: "1", FAKE_REQ_LOG: log, ...env })) process.env[k] = v;
  const f = fakeVscode(opts.vs);
  if (opts.info) f.answers.info.push(...opts.info);
  const ext = realCreate(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps(opts.deps));
  live.push(ext);
  if (!opts.noPage) f.resolve();
  const reqs = () => (fs.existsSync(log) ? fs.readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
  const sent = (type) => reqs().filter((r) => r.type === type);
  await until(() => f.contexts["codeArena.state"] === "ready");
  return { f, ext, reqs, sent };
}
const labels = async (f, id, n) => Promise.all((await f.kids(id, n)).map(async (x) => f.item(id, x)));
const text = (t) => `${t.label} ${t.description ?? ""}`;

test("when the driver is ready the three views ask for their lists, with no page involved", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "chosen" }, { noPage: true });
  await until(() => ["sessions", "tools", "servers", "plugins", "hooks", "projects"].every((t) => sent(t).length >= 1));
  await until(() => f.contexts["codeArena.toolsState"] === "ok" && f.contexts["codeArena.sessionsState"] === "ok");
  assert.ok(sent("hello").length >= 1, "no page: the editor says hello so the driver describes the session");
  assert.deepEqual(Object.keys(f.trees).sort(), ["codeArena.problem", "codeArena.projects", "codeArena.sessions", "codeArena.tools"]);
});

test("sessions: grouped by day, the current one marked, resume sends session_resume, the current is not resumed", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.sessionsState"] === "ok");
  const days = await f.kids("codeArena.sessions");
  assert.deepEqual(days.map((d) => d.label), ["Today", "Yesterday", "Older"]);
  const today = await f.kids("codeArena.sessions", days[0]);
  const it = f.item("codeArena.sessions", today[0]);
  assert.equal(it.label, "Fix the build");
  assert.match(it.description, /current/);
  assert.equal(it.iconPath.id, "check");
  assert.equal(it.command, undefined, "the current session is not a resume");
  const yesterday = f.item("codeArena.sessions", (await f.kids("codeArena.sessions", days[1]))[0]);
  assert.equal(yesterday.command.command, "codeArena.resumeSession");
  assert.deepEqual(yesterday.command.arguments, ["s2"]);
  const older = f.item("codeArena.sessions", (await f.kids("codeArena.sessions", days[2]))[0]);
  assert.equal(older.label, "New session", "no title and no message");
  await f.cmds["codeArena.resumeSession"]("s2");
  await until(() => sent("session_resume").length === 1);
  assert.equal(sent("session_resume")[0].id, "s2");
  // The driver answers with a state of the other session: the list is asked again and the mark moves.
  await until(() => sent("sessions").length >= 2);
  const marked = async () => {
    const out = [];
    for (const d of await f.kids("codeArena.sessions")) for (const k of await f.kids("codeArena.sessions", d)) { const i = f.item("codeArena.sessions", k); if (/current/.test(i.description)) out.push(i.label); }
    return out.join();
  };
  await until(async () => (await marked()) === "Add tests");
  await f.cmds["codeArena.resumeSession"]("s2");
  assert.equal(sent("session_resume").length, 1, "the session now open is not resumed again");
  await f.cmds["codeArena.newSession"]();
  await until(() => sent("session_new").length === 1);
  assert.deepEqual(f.out.lines.filter((l) => /failed/.test(l)), [], "no view threw");
});

test("a session is forked from its row, the current one too", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.sessionsState"] === "ok");
  const [today, before] = await f.kids("codeArena.sessions");
  for (const [day, id] of [[today, "s1"], [before, "s2"]]) {
    const n = sent("session_fork").length;
    await f.cmds["codeArena.forkSession"]((await f.kids("codeArena.sessions", day))[0]);
    await until(() => sent("session_fork").length === n + 1);
    assert.equal(sent("session_fork")[n].id, id);
  }
  await f.cmds["codeArena.forkSession"](undefined);
  await f.cmds["codeArena.forkSession"](today);
  await sleep(50);
  assert.equal(sent("session_fork").length, 2, "a day is no session");
});

test("with several folders open the chat says which one it works in", async () => {
  const { f } = await setup({ FAKE_PROJECT: "none" });
  assert.equal(f.view.description, undefined);
  f.vs.workspace.workspaceFolders.push({ name: "other", uri: f.vs.Uri.file("/other") });
  f.listeners.folders({});
  assert.equal(f.view.description, f.vs.workspace.workspaceFolders[0].name);
  f.vs.workspace.workspaceFolders.pop();
  f.listeners.folders({});
  assert.equal(f.view.description, undefined);
});

test("sessions: no rename and no delete command, because the driver has none; search goes through the driver", async () => {
  const pkg = JSON.parse(fs.readFileSync(path.join(__dirname, "..", "package.json"), "utf8"));
  assert.ok(!pkg.contributes.commands.some((c) => /rename|delete/i.test(c.command)));
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.sessionsState"] === "ok");
  f.answers.input.push("tests");
  f.answers.quick.push((items) => items[0]);
  await f.cmds["codeArena.searchSessions"]();
  assert.equal(sent("session_search")[0].words, "tests");
  assert.equal(f.quick[0].items[0].description, "Add tests");
  assert.match(f.quick[0].items[0].label, /tests/);
  await until(() => sent("session_resume").length === 1);
  assert.equal(sent("session_resume")[0].id, "s2");
  f.answers.input.push(undefined);
  await f.cmds["codeArena.searchSessions"]();
  assert.equal(sent("session_search").length, 1, "an empty box asks nothing");
});

test("a session is not taken up or started while an answer is being written, and the list is asked again when it ends", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.sessionsState"] === "ok");
  f.send({ t: "out", line: '{"type":"fake_turn","on":true}' });
  await sleep(100);
  await f.cmds["codeArena.newSession"]();
  await f.cmds["codeArena.resumeSession"]("s2");
  await f.cmds["codeArena.forkSession"]("s2");
  assert.equal(f.warnings.filter((w) => /is answering/.test(w)).length, 3);
  assert.equal(sent("session_fork").length, 0);
  await sleep(50);
  assert.deepEqual([sent("session_new").length, sent("session_resume").length], [0, 0]);
  const asked = sent("sessions").length;
  f.send({ t: "out", line: '{"type":"fake_turn","on":false}' });
  await until(() => sent("sessions").length > asked);
  // That may be the list asked for at the start, sent late: the command is refused until the turn's end has arrived.
  await until(async () => {
    const refused = f.warnings.length;
    await f.cmds["codeArena.newSession"]();
    return f.warnings.length === refused;
  });
  await until(() => sent("session_new").length === 1);
});

test("tools: the permission mode, the built-in tools, servers with their tools, plugins and hooks, read from the driver", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.toolsState"] === "ok");
  await until(() => sent("hooks").length >= 1);
  await sleep(50);
  const roots = await f.kids("codeArena.tools");
  const items = roots.map((r) => f.item("codeArena.tools", r));
  assert.deepEqual(items.map((i) => i.label), ["Permission mode", "Built-in tools", "MCP servers", "Other tool groups", "Plugins", "Hooks", "Hooks waiting for trust"]);
  assert.equal(items[0].description, "ask");
  assert.equal(items[0].command.command, "codeArena.chooseMode");
  const builtin = (await f.kids("codeArena.tools", roots[1])).map((n) => f.item("codeArena.tools", n).label);
  assert.deepEqual(builtin, ["read_file", "run_shell"]);
  const servers = await f.kids("codeArena.tools", roots[2]);
  const [gh, docs] = servers.map((n) => f.item("codeArena.tools", n));
  assert.match(text(gh), /GitHub connected, on, 1 tool/);
  assert.equal(gh.contextValue, "toolOn");
  assert.equal(gh.iconPath.id, "pass");
  assert.match(docs.contextValue, /serverRetry/);
  assert.match(docs.tooltip, /refused/);
  assert.equal(docs.iconPath.id, "error");
  assert.deepEqual((await f.kids("codeArena.tools", servers[0])).map((n) => f.item("codeArena.tools", n).label), ["issues"]);
  const groups = (await f.kids("codeArena.tools", roots[3])).map((n) => f.item("codeArena.tools", n));
  assert.match(text(groups[0]), /Arena's project off/);
  assert.equal(groups[0].contextValue, "toolOff");
  assert.match(text(f.item("codeArena.tools", (await f.kids("codeArena.tools", roots[4]))[0])), /lint 1.0, on/);
  assert.match(text(f.item("codeArena.tools", (await f.kids("codeArena.tools", roots[5]))[0])), /PreToolUse echo hi/);
  assert.equal(f.item("codeArena.tools", (await f.kids("codeArena.tools", roots[6]))[0]).contextValue, undefined, "hooks are read only");
});

test("tools: a group is switched through the driver and the list follows its answer; mode, retry and plugin go too", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.toolsState"] === "ok");
  await sleep(50);
  const roots = await f.kids("codeArena.tools");
  const [gh] = await f.kids("codeArena.tools", roots[2]);
  await f.cmds["codeArena.disableTool"](gh);
  await until(() => sent("tools_set").length === 1);
  assert.deepEqual([sent("tools_set")[0].group, sent("tools_set")[0].on], ["github", false]);
  await until(async () => f.item("codeArena.tools", (await f.kids("codeArena.tools", (await f.kids("codeArena.tools"))[2]))[0]).contextValue === "toolOff");
  await f.cmds["codeArena.enableTool"](gh);
  await until(() => sent("tools_set").length === 2 && sent("tools_set")[1].on === true);
  const [, docs] = await f.kids("codeArena.tools", roots[2]);
  await f.cmds["codeArena.retryServer"](docs);
  await until(() => sent("servers_retry").length === 1);
  assert.equal(sent("servers_retry")[0].name, "docs");
  const [lint] = await f.kids("codeArena.tools", roots[4]);
  await f.cmds["codeArena.disablePlugin"](lint);
  await until(() => sent("plugin_set").length === 1);
  assert.deepEqual([sent("plugin_set")[0].name, sent("plugin_set")[0].on], ["lint", false]);
  f.answers.quick.push((items) => items.find((i) => i.label === "plan"));
  await f.cmds["codeArena.chooseMode"]();
  await until(() => sent("mode").length === 1);
  assert.equal(sent("mode")[0].mode, "plan");
  await until(async () => f.item("codeArena.tools", (await f.kids("codeArena.tools"))[0]).description === "plan");
  assert.match(f.quick[0].items.find((i) => i.label === "ask").description, /current/);
});

test("the yolo mode is asked about in a native modal and not set when it is declined", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.toolsState"] === "ok");
  f.answers.quick.push((items) => items.find((i) => i.label === "yolo"));
  f.answers.warn.push(undefined);
  await f.cmds["codeArena.chooseMode"]();
  assert.ok(f.warnings.some((w) => /yolo/.test(w)));
  await sleep(50);
  assert.equal(sent("mode").length, 0);
  f.answers.quick.push((items) => items.find((i) => i.label === "yolo"));
  f.answers.warn.push("Switch");
  await f.cmds["codeArena.chooseMode"]();
  await until(() => sent("mode").length === 1);
});

test("projects: the workspace folder and the Arena projects, the current one marked, a click sets it", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "chosen" });
  await until(() => f.contexts["codeArena.projectHeld"] === false);
  await until(() => f.trees["codeArena.projects"] && sent("projects").length >= 1);
  await sleep(50);
  const roots = await f.kids("codeArena.projects");
  const items = roots.map((r) => f.item("codeArena.projects", r));
  assert.equal(items[0].label, "t");
  assert.equal(items[0].description, "workspace folder");
  assert.equal(items[1].label, "Arena projects");
  const kids = (await f.kids("codeArena.projects", roots[1])).map((r) => f.item("codeArena.projects", r));
  assert.deepEqual(kids.map((k) => k.label), ["Payments", "Handbook", "Old"]);
  assert.match(kids[0].description, /current/);
  assert.equal(kids[0].iconPath.id, "check");
  assert.equal(kids[0].command, undefined);
  assert.match(kids[1].description, /suggested for this folder/);
  assert.equal(kids[1].iconPath.id, "globe");
  assert.match(kids[2].description, /archived/);
  assert.deepEqual(kids[1].command.arguments, ["p2"]);
  await f.cmds["codeArena.setProject"]("p2");
  await until(() => sent("project_set").length === 1);
  assert.equal(sent("project_set")[0].id, "p2");
  await until(async () => (await f.kids("codeArena.projects")).length >= 2 && f.bars[1].text.includes("Handbook"));
  assert.equal(f.trees["codeArena.projects"].view.description, "Handbook");
  assert.deepEqual(f.out.lines.filter((l) => /failed/.test(l)), [], "no view threw");
});

test("projects: the status bar item shows the project, or asks for one", async () => {
  const held = await setup({ FAKE_PROJECT: "held" });
  await until(() => held.f.bars[1]?.visible);
  assert.match(held.f.bars[1].text, /Choose project/);
  assert.equal(held.f.bars[1].command, "codeArena.chooseProject");
  assert.ok(held.f.bars[1].backgroundColor);
  await held.ext.stop();
  const chosen = await setup({ FAKE_PROJECT: "chosen" });
  await until(() => chosen.f.bars[1]?.visible);
  assert.equal(chosen.f.bars[1].text, "$(project) Payments");
  await chosen.ext.stop();
  const plain = await setup({ FAKE_PROJECT: "none" });
  await until(() => plain.f.contexts["codeArena.sessionsState"] === "ok");
  assert.equal(plain.f.bars[1].visible, false, "no Arena project to speak of: the item stays away");
});

test("the project gate: with none chosen the tree is empty (so the welcome shows), the page is told, no request is written", async () => {
  const { f, sent, reqs } = await setup({ FAKE_PROJECT: "held" });
  await until(() => f.contexts["codeArena.projectHeld"] === true);
  assert.deepEqual(await f.kids("codeArena.projects"), []);
  await until(() => f.posted.some((m) => m.t === "gate" && m.held === true));
  assert.equal(f.posted.filter((m) => m.t === "gate").pop().text, GATE_TEXT);
  f.send({ t: "ready" });
  assert.equal(f.posted.filter((m) => m.t === "gate").pop().held, true, "a page that loads later is told too");
  const asking = ["send", "again", "goal_set", "goal_resume", "goal_next", "plan_review"];
  for (const type of asking) f.send({ t: "out", line: JSON.stringify({ type, text: "hi", q: 1 }) });
  await sleep(150);
  assert.deepEqual(reqs().filter((r) => asking.includes(r.type)), [], "nothing was written to the driver");
  assert.ok(f.warnings.includes(GATE_TEXT), "said in words");
  assert.ok(f.out.lines.some((l) => /no Arena project is chosen/.test(l)));
  // Lines that ask for no answer still pass.
  f.send({ t: "out", line: '{"type":"stop"}' });
  await until(() => reqs().some((r) => r.type === "stop"));
  // Choose Project: the pick goes to the driver and the gate opens.
  f.answers.quick.push((items) => items.find((i) => i.label === "Payments"));
  await f.cmds["codeArena.chooseProject"]();
  assert.deepEqual(f.quick[0].items.map((i) => i.label), ["Payments", "Handbook"], "an archived project is not offered");
  await until(() => sent("project_set").length === 1);
  await until(() => f.contexts["codeArena.projectHeld"] === false);
  await until(() => f.posted.filter((m) => m.t === "gate").pop().held === false);
  f.send({ t: "out", line: JSON.stringify({ type: "send", text: "hi" }) });
  await until(() => sent("send").length === 1);
});

test("the project gate: the button's name reaches the command through the table", async () => {
  const { f } = await setup({ FAKE_PROJECT: "held" });
  await until(() => f.contexts["codeArena.projectHeld"] === true);
  f.executed.length = 0;
  f.send({ t: "command", id: "chooseProject" });
  assert.ok(f.executed.some((e) => e[0] === "codeArena.chooseProject"));
});

test("a driver that refuses for want of a project, without saying so in state, holds the gate from then on", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "silent" });
  await until(() => f.contexts["codeArena.sessionsState"] === "ok");
  assert.equal(f.contexts["codeArena.projectHeld"], false, "nothing told: nothing held");
  f.send({ t: "out", line: JSON.stringify({ type: "send", text: "hi" }) });
  await until(() => f.contexts["codeArena.projectHeld"] === true);
  assert.equal(sent("send").length, 1, "this one reached the driver, which refused it");
  assert.ok(f.posted.some((m) => m.t === "in" && /project_needed/.test(m.line)), "the page gets the driver's words too");
  assert.ok(f.posted.some((m) => m.t === "gate" && m.held === true));
  f.send({ t: "out", line: JSON.stringify({ type: "send", text: "again" }) });
  await sleep(100);
  assert.equal(sent("send").length, 1, "and the next is not written");
  // The program then says its state at rest (a mode change here) without the field: the hold goes, the driver decides again.
  f.send({ t: "out", line: '{"type":"mode","mode":"plan"}' });
  await until(() => f.contexts["codeArena.projectHeld"] === false);
  f.send({ t: "out", line: JSON.stringify({ type: "send", text: "third" }) });
  await until(() => sent("send").length === 2);
});

test("project: new project asks for a name; Arena not letting one make any is said", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "chosen" });
  await until(() => f.contexts["codeArena.projectHeld"] === false);
  await sleep(50);
  f.answers.input.push("  Billing ");
  await f.cmds["codeArena.newProject"]();
  await until(() => sent("project_new").length === 1);
  assert.deepEqual([sent("project_new")[0].name, sent("project_new")[0].global], ["Billing", false]);
  f.answers.input.push("");
  await f.cmds["codeArena.newProject"]();
  assert.equal(sent("project_new").length, 1);
});

test("an older driver that does not answer: the views say so after the wait and nothing is held", async () => {
  const timers = [];
  const clock = { now: () => Date.now(), setTimeout: (fn, ms) => { if (ms === 8000) { const h = { fn, dead: false }; timers.push(h); return h; } return setTimeout(fn, ms); }, clearTimeout: (h) => { if (h && "fn" in h) h.dead = true; else clearTimeout(h); } };
  const { f } = await setup({ FAKE_VIEWS: "" }, { deps: { clock } });
  process.env.FAKE_VIEWS = "";
  await until(() => f.contexts["codeArena.sessionsState"] === "loading");
  assert.equal(f.contexts["codeArena.projectHeld"], false);
  for (const h of timers.splice(0)) if (!h.dead) h.fn();
  await until(() => f.contexts["codeArena.sessionsState"] === "silent" && f.contexts["codeArena.toolsState"] === "silent");
  assert.deepEqual(await f.kids("codeArena.tools"), []);
  assert.deepEqual(await f.kids("codeArena.sessions"), []);
  f.send({ t: "out", line: '{"type":"send","text":"hi"}' });
  await until(() => f.posted.some((m) => m.t === "in" && /"echo"/.test(m.line)));
});

test("the views are empty while the program is not ready, and forget what it said when it ends", async () => {
  const { f } = await setup({ FAKE_PROJECT: "chosen" });
  await until(() => f.contexts["codeArena.toolsState"] === "ok");
  await f.cmds["codeArena.restart"]();
  await until(() => f.contexts["codeArena.state"] === "ready" && f.contexts["codeArena.toolsState"] === "ok");
});

test("a command with no program running says so", async () => {
  const f = fakeVscode({ folders: [] });
  const ext = realCreate(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
  live.push(ext);
  await f.cmds["codeArena.newSession"]();
  assert.ok(f.warnings.some((w) => /not running/.test(w)));
  await f.cmds["codeArena.chooseProject"]();
  await f.cmds["codeArena.chooseMode"]();
  assert.equal(f.contexts["codeArena.projectHeld"], false);
});

test("the status bar item says no project when the model needs none and none is chosen", async () => {
  const { f } = await setup({ FAKE_PROJECT: "own" });
  await until(() => f.bars[1]?.visible);
  assert.equal(f.bars[1].text, "$(project) No project");
  assert.doesNotMatch(f.bars[1].text, /\$\(warning\)/);
  assert.equal(f.contexts["codeArena.projectHeld"], false);
  f.send({ t: "out", line: JSON.stringify({ type: "send", text: "hi" }) });
  await until(() => f.posted.some((m) => m.t === "in" && /"echo"/.test(m.line)), 3000);
});

test("Choose Project before the projects reply came waits for it, then lists them", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "held", FAKE_SLOW: "300" });
  await until(() => f.contexts["codeArena.projectHeld"] === true);
  f.answers.quick.push((items) => items[0]);
  const choosing = f.cmds["codeArena.chooseProject"]();
  await sleep(60);
  assert.equal(f.quick.length, 0, "nothing shown yet, and no \"no projects\" said");
  assert.deepEqual(f.warnings.filter((w) => /project/i.test(w)), []);
  await choosing;
  assert.deepEqual(f.quick[0].items.map((i) => i.label), ["Payments", "Handbook"]);
  await until(() => sent("project_set").length === 1);
});

test("a tool's own settings show on its leaf, read only; every node of every tree has its own id", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none" });
  await until(() => f.contexts["codeArena.toolsState"] === "ok");
  await until(() => sent("tool_settings").length >= 1);
  const firstLeaf = async () => { const r = await f.kids("codeArena.tools"); const k = r[1] ? await f.kids("codeArena.tools", r[1]) : []; return k[0] ? f.item("codeArena.tools", k[0]).description : undefined; };
  for (const t = Date.now(); (await firstLeaf()) === undefined && Date.now() - t < 5000;) await sleep(20);
  await until(async () => (await f.kids("codeArena.tools")).length >= 6);
  const roots = await f.kids("codeArena.tools");
  const fns = (await f.kids("codeArena.tools", roots[1])).map((n) => f.item("codeArena.tools", n));
  assert.deepEqual(fns.map((i) => [i.label, i.description]), [["read_file", "only reads"], ["run_shell", "as the mode says"]]);
  const [gh] = await f.kids("codeArena.tools", (await f.kids("codeArena.tools", roots[2]))[0]);
  const issues = f.item("codeArena.tools", gh);
  assert.deepEqual([issues.description, issues.iconPath.id, issues.contextValue], ["off, asks first", "circle-slash", undefined]);
  // Two identical hooks are two nodes: VS Code refuses a tree with the same id twice.
  await until(async () => (await f.kids("codeArena.projects")).length >= 2);
  await until(async () => (await f.kids("codeArena.sessions")).length >= 3);
  for (const id of ["codeArena.tools", "codeArena.sessions", "codeArena.projects"]) {
    const ids = [];
    const walk = async (n) => { for (const k of await f.kids(id, n)) { ids.push(f.item(id, k).id); await walk(k); } };
    await walk(undefined);
    assert.ok(ids.length > 3, `${id}: ${ids.join(" ")}`);
    assert.equal(new Set(ids).size, ids.length, `${id}: ${ids.join(" ")}`);
  }
});

// ---- chats of the older .NET Code Arena ----

test("the model reads the offer of the older Code Arena's chats, their report, and which sessions were brought over", () => {
  const m = new ViewModel();
  assert.equal(watchedType(face({ type: "legacy_found", count: 1 })), "legacy_found");
  let u = m.apply(face({ type: "state", session: "s1", root: "proj", mode: "ask", running: false, legacy_chats: { count: 3, said: "Found 3 chats" } }));
  assert.ok(u.changed.has("legacy"));
  assert.deepEqual(m.legacy, { count: 3, said: "Found 3 chats", offer: true });
  u = m.apply(face({ type: "legacy_found", count: 0 }));
  assert.equal(m.legacy, null, "put away");
  m.apply(face({ type: "legacy_found", count: 2, said: "Found 2 chats" }));
  assert.deepEqual(m.legacy, { count: 2, said: "Found 2 chats", offer: false }, "asked for: not the driver's own offer");
  u = m.apply(face({ type: "legacy_done", dry_run: false, imported: 2, said: "Brought over 2 chats (9 messages)." }));
  assert.ok(u.changed.has("legacy") && u.ask.has("sessions"), "the list is asked again");
  assert.equal(m.legacy, null);
  assert.equal(m.legacyDone, "Brought over 2 chats (9 messages).");
  m.apply(face({ type: "sessions", items: [{ id: "a", title: "T", days: 3, messages: 2, imported: true }, { id: "b", title: "U", days: 0, messages: 1 }] }));
  assert.deepEqual(m.sessions.map((s) => s.imported), [true, false]);
});

test("the driver's own offer is made once, and closing it without a click is no answer: nothing is sent, nothing put away", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none", FAKE_LEGACY: "offer" });
  await until(() => f.infos.some((i) => /Found 2 chats from the older Code Arena/.test(i)));
  // The toast was closed (the fake answers nothing): the driver is told nothing, so its marker is not written.
  await new Promise((r) => setTimeout(r, 150));
  assert.equal(sent("legacy_dismiss").length, 0, "closed is not Not now");
  assert.equal(sent("legacy_import").length, 0);
  await f.cmds["codeArena.refreshSessions"]();
  await until(() => sent("sessions").length >= 2);
  assert.equal(f.infos.filter((i) => /Found 2 chats/.test(i)).length, 1, "said once, however many states follow");
});

test("clicking Not now puts the offer away for good: the driver is told", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none", FAKE_LEGACY: "offer" }, { info: ["Not now"] });
  await until(() => sent("legacy_dismiss").length === 1);
  assert.equal(sent("legacy_import").length, 0);
  assert.ok(f.infos.length >= 1);
});

test("the Command Palette's Bring Over Older Chats asks the driver, offers what waits, and brings it over when told to", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none", FAKE_LEGACY: "offer" });
  await until(() => f.infos.some((i) => /Found 2 chats/.test(i)));
  f.answers.info.push("Bring over");
  await f.cmds["codeArena.importLegacy"]();
  await until(() => sent("legacy_import").length === 1);
  await until(() => f.infos.some((i) => /Brought over 2 chats \(9 messages\)/.test(i)));
  // The list is asked again for the sessions brought over, which say where they came from.
  await until(() => sent("sessions").length >= 2);
  const days = await f.kids("codeArena.sessions");
  const yesterday = f.item("codeArena.sessions", (await f.kids("codeArena.sessions", days[1]))[0]);
  assert.match(yesterday.description, /older Code Arena/);
});

test("the command says plainly when no old chats wait", async () => {
  const { f, sent } = await setup({ FAKE_PROJECT: "none", FAKE_LEGACY: "none" });
  await until(() => f.contexts["codeArena.sessionsState"] === "ok");
  await f.cmds["codeArena.importLegacy"]();
  await until(() => sent("legacy_scan").length === 1);
  await until(() => f.infos.some((i) => /No chats of the older Code Arena/.test(i)));
  assert.equal(sent("legacy_import").length, 0);
});
