import assert from "node:assert/strict";
import { test } from "node:test";
import { EMPTY, MOST, added, arrived, bytes, going, returned, tooLong, unsure, wrote } from "./box.ts";

const key = () => "p-1";
const sent = (text: string) => going(wrote(EMPTY, text), key).box;

test("words stand in the box until the session says that it has them", () => {
  const b = sent("Fix it");
  assert.deepEqual([b.text, b.sent?.key], ["Fix it", "p-1"]);
  assert.deepEqual(arrived(b, "p-other"), b);
  assert.deepEqual(arrived(b, "p-1"), { text: "" });
  // Pressed twice, they go once.
  assert.equal("key" in going(b, () => "p-2"), false);
});

test("words that did not go stand in the box, with why, and go again under their first name", () => {
  const b = returned(sent("Fix it"), "p-1", "Not sent: SHOP-PC is away.");
  assert.deepEqual([b.text, b.said, b.sent], ["Fix it", "Not sent: SHOP-PC is away.", undefined]);
  const twice = going(b, () => "p-2");
  assert.equal("key" in twice && twice.key, "p-1");
  const other = going(wrote(b, "Fix it, please"), () => "p-2");
  assert.equal("key" in other && other.key, "p-2");
});

test("a late word that they arrived takes them out of the box, and leaves what was written since", () => {
  const b = returned(sent("Fix it"), "p-1", "It is not known whether this was done.");
  assert.equal(arrived(b, "p-1").text, "");
  assert.equal(arrived(wrote(b, "Something else"), "p-1").text, "Something else");
});

test("an engine that began anew says nothing of words on their way: they stand in the box", () => {
  const b = unsure(sent("Fix it"));
  assert.deepEqual([b.text, b.sent, b.maybe?.key], ["Fix it", undefined, "p-1"]);
});

test("words of more than 64 KB are said to be too long before they are sent, counted as they go out", () => {
  assert.equal(tooLong("a".repeat(MOST)), undefined);
  assert.match(tooLong("a".repeat(MOST + 1))!, /Too long to send in one message\. Take out about 1%/);
  // Persian letters are two bytes each.
  const persian = "س".repeat(MOST / 2);
  assert.equal(bytes(persian), MOST);
  assert.equal(tooLong(persian), undefined);
  assert.ok(tooLong(`${persian}س`));
  const g = going(wrote(EMPTY, "a".repeat(2 * MOST)), key);
  assert.equal("key" in g, false);
  assert.match(g.box.said!, /about 50%/);
});

test("nothing goes from a box with nothing but blanks", () => {
  assert.equal("key" in going(wrote(EMPTY, " \n "), key), false);
});

test("kept and shared words stand beside what is written, and not twice", () => {
  assert.equal(added(EMPTY, "And the empty ba").text, "And the empty ba");
  assert.equal(added(wrote(EMPTY, "Look:"), "https://example.org").text, "Look:\n\nhttps://example.org");
  assert.equal(added(wrote(EMPTY, "Look: https://example.org"), "https://example.org").text, "Look: https://example.org");
});
