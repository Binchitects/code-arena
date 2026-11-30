import assert from "node:assert/strict";
import { test } from "node:test";
import { Asked, layoutKey, modeOf } from "./mode.ts";

test("the session's modes are read; the permission modes and anything else are not", () => {
  assert.equal(modeOf("workflow"), "workflow");
  assert.equal(modeOf("coding"), "coding");
  for (const v of ["agent", "coder", "yolo", "", null, undefined, 1]) assert.equal(modeOf(v), undefined);
});

test("each mode keeps its layout of a folder apart", () => {
  assert.notEqual(layoutKey("workflow", "/w"), layoutKey("coding", "/w"));
  assert.notEqual(layoutKey("coding", "/w"), layoutKey("coding", "/v"));
});

test("an answer to an older switch of this page is not followed, the last one and another face's are", () => {
  const a = new Asked();
  assert.equal(a.answered(), true, "another face's choice");
  a.asked();
  a.asked();
  assert.equal(a.answered(), false, "the first of two: old");
  assert.equal(a.answered(), true, "the last: the session's mode");
  assert.equal(a.answered(), true);
  a.asked();
  a.state();
  assert.equal(a.answered(), true, "a state answered the switch not answered");
});
