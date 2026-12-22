import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type Answer,
  type Item,
  answerCame,
  askCame,
  current,
  fromStored,
  lastAnswer,
  lastOfQuestion,
  lastOfTurn,
  lateCame,
  rated,
  openAsks,
  request,
  showsRow,
} from "./thread.ts";
import { askedFor } from "./calls.ts";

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
  assert.ok(askedFor(answers(l)[0].tools[0], true, openAsks(l)), "the question stands for the call");
  (l[2] as Extract<Item, { kind: "ask" }>).answer = "no";
  assert.deepEqual(openAsks(l), []);
});

// As the native window's (crates/ca-native/src/agent/ask.rs): a question is tied to the call that waits on it as it
// comes, and its Deny leaves no row only where that call's line says it was not allowed.
test("a Deny leaves no row of its own where its call says it was not allowed; a sub-agent's question keeps it", () => {
  const l: Item[] = [{ kind: "user", text: "please run it", q: 1 }];
  const waits = (id: string, name: string, subject: string) =>
    current(l).tools.push({ id, name, subject, done: false, status: "waiting" });
  const asks = (id: number, tool: string, subject: string, risk?: object) =>
    askCame(l, { type: "ask", id, tool, subject, risk });
  const denied = (call: string) =>
    Object.assign(answers(l).flatMap((a) => a.tools).find((t) => t.id === call)!, { done: true, ok: false, status: "denied" });
  const row = (id: number, answer: string) => {
    answerCame(l, { id, answer });
    const q = l.find((x) => x.kind === "ask" && x.id === id);
    assert.ok(q?.kind === "ask");
    return showsRow(l, q);
  };
  waits("c1", "run_shell", "[no time limit] ls -la");
  asks(1, "run_shell", "[no time limit] ls -la");
  assert.ok(row(1, "no"), "the call has not ended: the question's row says it");
  denied("c1");
  assert.ok(!row(1, "no"), "its call's line says it was not allowed");
  for (const a of ["always", "gone", "mode"]) assert.ok(row(1, a), a);
  // The agent's own `make` is refused; a sub-agent asks to run the same, before that call ends and after it: no call
  // waits for its questions, so both refusals stay said.
  waits("c2", "run_shell", "make");
  asks(2, "run_shell", "make");
  asks(3, "run_shell", "make");
  denied("c2");
  asks(4, "run_shell", "make");
  assert.ok(!row(2, "no"), "the agent's own call says it");
  assert.ok(row(3, "no") && row(4, "no"), "a sub-agent's: the row stays");
  waits("c3", "run_shell", "rm -rf ..");
  asks(5, "run_shell", "rm -rf ..", { destructive: 0.96, outside: 0, network: 0 });
  denied("c3");
  assert.ok(row(5, "no"), "read as risky: Laya's reading of what was refused stays on record");
  waits("c4", "task", "look around");
  asks(6, "task", "look around");
  denied("c4");
  assert.ok(row(6, "no"), "a task call draws its own line, not 'Not allowed'");
});

test("a request read again shows the words as typed, not what the model read of them", () => {
  const kept = [
    { role: "user", text: "Use the skill audit: it runs as a sub-agent's task.", typed: "/audit input", q: 1, turn: 1, tools: [] },
    { role: "user", text: "hi", q: 2, turn: 2, tools: [] },
  ];
  assert.deepEqual(fromStored(kept), [{ kind: "user", text: "/audit input", q: 1 }, { kind: "user", text: "hi", q: 2 }]);
});

test("what waited for the answer's end is one question once its turn begins, and a card keeps its call's place", () => {
  const waits = (id: number | undefined, text: string): Item => ({ kind: "queued", text, id });
  const l: Item[] = [waits(4, "see"), waits(5, "see"), { kind: "ask", id: 1, call: [3, 0] } as unknown as Item];
  lateCame(l, { type: "user", text: "see", late: true, queued: [4] });
  assert.deepEqual(l.map((x) => (x.kind === "queued" ? x.id : (x as { call?: [number, number] }).call)), [5, [2, 0]]);
  // An older session numbers none: its words tell it, once.
  const old: Item[] = [waits(undefined, "see"), waits(undefined, "see"), waits(undefined, "else")];
  lateCame(old, { type: "user", text: "see", late: true });
  assert.deepEqual(old.map((x) => x.kind === "queued" && x.text), ["see", "else"]);
});
