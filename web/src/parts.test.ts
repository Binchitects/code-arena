import assert from "node:assert/strict";
import { test } from "node:test";
import { PART, inParts } from "./parts.ts";

test("a text that fits goes as it always did", () => {
  assert.deepEqual(inParts({ type: "save", path: "a.txt" }, "one"), [{ type: "save", path: "a.txt", text: "one" }]);
  assert.equal(inParts({ type: "backup", path: "a.txt" }, "x".repeat(PART)).length, 1);
});

test("a long text goes in numbered parts, each a message the server takes, that make it again", () => {
  // The worst there is to write: each of these takes six bytes.
  const text = "\u0001".repeat(3 * PART + 5);
  const parts = inParts({ type: "save", path: "a.txt" }, text);
  assert.equal(parts.length, 4);
  assert.deepEqual(parts.map((p) => [p.type, p.of, p.path, p.part, p.last]), [0, 1, 2, 3].map((i) => ["save_part", "save", "a.txt", i, i === 3]));
  for (const p of parts) assert.ok(new TextEncoder().encode(JSON.stringify(p)).length < 1024 * 1024);
  assert.equal(parts.map((p) => p.text).join(""), text);
});

test("a letter of two units is not cut in half", () => {
  const text = `${"a".repeat(PART - 1)}🙂${"b".repeat(PART)}`;
  const parts = inParts({ type: "backup", path: "a.txt" }, text);
  assert.equal((parts[0]!.text as string).length, PART - 1);
  assert.equal(parts.map((p) => p.text).join(""), text);
  for (const p of parts) assert.doesNotMatch(p.text as string, /[\uD800-\uDBFF]$/);
});
