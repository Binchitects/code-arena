import assert from "node:assert/strict";
import { test } from "node:test";
import { EVERY, actionOf, blankGoal, dayGroup, goalButtons, goalMessage, heldRequest, loopLine, loopMessage, sessionGroups, sessionState, sessionTitle } from "./panels.ts";

test("every view the driver opens has a place", () => {
  const a = (open: string, extra: object = {}, editor = false) => actionOf({ type: "ui_action", open, ...extra }, "me", editor);
  assert.deepEqual(a("tasks"), { go: "panel", id: "tasks" });
  assert.deepEqual(a("loops"), { go: "panel", id: "loops" });
  assert.deepEqual(a("backlog"), { go: "panel", id: "backlog" });
  assert.deepEqual(a("context"), { go: "context" });
  assert.deepEqual(a("goal", { text: "make it pass" }), { go: "panel", id: "goal", text: "make it pass" });
  assert.deepEqual(a("goal"), { go: "panel", id: "goal", text: "" });
  assert.deepEqual(a("sessions"), { go: "panel", id: "sessions" });
  assert.deepEqual(a("projects"), { go: "panel", id: "projects" });
});

test("in the editor, sessions and projects are the editor's own views", () => {
  assert.deepEqual(actionOf({ open: "sessions" }, "me", true), { go: "host", command: "showSessions" });
  assert.deepEqual(actionOf({ open: "projects" }, "me", true), { go: "host", command: "showProjects" });
  // The rest are the page's, there as elsewhere.
  assert.deepEqual(actionOf({ open: "tasks" }, "me", true), { go: "panel", id: "tasks" });
});

test("a view another face asked for is left to it; an unknown one is said, not dropped", () => {
  assert.deepEqual(actionOf({ open: "tasks", key: "other" }, "me", false), { go: "ignore" });
  assert.deepEqual(actionOf({ open: "tasks", key: "me" }, "me", false), { go: "panel", id: "tasks" });
  const n = actionOf({ open: "wizard" }, "me", false);
  assert.equal(n.go, "notice");
  assert.match((n as { text: string }).text, /wizard/);
  assert.equal(actionOf({}, "me", false).go, "notice");
  assert.equal(actionOf(null, "me", false).go, "notice");
});

test("the goal form makes goal_set, with a check and a budget when they are given", () => {
  const f = { ...blankGoal("  make the tests pass  "), check: "command" as const, checkText: " cargo test ", steps: "20", minutes: "30" };
  const r = goalMessage(f, 7);
  assert.ok(r.ok);
  assert.deepEqual(r.msg, {
    type: "goal_set",
    text: "make the tests pass",
    check: { kind: "command", text: "cargo test" },
    budget: { steps: 20, minutes: 30, tokens: null, until_met: false },
    id: 7,
  });
  const plain = goalMessage(blankGoal("x"), 1);
  assert.ok(plain.ok);
  assert.equal(plain.msg.check, null);
  assert.deepEqual(plain.msg.budget, { steps: null, minutes: null, tokens: null, until_met: false });
  const until = goalMessage({ ...blankGoal("x"), steps: "5", untilMet: true }, 1);
  assert.ok(until.ok);
  assert.deepEqual(until.msg.budget, { steps: null, minutes: null, tokens: null, until_met: true });
});

test("the goal form says what is wrong before it asks", () => {
  const bad = (f: ReturnType<typeof blankGoal>) => {
    const r = goalMessage(f, 1);
    assert.ok(!r.ok);
    return r.error;
  };
  assert.match(bad(blankGoal("  ")), /what the goal is/);
  assert.match(bad({ ...blankGoal("x"), check: "command" }), /command/);
  assert.match(bad({ ...blankGoal("x"), check: "condition" }), /condition/);
  assert.match(bad({ ...blankGoal("x"), steps: "0" }), /Steps/);
  assert.match(bad({ ...blankGoal("x"), steps: "1e3" }), /Steps/);
  assert.match(bad({ ...blankGoal("x"), minutes: "50000" }), /Minutes/);
  assert.match(bad(blankGoal("x".repeat(4001))), /4,000/);
});

test("a goal's buttons follow its status", () => {
  assert.deepEqual(goalButtons("working").map((b) => b.type), ["goal_pause", "goal_cancel"]);
  assert.deepEqual(goalButtons("paused").map((b) => b.type), ["goal_resume", "goal_cancel"]);
  assert.deepEqual(goalButtons("met"), []);
});

test("the loop form", () => {
  const ok = loopMessage("30m", " check the build ", true);
  assert.ok(ok.ok);
  assert.deepEqual(ok.msg, { type: "loop_add", every: "30m", prompt: "check the build", edits: true });
  assert.ok(!loopMessage("5s", "x", false).ok);
  assert.ok(!loopMessage("1h", "  ", false).ok);
  assert.ok(!loopMessage("1h", "x".repeat(4001), false).ok);
  assert.equal(EVERY.length, 5);
  assert.equal(loopLine({ runs: 1 }), "1 run");
  assert.equal(loopLine({ runs: 3, skipped: 1, last: "failed" }), "3 runs, 1 skipped, last failed");
});

test("sessions are grouped by the days since they were worked in", () => {
  assert.equal(dayGroup(0).label, "Today");
  assert.equal(dayGroup(1).label, "Yesterday");
  assert.equal(dayGroup(3).label, "Earlier this week");
  assert.equal(dayGroup(20).label, "Earlier this month");
  assert.equal(dayGroup(90).label, "Older");
  const g = sessionGroups([
    { id: "a", title: "old", days: 60, messages: 3 },
    { id: "b", title: "new", days: 0, messages: 1, current: true },
    { id: "c", title: "", days: 0, messages: 2 },
  ]);
  assert.deepEqual(g.map((x) => [x.label, x.items.map((i) => i.id)]), [["Today", ["b", "c"]], ["Older", ["a"]]]);
  assert.equal(sessionTitle({ id: "abcdefghij", title: "  " }), "Session abcdefgh");
  assert.equal(sessionTitle({ id: "x", title: "Fix it" }), "Fix it");
  // What each does is said only where it is worth saying; a driver from before says nothing.
  assert.deepEqual(["working", "waiting", "interrupted", "idle", undefined].map((state) => sessionState({ state })), ["working", "waiting for you", "interrupted", "", ""]);
});

test("while a project is held, every request that starts model work is held with the gate's words", () => {
  const held = { held: true, text: "Choose a project." };
  for (const t of ["send", "again", "goal_set", "goal_resume", "goal_next", "plan_review", "loop_add"]) assert.equal(heldRequest(t, held), "Choose a project.", t);
  for (const t of ["loop_stop", "goal_pause", "goal_cancel", "stop", "loops"]) assert.equal(heldRequest(t, held), null, t);
  assert.equal(heldRequest("loop_add", { held: false, text: "" }), null);
  assert.ok(heldRequest("loop_add", { held: true, text: "" }));
});
