import assert from "node:assert/strict";
import { test } from "node:test";
import type { Tool } from "../calls.ts";
import { stepOf } from "./steps.ts";

const call = (name: string, subject: string, more: Partial<Tool> = {}): Tool => ({ name, subject, done: true, ok: true, ...more });

test("a step tells what it is about apart from its words, and has the sign of what it does", () => {
  assert.deepEqual(stepOf(call("read_file", "src/basket.ts"), false), { sign: "go-to-file", state: "done", before: "Read", about: "src/basket.ts", after: "" });
  assert.deepEqual(stepOf(call("run_shell", "npm test", { ms: 1400 }), false), { sign: "terminal", state: "done", before: "Ran", about: "npm test", after: "· 1.4s" });
  assert.equal(stepOf(call("web_fetch", "example.org"), false).sign, "globe");
  assert.equal(stepOf(call("somebody_elses", "x"), false).sign, "tools");
});

test("one that did not do it says so by its sign and in words", () => {
  const bad = stepOf(call("run_shell", "npm test", { ok: false, status: "failed", text: "Exit code 1\n", ms: 8123 }), false);
  assert.deepEqual([bad.sign, bad.after], ["warning", "· exit 1 · 8.1s"]);
  const no = stepOf(call("run_shell", "rm -r build", { ok: false, status: "denied" }), false);
  assert.deepEqual([no.sign, no.before, no.after], ["circle-slash", "Run", "· Not allowed"]);
  assert.equal(stepOf(call("grep", "x", { done: false }), false).state, "interrupted");
});

test("a command of several lines, and a call about nothing, are said whole all the same", () => {
  assert.deepEqual(stepOf(call("run_shell", "\nls\npwd"), false), { sign: "terminal", state: "done", before: "Ran", about: "ls", after: "…" });
  assert.deepEqual(stepOf(call("list_dir", ""), false).before, "Listed");
});
