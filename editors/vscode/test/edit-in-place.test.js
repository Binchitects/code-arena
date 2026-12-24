"use strict";
// Edit in place: which lines are asked about and with what around them, what is refused before anything is asked, what
// ends a request or a proposal, and that Accept is one edit of the file as it was, which it does not save.
const test = require("node:test");
const assert = require("node:assert/strict");
const { EditInPlace, PROPOSAL_SCHEME, nearestBefore, nearestAfter, differing } = require("../out/edit-in-place.js");
const { fakeVscode, Position, Range } = require("./fake-vscode.js");
const { fakeVscode: fakeHost, deps } = require("./fake-host-vscode.js");
const { createExtension } = require("../out/controller.js");

const FILE = "/work/proj/src/a.ts";
const sel = (l1, c1, l2, c2) => new Range(new Position(l1, c1), new Position(l2, c2));
/** Everything that waits on what is there already has gone on. */
const settle = () => new Promise((r) => setImmediate(r));

function setup({ text = "one\ntwo\nthree\nfour\n", at = sel(1, 1, 2, 2), words = "Shout.", how = "sent", ready = true, version = "2.10.0", dirty = true } = {}) {
  const f = fakeVscode();
  const s = { sent: [], shown: 0, how, ready };
  const doc = f.doc(FILE, text, { isDirty: dirty });
  f.st.textDocuments = [doc];
  const editor = { document: doc, selection: at, selections: [at] };
  f.st.activeTextEditor = editor;
  f.st.words = words;
  const group = { tabs: [{ input: { uri: doc.uri } }] };
  f.st.tabGroups.all = [group];
  f.st.onCommand = (id, original, modified) => { if (id === "vscode.diff") group.tabs = [...group.tabs, { input: { original, modified } }]; };
  const e = new EditInPlace(f.vs, {
    request: (o) => { if (s.how === "sent") s.sent.push(o); return s.how; }, send: (o) => { s.sent.push(o); return true; }, show: () => { s.shown++; }, ready: () => s.ready,
    version: () => version, updateHint: () => "Update it.", context: (k, v) => { f.st.contexts[k] = v; },
  });
  e.register();
  const proposal = () => group.tabs.map((t) => t.input.modified).find((u) => u?.scheme === PROPOSAL_SCHEME);
  /** The program's answer to what was asked last. */
  const answer = async (o, id = s.sent.filter((m) => m.type === "inline_edit").at(-1).id) => { e.onLine(JSON.stringify({ to_face: 1, type: "inline_edited", id, path: "src/a.ts", ...o })); await settle(); };
  /** Asks, and shows what the program proposes. */
  const proposed = async (to) => { const run = e.start(); await settle(); await answer({ text: to }); await run; };
  return { f, e, s, doc, editor, group, proposal, answer, proposed, right: () => f.st.providers[PROPOSAL_SCHEME].provideTextDocumentContent(proposal()) };
}

test("whole lines of the text in the editor are sent, with what is around them, and the proposal is the whole file", async () => {
  const { e, s, f, proposed, proposal, right, doc } = setup();
  await proposed("TWO\nTHREE\n");
  const [{ id, ...asked }] = s.sent;
  assert.match(id, /^code-\w+-1$/);
  assert.deepEqual(asked, { type: "inline_edit", path: "src/a.ts", language: "typescript", instruction: "Shout.", before: "one\n", text: "two\nthree\n", after: "four\n" });
  assert.match(f.st.boxes[0].prompt, /lines 2 to 3 of src\/a\.ts/);
  const [, left, , title, how] = f.st.executed.find(([c]) => c === "vscode.diff");
  assert.deepEqual([left.toString(), title, how.preview], [doc.uri.toString(), "src/a.ts (proposed edit)", false]);
  assert.ok(proposal().path.endsWith("/src/a.ts"), "its name tells its language");
  assert.equal(right(), "one\nTWO\nTHREE\nfour\n");
  assert.equal(f.st.contexts["codeArena.proposal"], true);
  assert.equal(f.st.progress[0].done, true);
  assert.equal(doc.text, "one\ntwo\nthree\nfour\n", "nothing is changed yet");
  await e.accept();
});

test("which lines: an end at a line's start leaves that line out, a cursor is its line, the last line may have no break", async () => {
  const text = async (at, body) => { const t = setup({ at, text: body }); void t.e.start(); await settle(); return t.s.sent[0].text; };
  assert.equal(await text(sel(0, 2, 2, 0)), "one\ntwo\n");
  assert.equal(await text(sel(2, 1, 2, 1)), "three\n");
  assert.equal(await text(sel(1, 0, 1, 0), "a\nlast"), "last");
  assert.equal(await text(sel(0, 0, 1, 1), "a\r\nb\r\nc\r\n"), "a\r\nb\r\n");
});

test("Accept is one edit of the lines that differ, which is not saved, and closes the compare", async () => {
  const { e, f, doc, proposed, proposal } = setup();
  await proposed("two\nTHREE\n");
  await Promise.all([e.accept(), e.accept()]);
  assert.equal(f.st.edits.length, 1);
  const [[{ range, text }]] = f.st.edits;
  assert.deepEqual([range.start.line, range.start.character, range.end.line, range.end.character, text], [2, 0, 3, 0, "THREE\n"]);
  assert.equal(doc.text, "one\ntwo\nTHREE\nfour\n");
  assert.deepEqual([doc.isDirty, f.st.saved], [true, undefined]);
  assert.equal(proposal(), undefined);
  assert.equal(f.st.contexts["codeArena.proposal"], false);
  assert.equal(f.st.shown[0].d, doc);
  assert.deepEqual(f.st.warnings, []);
  assert.deepEqual(f.st.infos, ["There is no proposed edit."], "the second press");
});

test("line ends of Windows, a last line without a break and lines taken away whole are put in as they are", async () => {
  for (const [text, at, to, want] of [
    ["a\r\nb\r\nc\r\n", sel(1, 0, 1, 0), "B\r\nB2\r\n", "a\r\nB\r\nB2\r\nc\r\n"],
    ["a\nb", sel(1, 0, 1, 1), "B\nC", "a\nB\nC"],
    ["a\nb\nc\n", sel(0, 0, 3, 0), "", ""],
    ["a\nb\nc\n", sel(1, 0, 1, 1), "", "a\nc\n"],
  ]) {
    const t = setup({ text, at });
    await t.proposed(to);
    assert.equal(t.right(), want);
    await t.e.accept();
    assert.equal(t.doc.text, want);
  }
});

test("what cannot be asked is refused with words, and nothing is sent", async () => {
  const no = async (o, re, change = () => undefined) => {
    const t = setup(o);
    change(t);
    await t.e.start();
    assert.deepEqual(t.s.sent, [], String(re));
    assert.match([...t.f.st.infos, ...t.f.st.warnings.map((w) => w.m)].join("\n"), re);
    assert.equal(t.f.st.boxes, undefined, "nor are the words asked for");
  };
  await no({ version: "2.9.4" }, /needs Code Arena 2\.10\.0 or newer, and 2\.9\.4 is installed\. Update it\./);
  await no({ ready: false }, /not running/);
  await no({}, /Open a file of the folder first/, (t) => { t.f.st.activeTextEditor = undefined; });
  await no({}, /Open a file of the folder first/, (t) => { t.editor.document = t.f.doc("/elsewhere/a.ts", "x"); });
  await no({}, /Open a file of the folder first/, (t) => { t.editor.document = t.f.doc(FILE, "x", { scheme: "git" }); });
  await no({}, /one selection/, (t) => { t.editor.selections = [t.editor.selection, sel(3, 0, 3, 0)]; });
  await no({ text: "x\n".repeat(401), at: sel(0, 0, 401, 0) }, /400 lines or 24,000 characters/);
  await no({ text: "x".repeat(24_001), at: sel(0, 0, 0, 0) }, /400 lines or 24,000 characters/);
  await no({ text: `a\n${"x".repeat(2 * 1024 * 1024)}`, at: sel(0, 0, 0, 0) }, /too big/);
});

test("as many lines and characters as the program takes are asked about, a character of two halves counted once", async () => {
  for (const [text, at] of [["x\n".repeat(400), sel(0, 0, 400, 0)], ["\u{1F600}".repeat(24_000), sel(0, 0, 0, 0)]]) {
    const t = setup({ text, at });
    void t.e.start();
    await settle();
    assert.equal(t.s.sent[0]?.text, text);
  }
});

test("no words, no question; with no project the request is held and its words are in the box again", async () => {
  const none = setup();
  none.f.st.words = undefined;
  await none.e.start();
  none.f.st.words = "  ";
  await none.e.start();
  assert.deepEqual(none.s.sent, []);
  const held = setup({ how: "held" });
  await held.e.start();
  assert.deepEqual([held.s.sent.length, held.f.st.progress.length, held.f.st.infos.length + held.f.st.warnings.length], [0, 0, 0], "who holds it says so");
  held.s.how = "sent";
  void held.e.start();
  await settle();
  assert.equal(held.f.st.boxes[1].value, "Shout.");
  assert.equal(held.s.sent.length, 1);
});

test("another's answer is not taken; cancelled, the program is told and a late answer opens nothing", async () => {
  const { e, s, f, answer, proposal } = setup();
  const run = e.start();
  await settle();
  const { id } = s.sent[0];
  await answer({ text: "X\n" }, "window-1");
  assert.equal(f.st.progress[0].done, false);
  f.st.progress[0].cancel();
  await run;
  assert.deepEqual(s.sent[1], { type: "inline_edit_stop", id });
  assert.equal(f.st.progress[0].done, true);
  await answer({ text: "X\n" }, id);
  assert.equal(proposal(), undefined);
  assert.deepEqual([f.st.infos, f.st.warnings], [[], []]);
});

test("a failure is said and can be tried again with the same words; the same text back is no proposal", async () => {
  const { e, s, f, answer, proposal } = setup();
  f.st.warnAnswer = "Try Again";
  const run = e.start();
  await settle();
  await answer({ error: "The model did not\nanswer." });
  assert.deepEqual(f.st.warnings, [{ m: "The model did not answer.", items: ["Try Again"] }]);
  assert.equal(f.st.boxes[1].value, "Shout.");
  assert.equal(s.sent.length, 2);
  assert.notEqual(s.sent[1].id, s.sent[0].id);
  await answer({ text: "two\nthree\n" });
  await run;
  assert.deepEqual(f.st.infos, ["The model changed nothing."]);
  assert.equal(proposal(), undefined);
});

test("one at a time: a second is refused while one is asked for and while one is proposed", async () => {
  const { e, s, f, answer } = setup();
  const run = e.start();
  await settle();
  await e.start();
  await answer({ text: "X\n" });
  await run;
  await e.start();
  assert.equal(s.sent.length, 1);
  assert.match(f.st.infos[0], /asked for already/);
  assert.match(f.st.infos[1], /open already/);
});

test("a change of the file ends what is asked and what is proposed; a save or a change of another file does not", async () => {
  const { e, s, f, ev = f.ev, doc, proposed, proposal } = setup();
  await proposed("X\n");
  ev.change.fire({ document: f.doc("/work/proj/src/b.ts", "other") });
  ev.change.fire({ document: doc });
  assert.ok(proposal(), "its text is as it was");
  doc.text = `mine ${doc.text}`;
  ev.change.fire({ document: doc });
  await settle();
  assert.equal(proposal(), undefined);
  assert.match(f.st.infos[0], /src\/a\.ts changed/);
  await e.accept();
  assert.equal(f.st.edits.length, 0);
  const run = e.start();
  await settle();
  doc.text += "more";
  ev.change.fire({ document: doc });
  await run;
  assert.equal(s.sent.at(-1).type, "inline_edit_stop");
});

test("a file changed while the words were written is not asked about", async () => {
  const { e, s, f, doc } = setup();
  f.st.words = () => { doc.text = `new\n${doc.text}`; return "Shout."; };
  await e.start();
  assert.deepEqual(s.sent, []);
  assert.match(f.st.warnings[0].m, /changed meanwhile/);
});

test("Accept looks at the text once more, and an edit the editor does not take changes nothing", async () => {
  const { e, f, doc, proposed, proposal } = setup();
  await proposed("X\n");
  doc.text = "other\n"; // not told of yet
  await e.accept();
  assert.equal(f.st.edits.length, 0);
  assert.match(f.st.warnings[0].m, /not as it was/);
  assert.equal(proposal(), undefined);
  const other = setup();
  await other.proposed("X\n");
  other.f.st.editRefused = true;
  await other.e.accept();
  assert.match(other.f.st.warnings[0].m, /did not take/);
});

test("Reject, closing the compare, closing the file and the program's end leave the file alone", async () => {
  for (const [how, ends] of [
    ["reject", (t) => t.e.reject()],
    ["the tab", (t) => t.f.st.tabGroups.close(t.group.tabs[1])],
    ["the program", (t) => t.e.setReady(false)],
  ]) {
    const t = setup();
    await t.proposed("X\n");
    t.f.ev.close.fire(t.doc); // its own tab gone, it is still a side of the compare
    t.f.ev.tabs.fire({ closed: [t.group.tabs[0]] });
    assert.ok(t.proposal(), how);
    await ends(t);
    await settle();
    assert.equal(t.proposal(), undefined, how);
    assert.equal(t.f.st.contexts["codeArena.proposal"], false, how);
    await t.e.accept();
    assert.equal(t.f.st.edits.length, 0, how);
  }
  const t = setup();
  const run = t.e.start();
  await settle();
  t.f.ev.close.fire(t.doc);
  await run;
  assert.equal(t.s.sent[1].type, "inline_edit_stop");
  assert.match(t.f.st.infos[0], /was closed/);
});

test("the proposal shown in two groups stays until the last of them is closed", async () => {
  const { e, f, group, proposed, proposal } = setup();
  await proposed("X\n");
  const shown = group.tabs[1];
  const second = { input: shown.input };
  f.st.tabGroups.all = [group, { tabs: [second] }];
  await f.st.tabGroups.close(shown);
  assert.equal(f.st.contexts["codeArena.proposal"], true);
  await f.st.tabGroups.close(second);
  assert.equal(proposal(), undefined);
  assert.equal(f.st.contexts["codeArena.proposal"], false);
  await e.accept();
  assert.equal(f.st.edits.length, 0);
});

test("other words for the same lines: the proposal stays until there are some, then another takes its place", async () => {
  const { e, s, f, answer, proposed, right } = setup();
  await proposed("X\n");
  f.st.words = undefined;
  await e.again();
  assert.equal(right(), "one\nX\nfour\n");
  f.st.words = "Whisper.";
  const run = e.again();
  await settle();
  assert.equal(f.st.boxes.at(-1).value, "Shout.");
  assert.deepEqual(s.sent.map((m) => [m.type, m.text]), [["inline_edit", "two\nthree\n"], ["inline_edit", "two\nthree\n"]]);
  await answer({ text: "y\n" });
  await run;
  assert.equal(right(), "one\ny\nfour\n");
});

test("what is around the lines is cut at a line, the nearest of it kept", () => {
  assert.equal(nearestBefore("aaaa\nbbbb\ncc\n", 7), "cc\n");
  assert.equal(nearestBefore("short\n", 9), "short\n");
  assert.equal(nearestAfter("aa\nbbbb\ncccc", 9), "aa\nbbbb\n");
  assert.equal(nearestAfter("aa", 9), "aa");
  assert.deepEqual([nearestBefore("abcdef", 3), nearestAfter("abcdef", 3)], ["def", "abc"], "a line longer than that is cut");
  assert.deepEqual(differing("a\nb\nc\n", "a\nX\nc\n"), { head: 2, tail: 2 });
  assert.deepEqual(differing("a\na\n", "a\n"), { head: 2, tail: 0 });
  assert.deepEqual(differing("a\nb", "a\nb\nc"), { head: 2, tail: 0 });
});

test("the project rule holds an edit in place as it holds a message, and sends nothing", async () => {
  process.env.FAKE_VIEWS = "1";
  process.env.FAKE_PROJECT = "held";
  const f = fakeHost();
  const ext = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
  try {
    const until = async (what, g) => { const t = Date.now(); while (!g()) { if (Date.now() - t > 20_000) throw new Error(`no ${what}`); await new Promise((r) => setTimeout(r, 10)); } };
    const root = f.vs.workspace.workspaceFolders[0].uri.fsPath;
    const doc = fakeVscode().doc(`${root}/a.ts`, "one\n");
    f.vs.window.activeTextEditor = { document: doc, selection: sel(0, 0, 0, 0), selections: [sel(0, 0, 0, 0)] };
    f.vs.workspace.textDocuments = [doc];
    await until("the held project", () => f.contexts["codeArena.projectHeld"] === true);
    f.answers.input.push("Shout.");
    await f.cmds["codeArena.editSelection"]();
    assert.ok(f.warnings.some((w) => /Choose an Arena project first/.test(w)), f.warnings.join());
    assert.equal(f.seen.progress.length, 0);
  } finally {
    delete process.env.FAKE_VIEWS;
    delete process.env.FAKE_PROJECT;
    await ext.stop();
  }
});
