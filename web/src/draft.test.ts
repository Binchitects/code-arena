import { test } from "node:test";
import assert from "node:assert/strict";
import { draftKeeper } from "./draft.ts";

function timers() {
  let due: (() => void) | undefined;
  return {
    set: (f: () => void) => ((due = f), 1),
    clear: () => (due = undefined),
    ring: () => {
      const f = due;
      due = undefined;
      f?.();
    },
  };
}

test("what is typed is said once, a moment after the last key, and a box emptied at once", () => {
  const said: string[] = [];
  const t = timers();
  const keeper = draftKeeper((s) => said.push(s), t);
  keeper.changed("");
  assert.deepEqual(said, [], "an empty box at the start says nothing");
  keeper.changed("a long");
  keeper.changed("a long ask");
  assert.deepEqual(said, []);
  t.ring();
  assert.deepEqual(said, ["a long ask"]);
  keeper.changed("");
  assert.deepEqual(said, ["a long ask", ""]);
});

test("what the program gave back is not said back to it", () => {
  const said: string[] = [];
  const t = timers();
  const keeper = draftKeeper((s) => said.push(s), t);
  keeper.restored("from before");
  keeper.changed("from before");
  t.ring();
  assert.deepEqual(said, []);
});
