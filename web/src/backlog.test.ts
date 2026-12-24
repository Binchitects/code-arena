import assert from "node:assert/strict";
import { test } from "node:test";
import { COLUMNS, aboutLine, addMessage, askMessage, beside, boardOf, inColumn, isAdded, isKept, isShown, movedLine, removeMessage, updateMessage, waitsFor } from "./backlog.ts";

const said = {
  type: "backlog",
  list: "s-1",
  own: true,
  open: 3,
  total: 4,
  more: 0,
  lists: [{ name: "s-1", open: 3, mine: true }, { name: "team", open: null, mine: false }],
  tasks: [
    { id: 4, subject: "four", status: "in_progress", owner: "ann", blockedBy: [], updated: 9 },
    { id: 3, subject: "three", status: "pending", owner: null, blockedBy: [4, 1, 99], updated: 8, description: "why" },
    { id: 2, subject: "two", status: "pending", owner: null, blockedBy: [], updated: 7, cut: true },
    { id: 1, subject: "one", status: "completed", owner: null, blockedBy: [], updated: 6 },
  ],
};

test("the tasks stand in the column of their status, in the order they were made", () => {
  const b = boardOf(said);
  assert.deepEqual(COLUMNS.map((c) => inColumn(b.tasks, c.status).map((t) => t.id)), [[2, 3], [4], [1]]);
  assert.ok(b.canChange);
  assert.match(aboutLine(b), /3 open of 4/);
});

test("a task waits for those of its blockers that are there and not done", () => {
  const b = boardOf(said);
  assert.deepEqual(waitsFor(b.tasks[1]!, b.tasks).map((t) => t.id), [4]);
});

test("a change names the list picked and the stamp the task was seen by, and nothing changed sends nothing", () => {
  const t = boardOf(said).tasks[1]!;
  assert.deepEqual(updateMessage(null, t, { status: "in_progress" }), { type: "backlog_update", id: 3, updated: 8, status: "in_progress" });
  assert.deepEqual(updateMessage("team", t, { subject: " three ", description: "", owner: "" }), { type: "backlog_update", list: "team", id: 3, updated: 8, description: "" });
  assert.equal(updateMessage(null, t, { subject: "three" }), null);
  assert.deepEqual(removeMessage("team", t), { type: "backlog_remove", list: "team", id: 3, updated: 8 });
  assert.deepEqual(addMessage(null, " new "), { type: "backlog_add", subject: "new" });
  assert.equal(addMessage(null, "  "), null);
  assert.deepEqual([askMessage(null), askMessage("team")], [{ type: "backlog" }, { type: "backlog", list: "team" }]);
});

test("a card moves to the column beside its own, and stops at the edges", () => {
  assert.equal(beside("pending", 1), "in_progress");
  assert.equal(beside("completed", -1), "in_progress");
  assert.equal(beside("pending", -1), null);
  assert.equal(beside("completed", 1), null);
});

test("an older driver's list is shown and not changed, and an odd line does no harm", () => {
  const old = boardOf({ type: "backlog", list: "s-1", open: 1, total: 1, tasks: [{ id: 1, subject: "a", status: "odd", owner: null, blockedBy: null }], more: 0 });
  assert.equal(old.canChange, false);
  assert.deepEqual(old.tasks.map((t) => [t.status, t.updated, t.description]), [["pending", null, ""]]);
  assert.deepEqual(old.lists.map((l) => l.name), ["s-1"]);
  assert.deepEqual(boardOf(null).tasks, []);
  assert.equal(boardOf({ list: "x", error: "not read", lists: [] }).error, "not read");
});

test("what another face asked of another list leaves the one on show", () => {
  const own = boardOf(said);
  const team = boardOf({ ...said, list: "team", own: false });
  assert.deepEqual([isShown(own, null), isShown(team, null), isShown(team, "team"), isShown(own, "team")], [true, false, true, false]);
});

test("a card holds its hidden label, which would else make the whole page scroll", async () => {
  const { readFileSync } = await import("node:fs");
  const css = readFileSync(new URL("./backlog.css", import.meta.url), "utf8");
  assert.match(css, /li\.bl-card \{ position: relative; \}/);
  assert.match(css, /\.bl-root \{ position: relative; \}/, "and the panel the line that tells of a move");
});

test("why a move was refused stays in view where the board is scrolled, over the cards and not mixed with them", async () => {
  const { readFileSync } = await import("node:fs");
  const css = readFileSync(new URL("./backlog.css", import.meta.url), "utf8");
  assert.match(css, /\.bl-said \{ position: sticky; top: 0; z-index: 1; [^}]*background: var\(--panel\); \}/);
  const view = readFileSync(new URL("./backlog-view.tsx", import.meta.url), "utf8");
  assert.match(view, /class="problem bl-said" role="alert">\{said\(\)\}/);
});

test("a move is told where the card stands now, and one that was refused is not told as done", () => {
  const tasks = boardOf(said).tasks;
  assert.equal(movedLine(4, "in_progress", tasks), "Task #4 is in Doing.");
  assert.equal(movedLine(3, "completed", tasks), "");
  assert.equal(movedLine(9, "completed", tasks), "");
});

test("what was typed is let go of only when the list has it", () => {
  const tasks = boardOf({ lists: [], tasks: [{ id: 1, subject: "a", status: "pending", owner: null, updated: 5, description: "why" }] }).tasks;
  assert.ok(isKept(1, { subject: " a ", owner: "", description: "why" }, tasks));
  assert.ok(!isKept(1, { subject: "b", owner: "" }, tasks), "refused, or said before it was done");
  assert.ok(!isKept(2, { subject: "a" }, tasks), "gone meanwhile");
  assert.ok(isAdded("a ", tasks) && !isAdded("b", tasks));
});
