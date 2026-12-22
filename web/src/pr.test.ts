import assert from "node:assert/strict";
import { test } from "node:test";
import { asks, noMessage, prOf, samePr, saysCard, yesMessage } from "./pr.ts";

const question = {
  type: "pr", id: 2, state: "question",
  proposal: { kind: "merge request", draft: true, title: "feat: a", body: "Why.", facts: [{ name: "Remote", text: "origin, https://gitlab.com/o/r" }] },
};

test("a question holds what goes where and the text that may be changed", () => {
  const p = prOf(question);
  assert.ok(p?.at === "question");
  assert.equal(asks(p.proposal), "Open this draft merge request?");
  assert.deepEqual(p.proposal.facts, [{ name: "Remote", text: "origin, https://gitlab.com/o/r" }]);
  assert.equal(asks({ ...p.proposal, draft: false }), "Open this merge request?");
  assert.ok(samePr(p, prOf(structuredClone(question))), "said again, it is the same card");
  assert.ok(!samePr(p, prOf({ ...question, proposal: { ...question.proposal, title: "b" } })));
});

test("one that is over, or that this page does not know, has no card", () => {
  assert.deepEqual(prOf({ id: 1, state: "preparing" }), { id: 1, at: "preparing" });
  for (const m of [undefined, null, {}, { id: 1, state: "opened" }, { id: 1, state: "closed" }, { id: 1, state: "later" }]) assert.equal(prOf(m), undefined);
  assert.equal(prOf({ id: 1, state: "question" })?.at, "question", "a question without its parts is still asked");
});

test("a yes carries the words as they are now, and needs a title", () => {
  assert.deepEqual(yesMessage(2, " b ", "One.\nTwo."), { type: "pr_answer", id: 2, yes: true, title: "b", body: "One.\nTwo." });
  assert.equal(yesMessage(2, "  ", "x"), undefined);
  assert.deepEqual(noMessage(2), { type: "pr_answer", id: 2, yes: false });
});

test("the question in words is for faces without the card alone", () => {
  assert.ok(saysCard({ card: "pr" }));
  assert.ok(!saysCard({}));
});
