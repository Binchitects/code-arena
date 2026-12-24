import assert from "node:assert/strict";
import { test } from "node:test";
import { Board } from "./board.ts";
import { firstDue } from "./tasks.ts";

test("asking what is due first changes nothing", () => {
  const all = [{ name: "b", due: 2 }, { name: "a", due: 1 }];
  assert.equal(firstDue(all)?.name, "a");
  assert.deepEqual(all.map((t) => t.name), ["b", "a"]);
  assert.equal(firstDue([]), undefined);
});

test("a board is in the order things are due", () => {
  const b = new Board();
  b.add({ name: "late", due: 9 });
  b.add({ name: "soon", due: 1 });
  assert.equal(b.summary(), "soon, late");
});
