import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type Answer,
  type Item,
  current,
  fromStored,
  lastAnswer,
  lastOfQuestion,
  lastOfTurn,
  rated,
  openAsks,
  request,
} from "./thread.ts";

const answers = (l: Item[]) => l.filter((x): x is Answer => x.kind === "assistant");

test("a note's turn is part of the answer of the question before it: its last step holds the rating", () => {
  const l: Item[] = [{ kind: "user", text: "hi", q: 1 }];
  current(l).text = "Hello.";
  l.push({ kind: "user", text: "(Code Arena) Goal (turn 2): x", note: true, within: 1 });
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
  // While the note's turn runs the session keeps it on the answer before: so does the page.
  rated(l, 1, { up: true }, true);
  assert.deepEqual([first.rating, goal.rating], [{ up: true }, undefined]);
  rated(l, 1, undefined);
  assert.deepEqual([first.rating, goal.rating], [undefined, undefined]);
});

test("a goal's start is a question of its own: its run and the answer before it hold a rating each", () => {
  const l: Item[] = [request("hi", 1)];
  current(l).text = "Hello.";
  rated(l, 1, { up: true });
  l.push(request("(Code Arena) Goal: x", 2, true));
  current(l).text = "A step.";
  l.push(request("(Code Arena) Goal (turn 2): x", null, true, 2));
  current(l).text = "Met.";
  const [first, step, met] = answers(l);
  assert.deepEqual([first.q, step.q, met.q], [1, 2, 2]);
  assert.deepEqual([lastOfQuestion(l, 1), lastOfQuestion(l, 3), lastOfQuestion(l, 5)], [true, false, true]);
  rated(l, 2, { up: false });
  assert.deepEqual([first.rating, step.rating, met.rating], [{ up: true }, undefined, { up: false }]);
  // Read again as the session numbers it.
  const again = fromStored([
    { role: "user", text: "hi", tools: [], q: 1, turn: 1 },
    { role: "assistant", text: "Hello.", tools: [], turn: 1, rating: { up: true } },
    { role: "user", text: "(Code Arena) Goal: x", tools: [], q: 2, note: true, turn: 2 },
    { role: "assistant", text: "A step.", tools: [], turn: 2 },
    { role: "user", text: "(Code Arena) Goal (turn 2): x", tools: [], note: true, within: 2, turn: 3 },
    { role: "assistant", text: "Met.", tools: [], turn: 3, rating: { up: false } },
  ]);
  assert.deepEqual(
    answers(again).map((a) => [a.q, a.rating?.up]),
    [
      [1, true],
      [2, undefined],
      [2, false],
    ],
  );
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
  // A session of a job's end only: its answer is the one before the first question.
  const job0 = fromStored([
    { role: "user", text: "(Code Arena: job 1 ended)", tools: [], note: true, within: 0, turn: 1 },
    { role: "assistant", text: "Seen.", tools: [], turn: 1 },
  ]);
  assert.equal(answers(job0)[0].q, 0);
});

test("the questions not answered yet are those a waiting call may stand behind, wherever they came", () => {
  const ask = (id: number, subject: string, answer?: string): Item => ({
    kind: "ask", id, tool: "run_shell", subject, title: "Run this command?", timeless: false, background: false, answer,
  });
  const l: Item[] = [{ kind: "user", text: "go", q: 1 }, ask(1, "ls", "yes"), ask(2, "rm x")];
  current(l).tools.push({ name: "run_shell", subject: "rm x", done: false, status: "waiting" });
  assert.deepEqual(openAsks(l), [["run_shell", "rm x"]]);
  (l[2] as Extract<Item, { kind: "ask" }>).answer = "no";
  assert.deepEqual(openAsks(l), []);
});
