import assert from "node:assert/strict";
import { test } from "node:test";
import { percentShown, planShown } from "./shown.ts";

test("the plan bar shows while the plan runs or waits for review, not once every step is done", () => {
  const step = (status: string) => ({ number: 1, title: "s", status });
  assert.ok(!planShown(null) && !planShown(undefined));
  assert.ok(planShown({ title: "t", steps: [step("done"), step("doing"), step("todo")] }));
  assert.ok(!planShown({ title: "t", steps: [step("done"), step("done")] }), "all done: the thread keeps its record");
  assert.ok(planShown({ title: "t", steps: [step("done")], review: "proposed" }), "waiting for review stays");
  assert.ok(planShown({ title: "t", steps: [step("blocked"), step("done")] }));
});

test("the context's percent is said above 70, or once the ring warns", () => {
  assert.equal(percentShown(0.7, false), false);
  assert.equal(percentShown(0.704, false), false, "rounds to 70");
  assert.equal(percentShown(0.706, false), true);
  assert.equal(percentShown(0.2, false), false);
  assert.equal(percentShown(0.5, true), true, "a low compaction share colours the ring: its number shows too");
});
