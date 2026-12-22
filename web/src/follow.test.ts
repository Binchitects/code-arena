import assert from "node:assert/strict";
import { test } from "node:test";
import { follows } from "./follow.ts";

test("the thread is followed until the person moves away from its end, however much came at once", () => {
  assert.equal(follows(true, 655, 1200, 1731), true, "a card came between the move to the end and its word");
  assert.equal(follows(true, 200, 1200, 1200), false, "moved up");
  assert.equal(follows(false, 400, 1200, 1300), false, "it grew while the person reads above");
  assert.equal(follows(false, 20, 1200, 1300), true, "back at the end");
});
