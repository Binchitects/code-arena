import assert from "node:assert/strict";
import { test } from "node:test";
import {
  comparable,
  noLines,
  severalOf,
  severalWords,
  type Tool,
  aloneCalls,
  askedFor,
  callOf,
  commandWords,
  commands,
  exitOf,
  groups,
  jobOf,
  jobState,
  lineOf,
  liveLine,
  modeOf,
  pinned,
  storedCalls,
  summary,
  turnCalls,
  turnHidden,
  turnSteps,
  wroteOf,
} from "./calls.ts";

const done = (name: string, subject: string, more: Partial<Tool> = {}): Tool => ({ name, subject, done: true, ok: true, ...more });

test("a line says its calls in the native window's words, in the order first done, with those that failed", () => {
  const calls = [
    done("run_shell", "cargo build"),
    done("read_file", "a.rs"),
    done("read_file", "b.rs"),
    done("run_shell", "cargo test", { ok: false, status: "failed", text: "Exit code 101\nfailed" }),
    done("edit_file", "src/cart.rs", { arguments: { path: "src/cart.rs" } }),
    done("grep", "total"),
    done("plan", "A plan"),
  ];
  assert.equal(summary(calls), "Ran 2 commands, read 2 files, edited cart.rs, searched 1 time, 1 other call · 1 failed");
  calls.push(done("run_shell", "rm -rf /", { ok: false, status: "denied" }), done("read_file", "c.rs", { ok: false, status: "skipped" }));
  assert.ok(summary(calls).endsWith(" · 1 failed · 1 not allowed · 1 interrupted"));
  calls.push(done("write_file", "x.rs"), done("write_file", "y.rs"));
  assert.ok(summary(calls).includes("edited 3 files"));
});

test("one call reads as its own line, and one that runs is said live", () => {
  assert.equal(lineOf(done("run_shell", "cargo test", { ms: 12_400 }), false), "Ran cargo test · 12.4s");
  const failed = done("run_shell", "cargo test", { ms: 12_400, ok: false, text: "Exit code 1\npanicked" });
  assert.equal(summary([failed]), "Ran cargo test · exit 1 · 12.4s");
  assert.equal(lineOf(done("run_shell", "make", { ok: false, status: "denied" }), false), "Run make · Not allowed");
  const running: Tool = { name: "run_shell", subject: "cargo test", done: false, began: 1000 };
  assert.equal(summary([running], true), "");
  assert.equal(liveLine([done("read_file", "a.rs"), running], true, 13_500), "Running cargo test · 12s");
  assert.equal(liveLine([running, { ...running }], true), "Running cargo test · 2 running");
  assert.equal(liveLine([running], false), undefined, "its turn ended: interrupted, nothing live");
  assert.equal(lineOf(running, false), "Run cargo test · Interrupted");
});

test("a call that waits is drawn by itself, never in the line, and failures are pinned", () => {
  const calls: Tool[] = [
    done("read_file", "a.rs"),
    done("run_shell", "make", { ok: false }),
    done("run_shell", "rm x", { ok: false, status: "denied" }),
    done("run_shell", "sleep 9", { ok: false, status: "skipped" }),
    { name: "run_shell", subject: "rm -rf build", done: false, status: "waiting" },
  ];
  assert.deepEqual(groups(calls, true), { line: [0, 1, 2, 3], alone: [4] });
  assert.deepEqual(pinned(calls, true), [1, 2]);
  // The turn ended: the call that waited was interrupted, one of the line.
  assert.deepEqual(groups(calls, false), { line: [0, 1, 2, 3, 4], alone: [] });
  assert.equal(modeOf("hidden"), "hidden");
  assert.equal(modeOf("folded"), "collapsed");
});

test("the exit code and the job are read as the shell tool writes them", () => {
  assert.equal(exitOf("Exit code 0\n(no output)"), 0);
  assert.equal(exitOf("Exit code 137: killed by SIGKILL\n"), 137);
  assert.equal(exitOf("Stopped after 600 s (its limit)."), undefined);
  assert.equal(exitOf("hello\nExit code 3"), undefined);
  assert.equal(jobOf("Job 4 runs with no time limit. You are told when it ends"), 4);
  assert.equal(jobOf("Job 12 runs in the background until stopped (stop_command with job 12)."), 12);
  assert.equal(jobOf("Job 3 ended already, with exit code 1."), 3);
  assert.equal(jobOf("Job 7 was stopped."), undefined);
});

test("a kept call has the words of who decided it, and one of an older session has none", () => {
  const call = (by?: unknown) => ({ id: "a", name: "grep", done: true, ok: true, by });
  const by = (v?: unknown) => storedCalls({ tool_calls: [call(v)] })[0].by;
  assert.equal(by({ word: "allow-rule", words: "your rule run_shell(npm test*)" }), "your rule run_shell(npm test*)");
  for (const none of [undefined, null, "mode", { word: "mode" }, { words: 3 }, { words: "" }]) assert.equal(by(none), undefined);
});

test("a kept step's calls are read from tool_calls, and by name from an older session", () => {
  const kept = {
    tools: ["run_shell", "read_file"],
    tool_calls: [
      { id: "a", name: "run_shell", subject: "cargo test", arguments: { command: "cargo test" }, done: true, ok: false, status: "failed", text: "Exit code 1\n", ms: 900 },
      { id: "b", name: "read_file", subject: "a.rs", done: false },
    ],
  };
  const calls = storedCalls(kept);
  assert.equal(calls[0].id, "a");
  assert.equal(summary([calls[0]]), "Ran cargo test · exit 1 · 900 ms");
  assert.equal(calls[1].status, "skipped", "not ended in a turn that ended: interrupted");
  assert.equal(storedCalls(kept, true)[1].done, false);
  assert.deepEqual(storedCalls({ tools: ["grep"] }), [{ name: "grep", subject: "", done: true, ok: true }]);
});

test("the Commands list is the thread's commands with their jobs, those running first, then the newest", () => {
  const turns: Tool[][] = [
    [done("run_shell", "cargo build", { text: "Exit code 0\nok", ms: 12_400 }), done("read_file", "a.rs")],
    [done("run_shell", "make", { text: "Job 2 runs with no time limit." })],
    [done("run_shell", "cargo test", { ok: false, text: "Exit code 101\n", ms: 900 })],
  ];
  const jobs = [
    { id: 1, command: "npm run dev", running: true, background: true },
    { id: 2, command: "make", running: false, exit: 2, background: false },
  ];
  const all = commands(turns, jobs, false);
  assert.deepEqual(
    all.map((c) => c.command),
    ["npm run dev", "cargo test", "make", "cargo build"],
  );
  assert.deepEqual(all.map(commandWords), ["running in the background", "exit code 101 · 900 ms", "exit code 2", "exit code 0 · 12.4s"]);
});

test("the line under a turn whose calls are hidden counts all its calls, its answers split by a question or not", () => {
  const answer = (n: number) => ({ kind: "assistant", tools: Array.from({ length: n }, () => done("read_file", "a.rs")) });
  const list = [{ kind: "user" }, answer(2), { kind: "ask" }, answer(3), { kind: "user" }, answer(1)];
  assert.equal(turnCalls(list, 3), 5);
  assert.equal(turnCalls(list, 1), 5);
  assert.equal(turnCalls(list, 5), 1);
  assert.equal(turnCalls([answer(0)], 0), 0);
  // Its Show opens every answer of that turn that made calls (one with no commands too), and none of another turn.
  const words = { kind: "assistant", tools: [] as Tool[] };
  const turn: { kind: string; tools?: Tool[]; open?: boolean }[] = [...list.slice(0, 4), words, ...list.slice(4)];
  assert.deepEqual(turnSteps(turn, 4), [1, 3]);
  assert.deepEqual(turnSteps(turn, 6), [6]);
  assert.deepEqual(turnSteps([answer(0)], 0), []);
  // Show offered, then shown (every such answer opened), then one line closed: offered again.
  assert.equal(turnHidden(turn, 4), true);
  for (const i of turnSteps(turn, 4)) turn[i].open = true;
  assert.equal(turnHidden(turn, 4), false);
  turn[3].open = false;
  assert.equal(turnHidden(turn, 4), true);
  assert.equal(turnHidden(turn, 6), true, "another turn's is its own");
});

test("a stopped job is said stopped, not failed", () => {
  const job = { id: 3, command: "make", running: false, background: false, exit: null, status: "stopped" };
  assert.equal(jobState(job), "interrupted");
  assert.equal(commandWords({ key: "job 3", command: "make", state: jobState(job), job }), "stopped");
  assert.equal(jobState({ ...job, status: "ended", exit: 2 }), "failed");
  assert.equal(jobState({ ...job, status: "ended", exit: 0 }), "done");
  assert.equal(jobState({ ...job, running: true, status: "running" }), "running");
});

test("a call's messages find the call they are about, and an id used again is a call of its own", () => {
  const waited = { id: "c1", name: "run_shell", subject: "rm x", done: false, status: "waiting" };
  const earlier: Tool[] = [waited];
  const now: Tool[] = [];
  assert.equal(callOf([earlier, now], { id: "c1" }, false), waited, "found where it waited, in an answer before");
  const ended = { ...done("run_shell", "ls"), id: "c2" };
  now.push(ended);
  assert.equal(callOf([earlier, now], { id: "c2" }, false), undefined, "a start of an id ended is a call of its own");
  // A gateway that numbers no call: `call_0` again in a later step, refused before it ran (its end alone is told).
  assert.equal(callOf([earlier, now], { id: "c2" }, true), undefined, "an end of an id ended is a call of its own");
  // No ids: the call that waited is the one that starts and ends.
  const plain: Tool = { name: "run_shell", subject: "make", done: false, status: "waiting" };
  assert.equal(callOf([[plain]], { name: "run_shell", subject: "make" }, false), plain);
  assert.equal(callOf([[plain]], { name: "run_shell", subject: "make test" }, false), undefined);
  // A call alike that runs already is not the one that starts: it is a second call.
  const runs: Tool = { name: "run_shell", subject: "make", done: false, status: "running" };
  assert.equal(callOf([[runs]], { name: "run_shell", subject: "make" }, false), undefined);
  assert.equal(callOf([[runs]], { name: "run_shell", subject: "make" }, true), runs, "its end ends it");
});

test("a call that waits has no row of its own while a question not answered stands for it", () => {
  const waits: Tool = { name: "run_shell", subject: "[no time limit] rm -rf build", done: false, status: "waiting" };
  const asked: [string, string][] = [["run_shell", "rm -rf build"]];
  assert.ok(askedFor(waits, true, asked), "the question's subject is past how the command waits");
  assert.ok(!askedFor(waits, true, []), "no question: the call says it waits itself");
  assert.ok(!askedFor(waits, true, [["run_shell", "rm -rf dist"]]), "another subject");
  assert.ok(!askedFor(waits, true, [["edit_file", "rm -rf build"]]), "another tool");
  assert.ok(!askedFor({ ...waits, status: "running" }, true, asked), "it runs: not waiting");
  assert.ok(!askedFor(waits, false, asked), "its turn ended: interrupted");
  assert.ok(!askedFor({ ...waits, name: "task", subject: "x" }, true, [["task", "x"]]), "a sub-agent's call keeps its line");
});

test("a call that waits has no row of its own while its question is in the thread", () => {
  const tool = (name: string, subject: string, status: string, done = false) => ({ name, subject, status, done });
  const tools = [tool("run_shell", "ls", "denied", true), tool("run_shell", "[no time limit] make", "waiting"), tool("edit_file", "a.rs", "waiting")];
  assert.deepEqual(aloneCalls(tools, true, () => [["run_shell", "make"]]), [tools[2]]);
  assert.deepEqual(aloneCalls(tools, true, () => []), [tools[1], tools[2]]);
});

test("a question to the person reads as what they said, not as how long they took", () => {
  const asked: Tool = { name: "ask_person", subject: "Which store?", done: true, ok: true, ms: 61_000, text: "The person answered.\nQ: Which store?\nA: SQLite" };
  assert.equal(summary([asked]), "Asked Which store? · SQLite");
  assert.equal(liveLine([{ ...asked, done: false }], true), "Asking Which store?");
});

test("the open files a call may have written are read again: all of them after a change that names none", () => {
  const open = ["a.rs", "src/b.rs"];
  assert.deepEqual(wroteOf("edit_file", "src/b.rs", true, open), ["src/b.rs"]);
  assert.deepEqual(wroteOf("notebook_edit", "a.rs", true, open), ["a.rs"]);
  assert.deepEqual(wroteOf("write_file", "new.rs", true, open), []);
  assert.deepEqual(wroteOf("code_change", "go → run", true, open), open);
  assert.deepEqual(wroteOf("code_change", "go → run", false, open), []);
  assert.deepEqual(wroteOf("read_file", "a.rs", true, open), []);
});

test("a change of several files says how many, their lines, and what is not counted", () => {
  const s = severalOf({ diffs: [{ path: "a", added: 2, removed: 1, lines: [["+", 0, 1, "x"]] }, { path: "b", from: "c", lines: [] }], more_files: 0 })!;
  assert.equal(severalWords(s), "2 files, +2 −1");
  assert.deepEqual(s.files.map(noLines), [undefined, "No line changes."]);
  const env = severalOf({ diffs: [{ path: ".env", named: true, lines: [["…", 0, 0, ""]] }], more_files: 260 })!;
  assert.equal(severalWords(env), "261 files, +0 −0 · 261 not counted");
  assert.match(noLines(env.files[0])!, /secrets/);
  for (const v of [null, {}, { diffs: [] }, { diffs: "x" }, { diffs: [null, { path: "" }] }]) assert.equal(severalOf(v), undefined);
});

test("a file of several is compared where its text before is kept, also when no line of it is listed", () => {
  const diffs = [
    { path: "a", added: 1, removed: 0, lines: [["+", 0, 1, "x"]] },
    // The files before it took all the lines that are listed: its own are only counted.
    { path: "late", added: 3, removed: 3, lines: [], more: 6 },
    { path: "moved", from: "was", lines: [] },
    { path: ".env", named: true, lines: [["…", 0, 0, ""]] },
  ];
  assert.deepEqual(severalOf({ diffs, more_files: 0 })!.files.map(comparable), [true, true, false, false]);
});
