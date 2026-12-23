import assert from "node:assert/strict";
import { test } from "node:test";
import { answerWatch, sameWatch, saysWatchCard, watchOf } from "./pr-watch.ts";

test("a watch is a line until there is a fix to ask about, and gone once it has ended", () => {
  assert.deepEqual(watchOf({ type: "pr_watch", id: 1, state: "waiting", text: "2 of 5 checks passed." }), { id: 1, line: "2 of 5 checks passed." });
  assert.deepEqual(watchOf({ id: 1, state: "later", text: "Something new." }), { id: 1, line: "Something new." }, "a state of a newer driver");
  const question = { id: 1, state: "question", text: "It waits.", proposal: { asks: "Push the fix to pull request #7?", facts: [{ name: "Branch", text: "feature" }] } };
  assert.deepEqual(watchOf(question)?.fix, { asks: "Push the fix to pull request #7?", facts: [{ name: "Branch", text: "feature" }] });
  assert.equal(watchOf({ ...question, proposal: null })?.fix?.asks, "Push the fix?", "a question without its parts is still asked");
  assert.ok(sameWatch(watchOf(question), watchOf(structuredClone(question))));
  for (const m of [undefined, null, {}, { id: 1, state: "ended", text: "x" }]) assert.equal(watchOf(m), undefined);
});

test("an answer names its watch, and the question in words is for faces without the card", () => {
  assert.deepEqual(answerWatch(3, false), { type: "pr_watch_answer", id: 3, yes: false });
  assert.ok(saysWatchCard({ card: "pr_watch" }) && !saysWatchCard({ card: "pr" }));
});
