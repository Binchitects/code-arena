import assert from "node:assert/strict";
import { test } from "node:test";
import { type App, type Open, boxOf, follows, has, saidToo, stateLine, topLine, topWays } from "./may.ts";
import type { Row } from "./rows.ts";

const app = (more: Partial<App> = {}): App => ({
  computer: { known: true, away: false, name: "SHOP-PC" }, arena: { known: true, away: false }, computers: [], can: ["find", "follow", "send", "queue", "answer"], rights: ["look", "answer", "work"], whileWorking: "queue", version: "2.13.0", ...more,
});
const row = (more: Partial<Row> = {}): Row => ({ row: "s:1", kind: "chat", state: "working", title: "t", folder: "/shop", updated: 1, way: "computer", follow: true, write: true, ...more });
const open = (more: Partial<Open> = {}): Open => ({ row: "s:1", how: "followed", way: "computer", write: true, ...more });

test("a right holds those before it", () => {
  assert.deepEqual([has(app({ rights: ["work"] }), "answer"), has(app({ rights: ["look"] }), "answer"), has(app({ rights: [] }), "look")], [true, false, false]);
});

test("a chat is followed where the computer serves it, and one of Arena's always", () => {
  assert.equal(follows(app(), row()), true);
  assert.equal(follows(app({ can: ["find"] }), row()), false);
  assert.equal(follows(app(), row({ follow: false, open: "terminal" })), false);
  assert.equal(follows(app({ computer: { known: true, away: true }, can: [] }), row({ way: "arena" })), true);
  assert.equal(follows(app({ computer: { known: true, away: true }, can: [] }), row({ way: "kept" })), false);
});

test("the box is drawn by what the computer serves and the phone may do", () => {
  assert.deepEqual(boxOf(app(), row(), open(), "ask", true), { there: true, goes: true, queue: true, stop: true });
  assert.equal(boxOf(app({ can: ["find", "follow", "send"] }), row(), open(), "ask", true).queue, false);
  assert.equal(boxOf(app({ can: ["find", "follow"] }), row(), open(), "ask", true).there, false);
  assert.equal(boxOf(app({ can: ["find"] }), row({ follow: false, write: false, why: "It is open in a terminal." }), open({ how: "read" }), "ask", true).says, "It is open in a terminal.");
  const may = boxOf(app({ rights: ["look", "answer"] }), row(), open(), "ask", true);
  assert.deepEqual([may.there, may.stop], [false, true]);
  assert.match(may.says!, /may not write here/);
});

test("a chat that does everything without asking is read, followed and stopped, not written in", () => {
  const b = boxOf(app(), row(), open(), "yolo", true);
  assert.deepEqual([b.there, b.stop], [false, true]);
  assert.match(b.says!, /written in on SHOP-PC only/);
});

test("with the computer away the draft stays in the box, and what is said tells where the chat is", () => {
  const b = boxOf(app({ computer: { known: true, away: true, name: "SHOP-PC" }, can: [] }), row({ way: "kept" }), open({ how: "read", way: "kept" }), "ask", true);
  assert.deepEqual([b.there, b.goes], [true, false]);
  assert.match(b.says!, /This chat is on SHOP-PC only/);
});

test("an Arena chat says how it stands, and is written in when Arena's part says so", () => {
  const at = (arena: Open["arena"]) => boxOf(app(), row({ row: "c:1", way: "arena", folder: undefined }), open({ row: "c:1", way: "arena", arena }), "chat", true);
  assert.deepEqual(at({ state: "idle", write: true }), { there: true, goes: true, says: undefined, queue: true, stop: true });
  const cut = at({ state: "cut", write: false, text: "The answer was cut off.", again: true, keep: true });
  assert.deepEqual([cut.there, cut.goes, cut.says], [true, false, "The answer was cut off."]);
  assert.equal(at({ state: "held", write: false, text: "SHOP-PC works in this chat." }).there, false);
  const synced = boxOf(app({ computer: { known: true, away: true } }), row({ way: "arena" }), open({ way: "arena", arena: { state: "idle", write: true } }), "chat", true);
  assert.equal(synced.says, "Through Arena: no files, no commands.");
});

test("a run whose computer went away goes on there, and says so", () => {
  const since = new Date(2026, 11, 26, 14, 2).getTime();
  assert.equal(stateLine(row(), open({ lost: since }), { running: true, words: "3 min", waits: false }), "No line since 14:02; it goes on there");
  assert.equal(boxOf(app({ computer: { known: true, away: true, name: "SHOP-PC" } }), row(), open({ lost: since }), "ask", true).goes, false);
  assert.equal(stateLine(row(), open(), { running: true, words: "12 min", waits: false }), "Working 12 min");
});

test("the line at the top says what is wrong, and which way chats go then", () => {
  const away = { computer: { known: true, away: true, name: "SHOP-PC" }, top: "SHOP-PC is away since 14:02." };
  assert.equal(topLine(app(), true), undefined);
  assert.equal(topLine(app(away), true), "SHOP-PC is away since 14:02. Chats go through Arena.");
  assert.equal(topLine(app({ ...away, arena: { known: true, away: true } }), false), "SHOP-PC is away since 14:02. Arena does not answer either.");
  assert.equal(topLine(app({ ...away, arena: { known: false } }), false), "SHOP-PC is away since 14:02.");
  assert.equal(topLine(app({ top: "Arena does not take this phone's key any more. Sign in again.", arena: { known: true, refused: true } }), false), "Arena does not take this phone's key any more. Sign in again.");
});

test("the line at the top says 'through Arena' only once a chat is seen to go through it", () => {
  // Signed in, and Arena was not heard yet: on the owner's own computer it is away together with it.
  const away = { computer: { known: true, away: true, name: "SHOP-PC" }, top: "SHOP-PC is away since 14:02.", arena: { known: true } };
  assert.equal(topLine(app(away), false), "SHOP-PC is away since 14:02.");
  assert.equal(topLine(app(away), true), "SHOP-PC is away since 14:02. Chats go through Arena.");
});

test("the line at the top names Arena where it alone is away, and where it wants a new sign-in beside a computer that is away", () => {
  const since = new Date(2026, 11, 26, 14, 2).getTime();
  assert.equal(topLine(app({ arena: { known: true, away: true, since } }), false), "Arena is away since 14:02.");
  assert.equal(topLine(app({ arena: { known: true, away: true } }), false), "Arena is away.");
  assert.equal(topLine(app({ computer: { known: false }, arena: { known: true, away: true, since } }), false), "Arena is away since 14:02.");
  const both = app({ computer: { known: true, away: true, name: "SHOP-PC" }, top: "SHOP-PC is away since 14:02.", arena: { known: true, refused: true } });
  assert.equal(topLine(both, false), "SHOP-PC is away since 14:02. Arena does not take this phone's key any more.");
  assert.deepEqual(topWays(both), { again: true, signIn: true });
  assert.deepEqual(topWays(app({ arena: { known: true, refused: true } })), { again: false, signIn: true });
  assert.deepEqual(topWays(app({ arena: { known: true, away: true } })), { again: true, signIn: false });
});

test("a kept chat is said to be on the computer alone only where Arena is seen to have none of it", () => {
  const pc = { known: true, away: true, name: "SHOP-PC" };
  const says = (arena: App["arena"], through: boolean) => boxOf(app({ computer: pc, arena, can: [] }), row({ way: "kept" }), open({ how: "read", way: "kept" }), "ask", through).says!;
  // Both are away: where the chat is cannot be known.
  assert.equal(says({ known: true, away: true }, false), "SHOP-PC is away. What you write is kept here until it is back.");
  // Arena was not heard yet, or takes the key no more.
  assert.equal(says({ known: true }, false), "SHOP-PC is away. What you write is kept here until it is back.");
  assert.equal(says({ known: true, refused: true }, true), "SHOP-PC is away. What you write is kept here until it is back.");
  assert.match(says({ known: true }, true), /^This chat is on SHOP-PC only\./);
  assert.match(says({ known: false }, false), /^This chat is on SHOP-PC only\./);
});

test("why words did not go is said once, not again under what the box says already", () => {
  assert.equal(saidToo("Arena is away. What you write is kept here until it is back.", "Arena is away."), undefined);
  assert.equal(saidToo("Through Arena: no files, no commands.", "Arena is away."), "Arena is away.");
  assert.equal(saidToo(undefined, "Too long to send in one message."), "Too long to send in one message.");
  assert.equal(saidToo("Arena is away.", undefined), undefined);
});
