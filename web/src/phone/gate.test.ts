import assert from "node:assert/strict";
import { test } from "node:test";
import { out } from "./gate.ts";

test("the queue is emptied of what waits for the work's end alone, whoever says it", () => {
  assert.deepEqual(out({ type: "queue_clear" }, "s:1"), { type: "queue_clear", only: "after", row: "s:1" });
  assert.equal(out({ type: "queue_clear", only: "all" }, "s:1")!.only, "after");
});

test("a line that is not the page's does not go out: no yes, no mode, no older turns", () => {
  for (const type of ["answer", "phone_answer", "phone_pair", "mode", "older", "context", "settings", "shell_sheet", undefined]) assert.equal(out({ type, id: 1, answer: "yes" }, "s:1"), null);
});

test("a line about the open row is given its name; with none open it does not go", () => {
  assert.deepEqual(out({ type: "state" }, "s:1"), { type: "state", row: "s:1" });
  assert.deepEqual(out({ type: "question_answer", id: 3, skipped: true }, "c:2"), { type: "question_answer", id: 3, skipped: true, row: "c:2" });
  assert.equal(out({ type: "state" }, undefined), null);
  assert.equal(out({ type: "queue_now", id: 1, row: "s:9" }, "s:1")!.row, "s:9");
  assert.deepEqual(out({ type: "phone_leave" }, "s:1"), { type: "phone_leave" });
});
