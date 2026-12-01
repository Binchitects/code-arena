import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type Tool,
  commandWords,
  commands,
  exitOf,
  groups,
  jobOf,
  lineOf,
  liveLine,
  modeOf,
  pinned,
  storedCalls,
  summary,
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
