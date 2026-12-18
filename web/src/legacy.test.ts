import assert from "node:assert/strict";
import { test } from "node:test";
import { legacyAfter } from "./legacy.ts";

test("the page offers the older Code Arena's chats, drops the offer when it is put away, and says what bringing them over came to", () => {
  const none = { offer: null, done: null };
  const offered = legacyAfter(none, { type: "state", legacy_chats: { count: 2, said: "Found 2 chats from the older Code Arena (.NET)." } });
  assert.equal(offered.offer, "Found 2 chats from the older Code Arena (.NET).");
  assert.equal(legacyAfter(offered, { type: "legacy_found", count: 0 }).offer, null);
  assert.equal(legacyAfter(none, { type: "legacy_found", count: 1, said: "Found 1 chat" }).offer, "Found 1 chat");
  const done = legacyAfter(offered, { type: "legacy_done", imported: 2, said: "Brought over 2 chats (9 messages)." });
  assert.deepEqual(done, { offer: null, done: "Brought over 2 chats (9 messages)." });
  assert.equal(legacyAfter(done, { type: "text", text: "unrelated" }), done, "other messages change nothing");
  assert.equal(legacyAfter(none, { type: "state" }), none, "a state with no offer changes nothing");
});
