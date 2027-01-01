import assert from "node:assert/strict";
import { test } from "node:test";
import { canCancel, canResume, cancelMessage, currentOf, jobOf, jobsOf, markOf, newMessage, progressLine, resumeMessage, stepMessage } from "./job.ts";

const said = {
  id: "j1",
  goal: "Make the parser stream",
  status: "blocked",
  plan: ".code-arena/plans/p.md",
  skills: ["debug", 3],
  session: "s1",
  note: "the run ended: max_turns",
  updatedAt: "2027-01-01T10:00:00Z",
  steps: [
    { number: 1, title: "Read", status: "done" },
    { number: 2, title: "Write", status: "odd" },
    { number: 3, title: "Remove", status: "blocked" },
  ],
};

test("a job is read with its steps, and what an odd line leaves out does no harm", () => {
  const j = jobOf(said)!;
  assert.deepEqual([j.id, j.status, j.skills, j.steps.map((s) => s.status)], ["j1", "blocked", ["debug"], ["done", "todo", "blocked"]]);
  assert.equal(progressLine(j), "1 of 3 steps done");
  assert.equal(jobOf({ id: "" }), null);
  assert.equal(jobOf(null), null);
  assert.equal(jobOf({ id: "x", status: "weird" })!.status, "planned");
  assert.match(progressLine(jobOf({ id: "x" })!), /No steps yet/);
  assert.deepEqual(jobsOf({ jobs: [said, { nope: 1 }] }).map((j) => j.id), ["j1"]);
  assert.deepEqual(jobsOf(null), []);
});

test("the job of a tasks line is the session's, and null is none", () => {
  assert.equal(currentOf({ type: "tasks", job: said })!.id, "j1");
  assert.equal(currentOf({ type: "tasks", job: null }), null);
});

test("a step edit names the step and sends only what changed", () => {
  const j = jobOf(said)!;
  assert.deepEqual(stepMessage(j, 2, { status: "doing" }), { type: "job_step", id: "j1", number: 2, status: "doing" });
  assert.deepEqual(stepMessage(j, 2, { title: "  Write   the reader ", status: "todo" }), { type: "job_step", id: "j1", number: 2, title: "Write the reader" });
  assert.equal(stepMessage(j, 2, { title: "Write" }), null);
  assert.equal(stepMessage(j, 2, { title: "   " }), null, "the words are not emptied");
  assert.equal(stepMessage(j, 9, { status: "done" }), null);
});

test("what a job may be asked: resumed unless it finished, cancelled unless it is over", () => {
  const j = jobOf(said)!;
  assert.ok(canResume(j) && canCancel(j));
  const over = jobOf({ ...said, status: "done", steps: [{ number: 1, title: "a", status: "done" }] })!;
  assert.ok(!canResume(over) && !canCancel(over));
  assert.ok(canResume({ ...over, steps: [{ number: 1, title: "a", status: "todo" }] }), "a step set back goes on");
  assert.deepEqual(resumeMessage(j), { type: "job_resume", id: "j1" });
  assert.deepEqual(cancelMessage(j, " no "), { type: "job_cancel", id: "j1", why: "no" });
  assert.deepEqual(cancelMessage(j), { type: "job_cancel", id: "j1" });
  assert.equal(newMessage("  "), null);
  assert.deepEqual(newMessage(" Do it "), { type: "job_new", goal: "Do it" });
  assert.deepEqual(["todo", "doing", "blocked", "done"].map((s) => markOf(s as never)), ["[ ]", "[/]", "[!]", "[x]"]);
});
