import assert from "node:assert/strict";
import { test } from "node:test";
import { foundOf, parted } from "./found.ts";

test("the words that were looked for are told apart, as words and never as anything else", () => {
  assert.deepEqual(parted("The Coupon was taken", "coupon"), [{ text: "The ", hit: false }, { text: "Coupon", hit: true }, { text: " was taken", hit: false }]);
  assert.deepEqual(parted("سبد خرید", "سبد")[0], { text: "سبد", hit: true });
  assert.deepEqual(parted("a.b (x", "(x ."), [{ text: "a", hit: false }, { text: ".", hit: true }, { text: "b ", hit: false }, { text: "(x", hit: true }]);
  assert.deepEqual(parted("<b>x</b>", ""), [{ text: "<b>x</b>", hit: false }]);
});

test("a search that was not answered is not said to have found nothing", () => {
  assert.deepEqual(foundOf({ type: "app_note", text: "Code Arena on SHOP-PC cannot do this yet." }, "coupon", []), { words: "coupon", hits: [], after: undefined, way: undefined, error: "Code Arena on SHOP-PC cannot do this yet.", none: false });
  assert.equal(foundOf({ type: "phone_find", words: "coupon", way: "computer", hits: [] }, "coupon", []).none, true);
  // Only what is kept could be searched: it is said, and so is that nothing was found there.
  assert.deepEqual(foundOf({ type: "phone_find", way: "kept", hits: [], error: "Only what is kept on this phone could be searched." }, "coupon", []).none, true);
  const more = foundOf({ type: "phone_find", way: "computer", hits: [{ row: "s:2", title: "b", text: "y" }], after: "m2" }, "coupon", [{ row: "s:1", title: "a", text: "x" }]);
  assert.deepEqual([more.hits.map((h) => h.row), more.after, more.none], [["s:1", "s:2"], "m2", false]);
});
