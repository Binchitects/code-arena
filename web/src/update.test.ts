import assert from "node:assert/strict";
import { test } from "node:test";
import { newerAfter, noNewer, putAway } from "./update.ts";

const out = { available: true, version: "3.0.0", current: "2.13.0", alone: false, how: "Install it with: code-arena update" };

test("a newer Code Arena is said with how it is installed, once it is put away no more, and the next one again", () => {
  const said = newerAfter(noNewer(), { type: "state", update: out });
  assert.equal(said.said, "Code Arena 3.0.0 is out (this is 2.13.0). Install it with: code-arena update");
  assert.equal(newerAfter(said, { type: "update_checked", ...out }), said, "the same one changes nothing");
  const away = putAway(said);
  assert.equal(away.said, null);
  assert.equal(newerAfter(away, { type: "state", update: out }).said, null, "put away");
  assert.match(newerAfter(away, { type: "state", update: { ...out, version: "3.1.0" } }).said ?? "", /3\.1\.0 is out/);
});

test("one that installs itself is said once it is in place, and stays said", () => {
  assert.equal(newerAfter(noNewer(), { type: "state", update: { ...out, alone: true } }).said, null);
  const done = newerAfter(noNewer(), { type: "update_done", version: "3.0.0", said: "Code Arena 3.0.0 is installed: restart to use it.", alone: true });
  assert.equal(done.said, "Code Arena 3.0.0 is installed: restart to use it.");
  assert.equal(newerAfter(done, { type: "state", update: out }), done);
  assert.equal(newerAfter(done, { type: "update_checked", available: false }), done);
  // Another program put it there before this page was opened.
  assert.equal(newerAfter(noNewer(), { type: "state", update: { available: false, installed: "3.0.0" } }).said, done.said);
});

test("a failed one, no newer one and other messages say nothing", () => {
  const none = noNewer();
  for (const m of [{ type: "update_done", error: "no" }, { type: "state" }, { type: "state", update: { available: false } }, { type: "text", text: "x" }]) {
    assert.equal(newerAfter(none, m), none, JSON.stringify(m));
  }
});
