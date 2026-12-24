import assert from "node:assert/strict";
import { test } from "node:test";
import { type Pair, pageOf, parseQuery, withValue, writeQuery } from "./query.ts";

test("names and values are read and written", () => {
  assert.deepEqual(parseQuery("?a=1&b=x+y&c&&d=%3D="), [["a", "1"], ["b", "x y"], ["c", ""], ["d", "=="]]);
  assert.deepEqual(parseQuery("a=1"), [["a", "1"]]);
  assert.deepEqual(parseQuery("?=1"), [["", "1"]]);
  assert.equal(writeQuery([["a b", "1&2"], ["c", ""]]), "?a%20b=1%262&c=");
  assert.equal(writeQuery([]), "");
});

test("a value is set where it first stands", () => {
  const pairs: Pair[] = [["x", "1"], ["y", "2"], ["x", "3"]];
  assert.deepEqual(withValue(pairs, "x", "9"), [["x", "9"], ["y", "2"]]);
  assert.deepEqual(withValue(pairs, "y", "9"), [["x", "1"], ["y", "9"], ["x", "3"]]);
  assert.deepEqual(withValue(pairs, "z", "9"), [...pairs, ["z", "9"]]);
});

test("only a page that is there", () => {
  const page = (v: string) => pageOf([["q", "5"], ["page", v]], 4);
  assert.deepEqual(["1", "4", "5", "0", "2.5", "x"].map(page), [1, 4, 1, 1, 1, 1]);
  assert.equal(page("3"), 3);
  assert.equal(pageOf([], 4), 1);
});
