"use strict";
// What the editor itself shows of the session: what waits for the person, the findings of a review, the last edits.
const test = require("node:test");
const assert = require("node:assert/strict");
const { TurnState } = require("../out/turn-state.js");
const { TurnChanges } = require("../out/turn-changes.js");
const { Reviews, reviewOf } = require("../out/review.js");
const { AskActions } = require("../out/ask-actions.js");
const { barLook } = require("../out/ui-state.js");
const { realClock } = require("../out/host.js");
const { fakeVscode } = require("./fake-vscode.js");
const { fakeVscode: fakeHost, deps } = require("./fake-host-vscode.js");
const { createExtension: realCreate } = require("../out/controller.js");

const live = [];
const create = (...a) => { const e = realCreate(...a); live.push(e); return e; };
test.afterEach(async () => { await Promise.all(live.splice(0).map((e) => e.stop().catch(() => undefined))); });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 6000) => { const t = Date.now(); while (!f()) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(10); } };
const L = (o) => JSON.stringify({ to_face: 1, ...o });

test("what waits: asked, answered, stopped, two at once, said again, a job's; always none in the end", () => {
  const s = new TurnState();
  const on = (o) => s.apply(L(o));
  assert.equal(on({ type: "text", delta: '"type":"ask"' }), null);
  assert.deepEqual(on({ type: "turn_start" }), { asked: [] });
  assert.deepEqual(on({ type: "ask", id: 1, tool: "run_shell", subject: "rm -rf build\nand more", title: "Run?" }), { asked: ["rm -rf build and more"] });
  assert.deepEqual(on({ type: "question", id: 2, questions: [{ header: "Color", question: "Which?" }] }), { asked: ["Color"] });
  assert.equal(s.waiting, 2);
  assert.equal(on({ type: "ask", id: 1, subject: "rm -rf build", replay: true }), null, "said again to a page: not told again");
  on({ type: "answered", id: 1, answer: "yes" });
  on({ type: "question_closed", id: 2, skipped: true });
  assert.deepEqual([s.waiting, s.running], [0, true]);
  on({ type: "ask", id: 3, subject: "x" });
  on({ type: "turn_end", stopped: true });
  assert.deepEqual([s.waiting, s.running], [0, false], "a turn stopped takes its question along");
  on({ type: "ask", id: 4, subject: "x" });
  assert.equal(s.queues, false);
  on({ type: "status", running: true, while_working: "queue" });
  assert.deepEqual([s.waiting, s.queues], [1, true]);
  on({ type: "state", running: false });
  assert.equal(s.waiting, 0);
  const job = { id: "task:build", state: "waiting", ask: 7, question: "Allow it?", title: "build" };
  assert.deepEqual(on({ type: "jobs", items: [job, { id: "schedule:a/1", state: "waiting", ask: 1, question: "old" }, { id: "arena:1", state: "waiting" }] }), { asked: ["Allow it?"] });
  on({ type: "turn_end" });
  assert.equal(s.waiting, 1, "a job's question is not the turn's");
  on({ type: "jobs", items: [{ ...job, state: "running", ask: undefined }] });
  assert.equal(s.waiting, 0);
  on({ type: "ask", id: 1, subject: "x" });
  s.reset();
  assert.deepEqual([s.waiting, s.running], [0, false]);
  assert.deepEqual(on({ type: "ask", id: 1, subject: "another program's" }), { asked: ["another program's"] });
  assert.equal(s.apply('{"type":"ask"'), null);
});

test("the status bar: a wait shows with the default setting, never with never; work only with always", () => {
  const wait = barLook("ready", "", "problems", { running: true, waiting: 2 });
  assert.deepEqual([wait.visible, wait.text, wait.tint, wait.command], [true, "$(bell-dot) Code Arena: needs you", "warning", "codeArena.openChat"]);
  assert.match(wait.tooltip, /2 answers/);
  assert.equal(barLook("ready", "", "never", { running: true, waiting: 1 }).visible, false);
  assert.equal(barLook("ready", "", "problems", { running: true, waiting: 0 }).visible, false);
  assert.match(barLook("ready", "", "always", { running: true, waiting: 0 }).text, /spin/);
  assert.equal(barLook("crashed", "", "problems", { running: true, waiting: 1 }).tint, "error");
});

test("in the editor: the badge, the bar and one message while the chat is hidden, and none of them after", async () => {
  process.env.FAKE_VIEWS = "1";
  const f = fakeHost();
  try {
    create(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
    f.resolve();
    await until(() => f.posted.some((m) => m.t === "status" && m.state === "ready"));
  } finally { delete process.env.FAKE_VIEWS; }
  const say = async (...lines) => {
    const n = f.posted.length;
    const last = L(lines[lines.length - 1]);
    f.send({ t: "out", line: JSON.stringify({ type: "fake_say", lines }) });
    // These lines, not as many of any kind: the program sends others of its own (its start, a list).
    await until(() => f.posted.slice(n).some((m) => m.t === "in" && m.line === last));
  };
  f.view.visible = false;
  f.answers.info.push("Show");
  await say({ type: "turn_start" });
  const working = f.seen.progress.find((p) => p.o.location.viewId === "codeArena.chat");
  assert.ok(working && !working.done, "the view's own line while it works");
  await say({ type: "ask", id: 1, tool: "run_shell", subject: "make all" });
  assert.deepEqual(f.view.badge.value, 1);
  assert.equal(f.bar.visible, true);
  assert.match(f.bar.text, /needs you/);
  assert.deepEqual(f.infos.filter((m) => m.startsWith("Code Arena asks")), ["Code Arena asks: make all"]);
  await until(() => f.executed.some(([id]) => id === "codeArena.chat.focus"));
  assert.equal(working.done, true, "it waits, it does not work");
  // The page loads again: the state kept from before the turn does not take the sign down.
  f.send({ t: "ready" });
  assert.equal(f.view.badge.value, 1);
  await say({ type: "answered", id: 1, answer: "yes" }, { type: "turn_end", ok: true });
  assert.equal(f.view.badge, undefined);
  assert.equal(f.bar.visible, false);
  // In sight, the card says it.
  f.view.visible = true;
  await say({ type: "turn_start" }, { type: "ask", id: 2, subject: "ls" });
  assert.equal(f.infos.filter((m) => m.startsWith("Code Arena asks")).length, 1);
  assert.equal(f.view.badge.value, 1);
  // The program starts again while it waits.
  await f.cmds["codeArena.restart"]();
  assert.equal(f.view.badge, undefined);
});

test("the last answer's edits: each file with its first call; another session, another answer or a revert forgets", () => {
  const c = new TurnChanges();
  const end = (id, path) => c.apply(L({ type: "tool_end", id, name: "edit_file", ok: true, diff: { path, added: 1 } }));
  assert.equal(end("1", "a.ts"), true);
  assert.equal(end("2", "a.ts"), false);
  end("3", "b.ts");
  assert.equal(c.apply(L({ type: "tool_end", id: "4", name: "run_shell", ok: true })), false);
  assert.deepEqual(c.list(), [{ call: "1", path: "a.ts" }, { call: "3", path: "b.ts" }]);
  c.apply(L({ type: "diff_reverted", call: "2", path: "a.ts", ok: true }));
  c.apply(L({ type: "diff_reverted", call: "3", path: "b.ts", ok: true }));
  assert.deepEqual(c.list().map((x) => x.path), ["a.ts"]);
  c.apply(L({ type: "state", session: "s1" }));
  c.apply(L({ type: "turn_end" }));
  assert.equal(c.list().length, 1);
  assert.equal(c.apply(L({ type: "state", session: "s2" })), true);
  end("5", "c.ts");
  assert.equal(c.apply(L({ type: "turn_start" })), true);
  assert.equal(c.list().length, 0);
});

test("a change of several files gives each of them, and counts those whose text before is not to be had", () => {
  const c = new TurnChanges();
  const line = [["-", 1, 0, "a"]];
  c.apply(L({ type: "tool_end", id: "1", name: "edit_file", ok: true, diff: { path: "car.ts", added: 1 } }));
  const diffs = [{ path: "a.ts", lines: line }, { path: "auto.ts", from: "car.ts", lines: line }, { path: "new.ts", from: "old.ts", lines: line }, { path: ".env", named: true, lines: [["…", 0, 0, ""]] }, { path: "moved.ts", from: "was.ts", lines: [] }];
  c.apply(L({ type: "tool_end", id: "2", name: "code_change", ok: true, diffs, more_files: 260 }));
  assert.deepEqual(c.list(), [{ call: "2", path: "a.ts" }, { call: "2", path: "new.ts" }]);
  assert.equal(c.unlisted(), 262, "260 more, the one named only, and the one edited before it moved");
  c.apply(L({ type: "turn_start" }));
  assert.deepEqual([c.list(), c.unlisted()], [[], 0]);
});

test("an answer said again to a page that loads meanwhile keeps the text before its first edits", () => {
  const c = new TurnChanges();
  const end = (id, path) => c.apply(L({ type: "tool_end", id, ok: true, diff: { path }, replay: id === "2" }));
  c.apply(L({ type: "turn_start", at: 1 }));
  end("1", "a.ts");
  // The first edit is no longer in what the driver says again: a long answer's start is dropped.
  c.apply(L({ type: "turn_start", at: 1, replay: true }));
  end("2", "a.ts");
  assert.deepEqual(c.list(), [{ call: "1", path: "a.ts" }]);
  c.apply(L({ type: "turn_start", at: 2 }));
  assert.deepEqual(c.list(), []);
});

const finding = (index, path, more = {}) => ({ index, path, line: 3, severity: "error", title: `t${index}`, why: "because", fix: "do it", state: "open", ...more });
const review = (o) => ({ type: "review", run: 1, status: "done", focus: null, default_base: "main", branch: "work", findings: [], ...o });

function reviews({ how = "sent", ready = true } = {}) {
  const f = fakeVscode({ root: "/r" });
  const sent = [];
  const request = (o) => { sent.push(o); return how; };
  const ask = new AskActions(f.vs, { request, show() {}, running: () => false });
  const r = new Reviews(f.vs, { send: (o) => { sent.push(o); return true; }, request, ready: () => ready, show() {}, ask, clock: realClock });
  r.register();
  return { f, r, sent, on: (o) => r.onLine(L(o)) };
}

test("a review: the choices, its steps, its findings in the Problems list, and how many it found", async () => {
  const { f, r, sent, on } = reviews();
  r.setReady(true);
  assert.deepEqual(sent, [{ type: "review_get" }]);
  f.st.pick = (items) => items[1];
  const started = r.start();
  await sleep(1);
  on(review({ run: 0, status: "idle" }));
  await started;
  assert.deepEqual(f.st.picks[0].items.map((i) => i.label), ["Uncommitted changes", "This branch over main", "Security review"]);
  assert.deepEqual(sent.at(-1), { type: "review_start", base: "main" });
  on(review({ status: "running" }));
  on({ type: "review_step", run: 1, text: "reads a.ts" });
  assert.deepEqual(f.st.progress[0].said, ["reads a.ts"]);
  f.st.progress[0].cancel();
  assert.deepEqual(sent.at(-1), { type: "review_stop" });
  on(review({ findings: [finding(0, "src/a.ts", { end_line: 5 }), finding(1, "../out.ts"), finding(2, "src/a.ts", { severity: "info", why: "" }), finding(3, "b.ts", { state: "dismissed" })] }));
  await sleep(1);
  assert.equal(f.st.progress[0].done, true);
  assert.deepEqual([...f.st.found.keys()], ["/r/src/a.ts"], "a path out of the folder is dropped");
  const [a, b] = f.st.found.get("/r/src/a.ts");
  assert.deepEqual([a.range.start.line, a.range.end.line, a.severity, a.message, a.source, b.severity, b.message], [2, 4, 0, "t0\nbecause", "Code Arena review", 2, "t2"]);
  assert.deepEqual(f.st.infos, ["2 findings in the changes."]);

  const acts = f.st.actions[0].p.provideCodeActions(f.doc("/r/src/a.ts", ""), a.range, { diagnostics: [a, { ...a, source: "ts" }] });
  assert.deepEqual(acts.map((x) => [x.title, x.command.command, x.command.arguments]), [["Fix with Code Arena", "codeArena.fixFinding", [0]], ["Dismiss this finding", "codeArena.dismissFinding", [0]]]);
  r.dismiss(0);
  assert.deepEqual(sent.at(-1), { type: "review_finding", index: 0, state: "dismissed" });
  await r.fix(0);
  assert.equal(sent.at(-1).type, "send");
  assert.deepEqual(sent.at(-1).context, [{ path: "src/a.ts", start: 1, end: 15 }]);
  assert.match(sent.at(-1).text, /<finding>\nt0\nWhy: because\nSuggested: do it\n<\/finding>$/);
  const n = sent.length;
  r.dismiss(99);
  await r.fix("x");
  assert.equal(sent.length, n);
  on(review({ findings: [finding(0, "src/a.ts", { state: "dismissed" })] }));
  assert.equal(f.st.found.size, 0);
  assert.equal(f.st.infos.length, 1, "told once");
});

test("a review that fails, that cannot begin, that is stopped, held, or whose program is gone or older", async () => {
  for (const [last, said] of [[review({ status: "failed", error: "no model" }), 1], [review({ status: "stopped" }), 0]]) {
    const { f, r, on } = reviews();
    const errors = [];
    f.vs.window.showErrorMessage = async (m) => { errors.push(m); };
    f.st.pick = (i) => i[0];
    const p = r.start();
    await sleep(1);
    on(review({ run: 0, status: "idle" }));
    await p;
    on(last);
    assert.equal(errors.length, said);
    r.setReady(false);
    assert.equal(f.st.found.size, 0);
  }
  const old = reviews();
  const p = old.r.start();
  await sleep(1);
  const idle = review({ status: "idle", branch: "main" });
  delete idle.focus;
  old.on(idle);
  await p;
  assert.deepEqual(old.f.st.picks[0].items.map((i) => i.label), ["Uncommitted changes"], "no security review, no branch over itself");
  const off = reviews({ ready: false });
  await off.r.start();
  assert.equal(off.sent.length, 0);
  assert.equal(off.f.st.warnings.length, 1);
  assert.equal(reviewOf({}).findings.length, 0);
});

test("with no project chosen neither a question of the editor's nor a review is written to the program", async () => {
  process.env.FAKE_VIEWS = "1";
  process.env.FAKE_PROJECT = "held";
  const f = fakeHost();
  try {
    create(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
    f.resolve();
    await until(() => f.contexts["codeArena.projectHeld"] === true);
  } finally { delete process.env.FAKE_VIEWS; delete process.env.FAKE_PROJECT; }
  const doc = { uri: { ...f.vs.workspace.workspaceFolders[0].uri, scheme: "file" }, isDirty: false, lineCount: 3, getText: () => "" };
  doc.uri.fsPath += "/a.ts";
  f.vs.window.activeTextEditor = { document: doc, selection: new f.vs.Range(new f.vs.Position(0, 0), new f.vs.Position(1, 2)) };
  await f.cmds["codeArena.explain"]();
  assert.match(f.warnings.at(-1), /Choose an Arena project/);
  f.answers.quick.push((items) => items[0]);
  const n = f.warnings.length;
  await f.cmds["codeArena.reviewChanges"]();
  assert.equal(f.quick.length, 1);
  assert.equal(f.warnings.length, n + 1);
  await sleep(50);
  assert.ok(!f.posted.some((m) => m.t === "in" && /"echo"|project_needed/.test(m.line)), "nothing was written");
});
