import assert from "node:assert/strict";
import { test } from "node:test";
import { askOf, asks, choices, leavesRow, mark, more, moreLines, plain, riskLine, said, shownArguments, waits } from "./ask.ts";

test("a risky command says Laya's reading and offers no Always", () => {
  const a = askOf({
    type: "ask",
    id: 4,
    tool: "run_shell",
    subject: "[no time limit] rm -rf ../build",
    title: "Run this command?",
    arguments: { command: "rm -rf ../build" },
    always: null,
    risk: { destructive: 0.96, outside: 0.93, network: 0.03 },
    timeless: true,
    background: false,
  });
  assert.deepEqual([a.title, a.subject, a.tool], ["Run this command?", "rm -rf ../build", "run_shell"]);
  assert.equal(a.always, undefined);
  assert.equal(waits(a), "With no time limit");
  assert.ok(a.risk);
  assert.equal(riskLine(a.risk!), "Laya: destructive 96%, outside the workspace 93%, network 3%");
  assert.ok(asks(a.risk!));
});

test("an edit offers Always with what it spares, said as the session says it", () => {
  const a = askOf({
    type: "ask",
    id: 5,
    tool: "edit_file",
    subject: "a.rs",
    title: "Allow edit_file to change this file?",
    always: "Always for this session: no more questions about file edits.",
    risk: null,
  });
  assert.equal(a.always, "Always for this session: no more questions about file edits.");
  assert.deepEqual([a.risk, waits(a)], [undefined, undefined]);
  assert.equal(askOf({ always: "" }).always, undefined, "an empty sentence offers nothing");
  const bg = askOf({ tool: "run_shell", subject: "[in the background] npm run dev", background: true, timeless: true });
  assert.deepEqual([bg.subject, waits(bg), bg.title], ["npm run dev", "In the background", ""]);
  assert.equal(askOf({ timeless: "yes" }).timeless, false, "only true is true");
  assert.ok(!asks({ destructive: 0.59, outside: 0, network: 0.1 }));
  assert.equal(riskLine(askOf({ risk: { network: 0.6 } }).risk!), "Laya: destructive 0%, outside the workspace 0%, network 60%");
  assert.ok(asks(askOf({ risk: { network: 0.6 } }).risk!));
  assert.equal(askOf({ risk: "high" }).risk, undefined);
  assert.equal(said("always"), "Always allowed for this session:");
  assert.equal(said("mode"), "No longer asked: the mode now refuses it");
  assert.deepEqual(["yes", "always", "no", "gone"].map(mark), ["check", "check", "denied", "info"]);
});

test("a plain Allow leaves no row unless the call was read as risky; Always and Deny do", () => {
  const calm = { destructive: 0.59, outside: 0.1, network: 0 };
  const risky = { destructive: 0.96, outside: 0.93, network: 0.03 };
  assert.ok(!leavesRow("yes", undefined), "the call's own line says it ran");
  assert.ok(!leavesRow("yes", calm));
  assert.ok(leavesRow("yes", risky), "a risky call allowed stays on record");
  assert.equal(said("yes"), "Allowed");
  for (const risk of [undefined, calm, risky]) {
    for (const a of ["always", "no", "gone", "mode"]) assert.ok(leavesRow(a, risk), a);
    assert.ok(leavesRow(undefined, risk), "waiting: the whole card");
  }
  assert.deepEqual([said("always"), said("no"), said("gone")], ["Always allowed for this session:", "Denied", "No longer asked: the turn ended"]);
});

test("the question shows what the call was asked with that it does not say itself", () => {
  const ask = (subject: string, args: unknown) => askOf({ type: "ask", tool: "run_shell", subject, arguments: args });
  assert.equal(more(ask("[no time limit] make", { command: "make", no_time_limit: true })), undefined);
  assert.equal(more(ask("ls", { command: "ls" })), undefined);
  assert.equal(more(ask("ls", null)), undefined);
  assert.equal(more(ask("ls", undefined)), undefined);
  assert.deepEqual(more(ask("ls", { command: "ls", timeout: 5 })), { timeout: 5 });
  const edit = askOf({ tool: "edit_file", subject: "a.rs", arguments: { path: "a.rs", old_string: "a", new_string: "b" } });
  assert.deepEqual(more(edit), { old_string: "a", new_string: "b" });
  assert.deepEqual(more(ask("ls", ["x"])), ["x"], "not an object: shown whole");
});

test("arguments are listed short, shown as code long, and the rest as JSON", () => {
  const a = shownArguments({ path: "a.rs", replace_all: true, new_string: "a\nb", edits: [1], n: null });
  assert.deepEqual(a.short, [["path", "a.rs"], ["replace_all", "true"], ["n", "null"]]);
  assert.deepEqual(a.code, [["new_string", "a\nb"]]);
  assert.equal(a.rest, '{\n  "edits": [\n    1\n  ]\n}');
  assert.deepEqual(shownArguments("x".repeat(121)).code, [], "not an object: all of it JSON");
  assert.equal(shownArguments([1]).rest, "[\n  1\n]");
  assert.deepEqual(shownArguments({ long: "y".repeat(121) }).code, [["long", "y".repeat(121)]]);
  assert.deepEqual(shownArguments(undefined), { short: [], code: [], rest: undefined });
  assert.equal(plain("[in the background] npm run dev"), "npm run dev");
  assert.equal(plain("ls [no time limit] "), "ls [no time limit] ");
});

test("Always for this session is offered only where the session says what it would spare", () => {
  const offered = (always: unknown) => choices(askOf({ tool: "run_shell", subject: "ls", always })).map((c) => c[1]);
  assert.deepEqual(offered("Always for this session: no more questions about ls."), ["yes", "always", "no"]);
  assert.deepEqual(offered(null), ["yes", "no"]);
});

test("an edit with its change shows lines and none of the arguments they are made of", () => {
  const args = {
    path: "a.rs",
    tag: "k7fd",
    edits: [{ at: "4-5", first: "one", old_string: "one\ntwo\n", new_string: "one\n2\n" }],
    replace_all: true,
  };
  const change = [
    { at: "4-5", path: "a.rs", created: false, more: 0, lines: [[" ", 4, 4, "one"], ["-", 5, 0, "two"], ["+", 0, 5, "2"], [" ", 9, 9, "x"]] },
    { note: "Put after what the file has:", created: false, everywhere: true, more: 3, lines: [["+", 0, 0, "x"]] },
    { created: true, more: 0, lines: [] },
  ];
  const a = askOf({ type: "ask", tool: "edit_file", subject: "a.rs", arguments: args, change });
  assert.deepEqual(more(a), { replace_all: true });
  assert.deepEqual(a.change![0].heads, ["line 4-5"]);
  assert.deepEqual(a.change![0].lines.map((l) => l.op).join(""), " -+… ", "the jump in the numbers is shown");
  assert.deepEqual([a.change![0].numbered, a.change![1].numbered, a.change![1].more], [true, false, 3]);
  assert.deepEqual(a.change![1].heads, ["In every place that has this text:", "Put after what the file has:"]);
  assert.deepEqual(a.change![2].heads, ["New file:", "No line changes."]);
  // Of a change of several files: its name, and why its lines are not shown.
  const env = askOf({ tool: "code_change", change: [{ note: ".env\nNot shown.", lines: [["…", 0, 0, ""]], more: 0 }] });
  assert.deepEqual(env.change![0].heads, [".env", "Not shown."]);
  assert.deepEqual([moreLines(1), moreLines(2)], ["… 1 more changed line", "… 2 more changed lines"]);
});

test("without a change that can be read the arguments are shown as before", () => {
  const args = { path: "a.rs", edits: [{ old_string: "a", new_string: "b" }] };
  for (const change of [undefined, null, [], "x", [{}], [{ lines: ["x"] }], [{ lines: [] }, null]]) {
    const a = askOf({ type: "ask", tool: "edit_file", subject: "a.rs", arguments: args, change });
    assert.equal(a.change, undefined);
    assert.deepEqual(more(a), { edits: args.edits });
  }
});
