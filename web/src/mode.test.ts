import assert from "node:assert/strict";
import { test } from "node:test";
import { layoutKey, modeOf } from "./mode.ts";

test("the session's modes are read; the permission modes and anything else are not", () => {
  assert.equal(modeOf("workflow"), "workflow");
  assert.equal(modeOf("coding"), "coding");
  for (const v of ["agent", "coder", "yolo", "", null, undefined, 1]) assert.equal(modeOf(v), undefined);
});

test("each mode keeps its layout of a folder apart", () => {
  assert.notEqual(layoutKey("workflow", "/w"), layoutKey("coding", "/w"));
  assert.notEqual(layoutKey("coding", "/w"), layoutKey("coding", "/v"));
});
