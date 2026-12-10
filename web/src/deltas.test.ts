import assert from "node:assert/strict";
import { test } from "node:test";
import { Deltas, type Kind } from "./deltas.ts";

/** A page whose frames come when the test says. */
function page() {
  const written: [Kind, string][] = [];
  const frames = new Map<number, () => void>();
  let n = 0;
  const d = new Deltas(
    (k, t) => written.push([k, t]),
    (f) => (frames.set(++n, f), n),
    (id) => void frames.delete(id),
  );
  const frame = () => {
    const all = [...frames.values()];
    frames.clear();
    for (const f of all) f();
  };
  return { d, written, frame, pending: () => frames.size };
}

test("many words in one frame are written once, in order", () => {
  const { d, written, frame, pending } = page();
  for (const w of ["Hel", "lo", ", ", "world"]) d.push("text", w);
  assert.deepEqual(written, [], "nothing is written before the frame");
  assert.equal(pending(), 1, "one frame is asked for, however many words come");
  frame();
  assert.deepEqual(written, [["text", "Hello, world"]]);
  assert.equal(pending(), 0);
});

test("a word of another kind writes out the one held first, so the order shown is the order sent", () => {
  const { d, written, frame } = page();
  d.push("reasoning", "think ");
  d.push("reasoning", "more");
  d.push("text", "Answer");
  frame();
  assert.deepEqual(written, [
    ["reasoning", "think more"],
    ["text", "Answer"],
  ]);
});

test("flush writes what is held at once and cancels its frame", () => {
  const { d, written, frame, pending } = page();
  d.push("text", "a");
  d.flush();
  assert.deepEqual(written, [["text", "a"]]);
  assert.equal(pending(), 0);
  frame();
  assert.deepEqual(written, [["text", "a"]], "the frame that was cancelled writes nothing more");
  d.flush();
  assert.equal(written.length, 1, "flushing with nothing held writes nothing");
});

test("words after a frame start a new frame", () => {
  const { d, written, frame } = page();
  d.push("text", "one ");
  frame();
  d.push("text", "two");
  frame();
  assert.deepEqual(written, [
    ["text", "one "],
    ["text", "two"],
  ]);
});
