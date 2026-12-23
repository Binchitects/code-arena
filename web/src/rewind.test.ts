import assert from "node:assert/strict";
import { test } from "node:test";
import { previewKey, previewLines, previewOf, rewindMessage } from "./rewind.ts";

test("the card says what goes back, what is not kept, and which files were changed since", () => {
  const p = previewOf({
    type: "rewind_preview",
    key: "k",
    checkpoint: true,
    files: [{ path: "a.rs", removed: false, changed: true }, { path: "b.rs", removed: false }, { path: "new.rs", removed: true }],
    lost: [".env"],
  });
  assert.equal(p.key, "k");
  assert.deepEqual(p.changed, ["a.rs"]);
  const said = previewLines(p).join("\n");
  for (const s of ["Put back: b.rs.", "Removed (a turn made them): new.rs.", "not put back: .env.", "What commands changed is not put back.", "left as they are: a.rs."]) {
    assert.ok(said.includes(s), `${s} in ${said}`);
  }
  assert.equal(said.split("a.rs").length, 2, `a file that stays is not said to be put back too: ${said}`);
});

test("a question nothing is kept for says so, an unanswered or odd preview does no harm", () => {
  assert.match(previewLines(previewOf({ checkpoint: false })).join(" "), /cannot be put back/);
  assert.match(previewLines(previewOf({ checkpoint: true, files: [] })).join(" "), /No file would change/);
  assert.deepEqual(previewLines(undefined), []);
  assert.deepEqual(previewOf({ files: [null, 3, { path: 4 }], lost: "x" }).files, []);
  const many = previewOf({ checkpoint: true, files: Array.from({ length: 11 }, (_, i) => ({ path: `f${i}` })) });
  assert.ok(previewLines(many)[0]!.endsWith("f7 and 3 more."));
});

test("files changed since are put back only when the person said so", () => {
  assert.deepEqual(rewindMessage(2, "both", false), { type: "rewind", q: 2, what: "both" });
  assert.deepEqual(rewindMessage(2, "code", true), { type: "rewind", q: 2, what: "code", changed: "overwrite" });
  assert.deepEqual(rewindMessage(2, "chat", true), { type: "rewind", q: 2, what: "chat" });
  assert.notEqual(previewKey(), previewKey());
});
