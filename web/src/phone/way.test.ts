import assert from "node:assert/strict";
import { test } from "node:test";
import { way } from "./way.ts";

test("a line reads the way of its first letter, and from the left when it has none", () => {
  assert.equal(way("جمع سبد خرید اشتباه است"), "rtl");
  assert.equal(way("Fix the basket's total"), "ltr");
  assert.equal(way("2. «سبد» خالی است"), "rtl");
  assert.equal(way("total() را درست کن"), "ltr");
  assert.deepEqual([way(""), way(undefined), way(null), way("12:30")], ["ltr", "ltr", "ltr", "ltr"]);
});
