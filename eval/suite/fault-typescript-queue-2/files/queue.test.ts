import assert from "node:assert/strict";
import { test } from "node:test";
import { RetryQueue } from "./queue.ts";

test("a job is in the queue once and comes when it is due", () => {
  const q = new RetryQueue(10, 3);
  assert.equal(q.add("a", 5), true);
  assert.equal(q.add("a", 6), false);
  assert.equal(q.size, 1);
  assert.equal(q.next(4), undefined);
  assert.deepEqual(q.next(5), { id: "a", tries: 0, due: 5 });
  assert.equal(q.size, 0);
});

test("the one due the longest is first, and those due together keep their order", () => {
  const q = new RetryQueue(10, 3);
  q.add("late", 7);
  q.add("early", 3);
  q.add("same", 3);
  assert.deepEqual([q.next(9)?.id, q.next(9)?.id, q.next(9)?.id], ["early", "same", "late"]);
});

test("each wait is twice the last, and after the last try it is given up", () => {
  const q = new RetryQueue(10, 3);
  q.add("a", 0);
  const dues: number[] = [];
  for (let now = 0; now < 100; now++) {
    const job = q.next(now);
    if (!job) continue;
    dues.push(now);
    q.failed(job, now);
  }
  assert.deepEqual(dues, [0, 10, 30]);
  assert.deepEqual([q.dead, q.size], [["a"], 0]);
});
