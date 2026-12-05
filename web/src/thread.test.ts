import assert from "node:assert/strict";
import { test } from "node:test";
import { type Answer, type Item, current, fromStored, lastAnswer, lastOfQuestion, lastOfTurn, rated } from "./thread.ts";

const answers = (l: Item[]) => l.filter((x): x is Answer => x.kind === "assistant");

test("a note's turn is part of the answer of the question before it: its last step holds the rating", () => {
  const l: Item[] = [{ kind: "user", text: "hi", q: 1 }];
  current(l).text = "Hello.";
  l.push({ kind: "user", text: "(Code Arena) Goal: x", note: true, within: 1 });
  current(l).text = "Working on it.";
  const [first, goal] = answers(l);
  assert.deepEqual([first.q, goal.q], [1, 1]);
  // The time under each turn's last answer; the thumbs under the question's last.
  assert.deepEqual([lastOfTurn(l, 1), lastOfTurn(l, 3)], [true, true]);
  assert.deepEqual([lastOfQuestion(l, 1), lastOfQuestion(l, 3)], [false, true]);
  assert.equal(lastAnswer(l), goal);
  first.rating = { up: true };
  rated(l, 1, { up: false });
  assert.deepEqual([first.rating, goal.rating], [undefined, { up: false }]);
  rated(l, 1, undefined);
  assert.equal(goal.rating, undefined);
});

test("a thread read again keeps each turn's own footer and rating, a note's turn apart from the answer before it", () => {
  const l = fromStored([
    { role: "user", text: "hi", tools: [], q: 1, turn: 1 },
    { role: "assistant", text: "Hello.", tools: [], turn: 1, usage: { ms: 40_000 }, rating: { up: true } },
    { role: "user", text: "(Code Arena: job 1 `make` ended.)", tools: [], note: true, within: 1, turn: 2 },
    { role: "user", text: "(Code Arena: a hook of the person's says: go on)", tools: [], note: true, within: 1, turn: 2 },
    { role: "assistant", text: "Built.", tools: [], turn: 2, usage: { ms: 3_000 } },
  ]);
  assert.deepEqual(
    l.map((x) => x.kind),
    ["user", "assistant", "user", "assistant"],
    "a note within a turn is the model's",
  );
  const [first, job] = answers(l);
  assert.deepEqual([first.usage?.ms, first.rating?.up, first.q], [40_000, true, 1]);
  assert.deepEqual([job.usage?.ms, job.rating, job.q], [3_000, undefined, 1]);
  // A session of a goal only: its answer is the one before the first question.
  const goal = fromStored([
    { role: "user", text: "(Code Arena) Goal: x", tools: [], note: true, within: 0, turn: 1 },
    { role: "assistant", text: "Done.", tools: [], turn: 1 },
  ]);
  assert.equal(answers(goal)[0].q, 0);
});
