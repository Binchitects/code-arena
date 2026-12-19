import assert from "node:assert/strict";
import { test } from "node:test";
import { NO_PAGING, isUnreadableNotice, olderFailed, olderRequest, olderWanted, pagingIdle, pagingAfter, pagingOfState, prepend } from "./older.ts";
import type { Item } from "./thread.ts";

test("state says how many turns come before the first one shown", () => {
  assert.deepEqual(pagingOfState({ earlier: 12, first_turn: 13 }), { earlier: 12, first: 13, loading: false });
  assert.deepEqual(pagingOfState({ earlier: 0, first_turn: 1 }), { earlier: 0, first: 1, loading: false });
  // No first turn to ask before: nothing to ask.
  assert.deepEqual(pagingOfState({ earlier: 3 }), NO_PAGING);
  assert.deepEqual(pagingOfState(undefined), NO_PAGING);
  assert.equal(pagingOfState({ earlier: -2, first_turn: 4 }).earlier, 0);
});

test("one request at a time, before the first turn shown", () => {
  const p = pagingOfState({ earlier: 5, first_turn: 6 });
  assert.deepEqual(olderRequest(p), { type: "older", before_turn: 6 });
  assert.equal(olderRequest({ ...p, loading: true }), null);
  assert.equal(olderRequest(NO_PAGING), null);
  assert.equal(olderRequest({ earlier: 0, first: 1, loading: false }), null);
});

test("a reply is taken only for the request made, and not after state replaced the thread", () => {
  const asked = { earlier: 5, first: 6, loading: true };
  assert.equal(olderWanted(asked, { before_turn: 6 }), true);
  // Another face's request, or an old one.
  assert.equal(olderWanted(asked, { before_turn: 9 }), false);
  assert.equal(olderWanted(asked, {}), false);
  // Nothing asked by this page.
  assert.equal(olderWanted({ ...asked, loading: false }, { before_turn: 6 }), false);
  // State arrived meanwhile: the new thread has another first turn and nothing in flight.
  assert.equal(olderWanted(pagingOfState({ earlier: 2, first_turn: 20 }), { before_turn: 6 }), false);
});

test("an accepted reply moves the start of the thread back", () => {
  assert.deepEqual(pagingAfter({ earlier: 3, first_turn: 3 }), { earlier: 3, first: 3, loading: false });
  assert.deepEqual(pagingAfter({ earlier: 0, first_turn: 1 }), { earlier: 0, first: 1, loading: false });
});

test("earlier items go first and a question's place in the thread moves with them", () => {
  const list: Item[] = [
    { kind: "user", text: "now", q: 3 },
    { kind: "assistant", text: "", reasoning: "", tools: [], q: 3 },
    { kind: "ask", id: 1, call: [1, 0] } as unknown as Item,
    { kind: "ask", id: 2 } as unknown as Item,
  ];
  const before: Item[] = [
    { kind: "user", text: "a", q: 1 },
    { kind: "assistant", text: "b", reasoning: "", tools: [], q: 1 },
  ];
  prepend(list, before);
  assert.equal(list.length, 6);
  assert.equal((list[0] as { text: string }).text, "a");
  const ask1 = list[4] as { call?: [number, number] };
  assert.deepEqual(ask1.call, [3, 0]);
  assert.equal(list[3].kind, "assistant");
  assert.equal((list[5] as { call?: unknown }).call, undefined);
  prepend(list, []);
  assert.equal(list.length, 6);
});

test("the unreadable-messages notice is told apart", () => {
  assert.equal(isUnreadableNotice("3 messages of this session could not be shown: the rest are."), true);
  assert.equal(isUnreadableNotice("1 message of this session could not be shown: the rest are."), true);
  assert.equal(isUnreadableNotice("Compacted."), false);
});

test("a request nobody answers is let go: the same turns may be asked for again", () => {
  const asked = { earlier: 5, first: 6, loading: true };
  assert.deepEqual(pagingIdle(asked), { earlier: 5, first: 6, loading: false });
  assert.deepEqual(olderRequest(pagingIdle(asked)), { type: "older", before_turn: 6 });
  const idle = { earlier: 5, first: 6, loading: false };
  assert.equal(pagingIdle(idle), idle);
  assert.equal(olderFailed({ type: "older", error: "no", before_turn: 6 }), true);
  assert.equal(olderFailed({ type: "older", messages: [] }), false);
  assert.equal(olderFailed(null), false);
});
