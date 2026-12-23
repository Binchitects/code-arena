import assert from "node:assert/strict";
import { test } from "node:test";
import { Meter } from "./meter.ts";

test("a meter keeps its own names", () => {
  const m = new Meter();
  m.add(2);
  assert.equal(m.readNow(), 2);
  assert.equal(m.minutesAgo(3), "meter 3");
});
