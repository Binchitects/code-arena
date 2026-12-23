import assert from "node:assert/strict";
import { test } from "node:test";
import { PLAN_REPLIES, planReply } from "./replies.ts";

test("a plan carried on is said; one refused says why", () => {
  assert.deepEqual(planReply({ type: "plan_resume", text: "Carried on: \"Tidy\", 1 of 3 steps done." }), {
    kind: "notice",
    text: "Carried on: \"Tidy\", 1 of 3 steps done.",
  });
  assert.deepEqual(planReply({ type: "plan_resume", error: "This session has a plan of its own: /plan shows it." }), {
    kind: "error",
    text: "This session has a plan of its own: /plan shows it.",
  });
  assert.deepEqual(planReply({ type: "plan_left_dismiss", error: "Say which session's plan to set aside." }), {
    kind: "error",
    text: "Say which session's plan to set aside.",
  });
  assert.equal(planReply({ type: "plan_resume" }), undefined);
  assert.equal(planReply({ type: "plan_resume", text: "", error: 3 }), undefined);
});

test("the replies the page answers are those of the requests it sends", () => {
  assert.deepEqual([...PLAN_REPLIES], ["plan_resume", "plan_left_dismiss", "turn_continue"]);
});
