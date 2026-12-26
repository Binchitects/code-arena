import assert from "node:assert/strict";
import { test } from "node:test";
import { parted } from "./found.ts";

test("the words that were looked for are told apart, as words and never as anything else", () => {
  assert.deepEqual(parted("The Coupon was taken", "coupon"), [{ text: "The ", hit: false }, { text: "Coupon", hit: true }, { text: " was taken", hit: false }]);
  assert.deepEqual(parted("سبد خرید", "سبد")[0], { text: "سبد", hit: true });
  assert.deepEqual(parted("a.b (x", "(x ."), [{ text: "a", hit: false }, { text: ".", hit: true }, { text: "b ", hit: false }, { text: "(x", hit: true }]);
  assert.deepEqual(parted("<b>x</b>", ""), [{ text: "<b>x</b>", hit: false }]);
});
