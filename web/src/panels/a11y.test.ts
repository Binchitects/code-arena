import assert from "node:assert/strict";
import { test } from "node:test";
import { menuStep, trapStep } from "./a11y.ts";

test("Tab in the dialog wraps at its ends and enters from outside", () => {
  assert.equal(trapStep(0, 3, false), 1);
  assert.equal(trapStep(2, 3, false), 0, "past the last: the first");
  assert.equal(trapStep(0, 3, true), 2, "before the first: the last");
  assert.equal(trapStep(1, 3, true), 0);
  assert.equal(trapStep(-1, 3, false), 0);
  assert.equal(trapStep(-1, 3, true), 2);
  assert.equal(trapStep(0, 0, false), -1);
  assert.equal(trapStep(0, 1, false), 0);
});

test("the More menu moves with the arrows, wraps, and takes Home and End", () => {
  assert.equal(menuStep("ArrowDown", -1, 4), 0);
  assert.equal(menuStep("ArrowDown", 1, 4), 2);
  assert.equal(menuStep("ArrowDown", 3, 4), 0);
  assert.equal(menuStep("ArrowUp", 0, 4), 3);
  assert.equal(menuStep("ArrowUp", -1, 4), 3);
  assert.equal(menuStep("ArrowUp", 2, 4), 1);
  assert.equal(menuStep("Home", 2, 4), 0);
  assert.equal(menuStep("End", 0, 4), 3);
  assert.equal(menuStep("a", 0, 4), null);
  assert.equal(menuStep("ArrowDown", 0, 0), null);
});
