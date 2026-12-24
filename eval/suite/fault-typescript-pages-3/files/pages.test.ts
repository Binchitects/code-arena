import assert from "node:assert/strict";
import { test } from "node:test";
import { offered, paged } from "./pages.ts";

const seven = [1, 2, 3, 4, 5, 6, 7];

test("a page in the middle and the last one", () => {
  assert.deepEqual(paged(seven, 2, 3), { items: [4, 5, 6], page: 2, pages: 3, hasNext: true });
  assert.deepEqual(paged(seven, 3, 3), { items: [7], page: 3, pages: 3, hasNext: false });
});

test("a number past the ends is the nearest page", () => {
  assert.equal(paged(seven, 9, 3).page, 3);
  assert.equal(paged(seven, 0, 3).page, 1);
  assert.deepEqual(paged([], 1, 3), { items: [], page: 1, pages: 1, hasNext: false });
  assert.throws(() => paged(seven, 1, 0), RangeError);
  assert.deepEqual(paged(seven, 7, 1).items, [7]);
});

test("the numbers offered leave out those far away", () => {
  assert.deepEqual(offered(5, 9, 1), [1, 0, 4, 5, 6, 0, 9]);
  assert.deepEqual(offered(1, 3, 1), [1, 2, 3]);
  assert.deepEqual(offered(2, 5, 0), [1, 2, 0, 5]);
  assert.deepEqual(offered(1, 1, 2), [1]);
});
