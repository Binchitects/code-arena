import assert from "node:assert/strict";
import { test } from "node:test";
import { type App, type Open, arenaAnswers, askOn, boxOf, facesOf, follows, has, saidToo, stateLine, topWays } from "./may.ts";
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

test("a question's card says where it is answered, and that a picture of the computer's screen waits there", () => {
  assert.deepEqual(askOn(app(), false), { open: true, says: "You allow or deny it on the next screen." });
  const screen = askOn(app(), true);
  assert.ok(screen.open && /^It waits on SHOP-PC, and only there can it be allowed/.test(screen.says) && !/You allow/.test(screen.says));
  for (const only of [true, false]) {
    assert.deepEqual(askOn(app({ rights: ["look"] }), only), { open: false, says: "It can be answered on SHOP-PC." });
    assert.deepEqual(askOn(app({ computer: { known: true, away: true, name: "SHOP-PC" }, can: [] }), only), { open: false, says: "SHOP-PC is away: it cannot be answered now." });
  }
});

test("the box is drawn by what the computer serves and the phone may do", () => {
  assert.deepEqual(boxOf(app(), row(), open(), "ask"), { there: true, goes: true, queue: true, stop: true });
  assert.equal(boxOf(app({ can: ["find", "follow", "send"] }), row(), open(), "ask").queue, false);
  assert.equal(boxOf(app({ can: ["find", "follow"] }), row(), open(), "ask").there, false);
  assert.equal(boxOf(app({ can: ["find"] }), row({ follow: false, write: false, why: "It is open in a terminal." }), open({ how: "read" }), "ask").says, "It is open in a terminal.");
  const may = boxOf(app({ rights: ["look", "answer"] }), row(), open(), "ask");
  assert.deepEqual([may.there, may.stop], [false, true]);
  assert.match(may.says!, /may not write here/);
});

test("a chat that does everything without asking is read, followed and stopped, not written in", () => {
  const b = boxOf(app(), row(), open(), "yolo");
  assert.deepEqual([b.there, b.stop], [false, true]);
  assert.match(b.says!, /written in on SHOP-PC only/);
  // What waits there is told to a phone that may write, and nothing of it can be changed.
  assert.deepEqual([b.queue, b.waits], [false, true]);
  assert.equal(boxOf(app({ rights: ["look"] }), row(), open(), "yolo").waits, false);
});

test("with the computer away the draft stays in the box, and what is said tells where the chat is", () => {
  const b = boxOf(app({ computer: { known: true, away: true, name: "SHOP-PC" }, can: [] }), row({ way: "kept" }), open({ how: "read", way: "kept" }), "ask");
  assert.deepEqual([b.there, b.goes], [true, false]);
  assert.match(b.says!, /This chat is on SHOP-PC only/);
});

test("an Arena chat says how it stands, and is written in when Arena's part says so", () => {
  const at = (arena: Open["arena"]) => boxOf(app(), row({ row: "c:1", way: "arena", folder: undefined }), open({ row: "c:1", way: "arena", arena }), "chat");
  assert.deepEqual(at({ state: "idle", write: true }), { there: true, goes: true, says: undefined, queue: true, stop: true });
  const cut = at({ state: "cut", write: false, text: "The answer was cut off.", again: true, keep: true });
  assert.deepEqual([cut.there, cut.goes, cut.says], [true, false, "The answer was cut off."]);
  assert.equal(at({ state: "held", write: false, text: "SHOP-PC works in this chat." }).there, false);
  const synced = boxOf(app({ computer: { known: true, away: true } }), row({ way: "arena" }), open({ way: "arena", arena: { state: "idle", write: true } }), "chat");
  assert.equal(synced.says, "Through Arena: no files, no commands.");
});

test("a run whose computer went away goes on there, and says so", () => {
  const since = new Date(2026, 11, 26, 14, 2).getTime();
  assert.equal(stateLine(row(), open({ lost: since }), { running: true, words: "3 min", waits: false }), "No line since 14:02; it goes on there");
  assert.equal(boxOf(app({ computer: { known: true, away: true, name: "SHOP-PC" } }), row(), open({ lost: since }), "ask").goes, false);
  assert.equal(stateLine(row(), open(), { running: true, words: "12 min", waits: false }), "Working 12 min");
  // The list hears a moment later that the question was answered.
  assert.equal(stateLine(row({ state: "waiting" }), open(), { running: false, words: "", waits: false }), "");
  assert.equal(stateLine(row({ state: "waiting" }), open({ how: "read" }), { running: false, words: "", waits: false }), "Waits for you");
});

test("what is away is asked again, and a key that is not taken leads to a new sign-in", () => {
  const pc = { known: true, away: true, name: "SHOP-PC" };
  assert.deepEqual(topWays(app({ computer: pc, arena: { known: true, refused: true } })), { again: true, signIn: true });
  assert.deepEqual(topWays(app({ arena: { known: true, refused: true } })), { again: false, signIn: true });
  assert.deepEqual(topWays(app({ arena: { known: true, away: true } })), { again: true, signIn: false });
});

test("nothing is said to go through Arena before Arena has answered", () => {
  const answers = (arena: App["arena"]) => arenaAnswers(app({ arena }));
  assert.equal(answers({ known: true }), true);
  for (const not of [{ known: false }, { known: true, unheard: true }, { known: true, away: true }, { known: true, refused: true }]) assert.equal(answers(not), false, JSON.stringify(not));
});

test("a kept chat is said to be on the computer alone only where Arena is seen to have none of it", () => {
  const pc = { known: true, away: true, name: "SHOP-PC" };
  const says = (arena: App["arena"]) => boxOf(app({ computer: pc, arena, can: [] }), row({ way: "kept" }), open({ how: "read", way: "kept" }), "ask").says!;
  // Both are away: where the chat is cannot be known.
  assert.equal(says({ known: true, away: true }), "SHOP-PC is away. What you write is kept here until it is back.");
  // Arena was not heard yet, or takes the key no more.
  assert.equal(says({ known: true, unheard: true }), "SHOP-PC is away. What you write is kept here until it is back.");
  assert.equal(says({ known: true, refused: true }), "SHOP-PC is away. What you write is kept here until it is back.");
  assert.match(says({ known: true }), /^This chat is on SHOP-PC only\./);
  assert.match(says({ known: false }), /^This chat is on SHOP-PC only\./);
});

test("why words did not go is said once, not again under what the box says already", () => {
  assert.equal(saidToo("Arena is away. What you write is kept here until it is back.", "Arena is away."), undefined);
  assert.equal(saidToo("Through Arena: no files, no commands.", "Arena is away."), "Arena is away.");
  assert.equal(saidToo(undefined, "Too long to send in one message."), "Too long to send in one message.");
  assert.equal(saidToo("Arena is away.", undefined), undefined);
});

test("a chat has the tab of its changes where there are some and the computer tells them", () => {
  const [all, files] = [app({ can: ["follow", "changes"] }), { files: { count: 3, added: 1, removed: 0 } }];
  assert.deepEqual(facesOf(all, row(files), open(), "chat"), ["chat", "changes", "about"]);
  const none = (a: App, r: Row, o: Open) => assert.deepEqual(facesOf(a, r, o, "chat"), ["chat", "about"]);
  none(all, row(), open());
  none(app(), row(files), open());
  none(all, row({ ...files, way: "arena" }), open({ way: "arena" }));
  none(all, row({ ...files, follow: false }), open({ how: "read" }));
  // It went away while they were looked at: the tab stays under the person's finger.
  assert.deepEqual(facesOf(app({ computer: { known: true, away: true }, can: [] }), row(files), open(), "changes"), ["chat", "changes", "about"]);
});
