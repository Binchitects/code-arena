import assert from "node:assert/strict";
import { test } from "node:test";
import { TURN_ENDED, answerMessage, blank, closedOf, closedRow, keyOf, mayTakeFocus, pick, questionsOf, saidIn, skipMessage, unanswered, write } from "./question.ts";
import { type Item, questionCame, questionClosed, questionsEnded } from "./thread.ts";

const asked = {
  type: "question",
  id: 7,
  questions: [
    { header: "Store", question: "Which store?", options: [{ label: "Postgres", description: "A server" }, { label: "SQLite" }], multi: false },
    { header: "Checks", question: "What should run?", options: [{ label: "Tests" }, { label: "Lint" }, { label: "Types" }], multi: true },
  ],
};
const [one, many] = questionsOf(asked) as [ReturnType<typeof questionsOf>[0], ReturnType<typeof questionsOf>[0]];

test("the questions are read as they were put, each in its place, and a message with none asks nothing", () => {
  assert.deepEqual(one, { header: "Store", question: "Which store?", options: [{ label: "Postgres", description: "A server" }, { label: "SQLite", description: undefined }], multi: false });
  assert.equal(many.multi, true);
  const bare = { header: "", question: "", options: [], multi: false };
  assert.deepEqual(questionsOf({ questions: [null, { question: "Why?", options: [{}, "x"] }] }), [bare, { ...bare, question: "Why?" }], "the answers go by the questions' order");
  assert.deepEqual(questionsOf({ questions: [null, 3, {}] }), []);
  assert.deepEqual(questionsOf({}), []);
});

test("one pick or the person's own words where one answer is wanted", () => {
  let a = blank([one])[0]!;
  a = pick(one, a, 1);
  assert.deepEqual(a, { picked: ["SQLite"], text: "" });
  assert.deepEqual(pick(one, a, 0).picked, ["Postgres"]);
  a = write(one, a, "whatever is there");
  assert.deepEqual(a, { picked: [], text: "whatever is there" });
  assert.deepEqual(pick(one, a, 0), { picked: ["Postgres"], text: "" });
  assert.deepEqual(write(one, pick(one, a, 0), " ").picked, ["Postgres"], "a space is no answer");
  assert.equal(pick(one, a, 3), a, "there is no fourth");
});

test("several picks, said in the options' order, with words beside them", () => {
  let a = blank([many])[0]!;
  for (const i of [2, 0, 1, 1]) a = pick(many, a, i);
  a = write(many, a, "and the docs");
  assert.deepEqual(a, { picked: ["Tests", "Types"], text: "and the docs" });
});

test("the message has one entry a question in order, and a skip none", () => {
  const all = [pick(one, { picked: [] }, 0), write(many, { picked: [] }, "  nothing  ")];
  assert.equal(unanswered(blank([one, many])), 0);
  assert.equal(unanswered([all[0]!, { picked: [], text: " " }]), 1);
  assert.equal(unanswered(all), -1);
  assert.deepEqual(answerMessage(7, all), { type: "question_answer", id: 7, answers: [{ picked: ["Postgres"] }, { picked: [], text: "nothing" }] });
  assert.deepEqual(skipMessage(7), { type: "question_answer", id: 7, skipped: true });
});

test("the row says what was chosen, that it was skipped, or why it is no longer asked", () => {
  const row = (m: Record<string, unknown>) => closedRow([one, many], closedOf(m));
  assert.deepEqual(row({ answers: [{ picked: ["SQLite"] }, { picked: ["Tests", "Lint"], text: "docs" }] }), {
    mark: "✓",
    said: "Answered",
    what: "Store: SQLite · Checks: Tests, Lint, docs",
  });
  assert.deepEqual(row({ skipped: true }), { mark: "⊘", said: "Skipped", what: "Store, Checks" });
  assert.deepEqual(row({ why: "a goal is being worked on now" }), { mark: "ℹ", said: "No longer asked: a goal is being worked on now", what: "Store, Checks" });
  // As the driver says a turn stopped, and as the page says it itself.
  assert.equal(row({ why: "the turn ended" }).said, "No longer asked: the turn ended");
  assert.equal(closedRow([one], { why: TURN_ENDED }).said, "No longer asked: the turn ended");
  assert.equal(row({}).said, "No longer asked");
  assert.equal(row({ answers: [null, { picked: ["Lint"] }] }).what, "Store: no answer · Checks: Lint");
  assert.equal(row({ answers: [] }).what, "Store: no answer · Checks: no answer");
});

test("a question takes the keyboard only from an empty box of the page the person is in", () => {
  assert.ok(mayTakeFocus({ page: true, writing: false, place: "box" }) && mayTakeFocus({ page: true, writing: false, place: "nowhere" }));
  assert.ok(!mayTakeFocus({ page: false, writing: false, place: "nowhere" }), "the person writes in the editor beside the page");
  assert.ok(!mayTakeFocus({ page: true, writing: true, place: "box" }) && !mayTakeFocus({ page: true, writing: false, place: "elsewhere" }));
});

test("1 to 4 pick and Enter sends, but a digit in the person's words is a digit", () => {
  assert.deepEqual(keyOf({ key: "3" }, false), { pick: 2 });
  assert.equal(keyOf({ key: "3" }, true), undefined);
  assert.equal(keyOf({ key: "5" }, false), undefined);
  assert.equal(keyOf({ key: "Enter" }, true), "send");
  for (const e of [{ key: "Enter", isComposing: true }, { key: "Enter", shiftKey: true }, { key: "1", ctrlKey: true }, { key: "1", altKey: true }]) assert.equal(keyOf(e, false), undefined);
});

test("a question said again to a page that joined is one card, and the first word on its end stands", () => {
  const l: Item[] = [];
  questionCame(l, asked);
  questionCame(l, asked);
  assert.equal(l.length, 1);
  questionClosed(l, { id: 8, skipped: true });
  assert.ok(l[0]!.kind === "question" && !l[0]!.closed);
  questionClosed(l, { id: 7, answers: [{ picked: ["SQLite"] }, { picked: [] }] });
  questionClosed(l, { id: 7, skipped: true });
  questionsEnded(l);
  assert.ok(l[0]!.kind === "question" && "answers" in l[0]!.closed!);
  questionCame(l, { ...asked, id: 9 });
  questionsEnded(l);
  assert.deepEqual(l[1]!.kind === "question" && l[1]!.closed, { why: TURN_ENDED });
});

test("the call's result says what the person answered, for a thread read again", () => {
  const result = "The person answered.\nQ: Which store?\nA: Postgres\nQ: What should run?\nA: Tests, Lint; in their own words: and\nQ: is this one?";
  assert.equal(saidIn(result), "Postgres · Tests, Lint; and");
  assert.equal(saidIn("The person answered.\nQ: Which?\nA: (no answer: choose what fits best and say what you assumed)"), "no answer");
  assert.equal(saidIn("The person skipped it: choose what fits best and say what you assumed."), "Skipped");
  assert.equal(saidIn("A goal is being worked on, and nobody is waited for"), "");
  assert.equal([...saidIn(`Q: a\nA: ${"é".repeat(200)}`)].length, 80);
});
