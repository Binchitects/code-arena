import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, beforeEach, test } from "node:test";

// The page as the app runs it: the shell gives it a channel, over which the engine speaks.
const said: any[] = [];
let fire: (e: any) => void = () => {};
Object.assign(globalThis, { window: { addEventListener: (_k: string, f: typeof fire) => void (fire = f) } });
const port: any = { postMessage: (l: string) => void said.push(JSON.parse(l)), onmessage: null };
const past = { entries: [{ state: null as unknown, hash: "" }], at: 0, get state() { return this.entries[this.at]!.state; },
  pushState(state: unknown, _t: string, hash: string) { this.entries.splice(++this.at, Infinity, { state, hash }); },
  replaceState(state: unknown, _t: string, hash: string) { this.entries[this.at] = { state, hash }; },
  go(by: number) { this.at += by; nav.moved(this.entries[this.at]!.hash); } };

const p = await import("./phone.ts");
const { items, session } = await import("../stream.ts");
const { modelLine, windowLine } = await import("../window.ts");
const nav = p.start(past, "");
fire({ data: "port", ports: [port] });
fire({ data: "port", ports: [{ postMessage: () => assert.fail("another channel is nobody's") }] });

const hear = (...lines: object[]) => port.onmessage({ data: lines.map((l) => JSON.stringify(l)).join("\n") + "\n" });
const of = (type: string) => said.filter((m) => m.type === type);
const come = () => new Promise((f) => setTimeout(f, 0));

const state = (more = {}) => ({ type: "app_state", computer: { known: true, away: false, name: "SHOP-PC" }, arena: { known: true, away: false }, computers: [], can: ["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows"], rights: ["look", "answer", "work"], version: "2.13.0", ...more });
const row = (row: string, more = {}) => ({ row, kind: "chat", state: "idle", title: `The ${row}`, folder: "/shop", updated: 5, way: "computer", follow: true, write: true, ...more });
const first = (...rows: object[]) => ({ type: "phone_list", part: "first", rows, at: 9 });
const user = (text: string, q: number) => ({ role: "user", text, turn: q, q });
const says = (text: string, turn: number, more = {}) => ({ role: "assistant", text, turn, ...more });
const texts = () => items.map((x: any) => (x.kind === "assistant" ? `A:${x.text}` : x.kind === "ask" ? `ask:${x.id}:${x.answer ?? ""}` : `${x.kind}:${x.text}`));

/** The open row, with its thread said by the session. */
function followed(name = "s:1", more = {}) {
  p.goTo({ at: "chat", row: name });
  hear({ type: "phone_follow", row: name, write: true }, { type: "state", row: name, mode: "ask", running: false, messages: [user("Hello", 1), says("Hi.", 1, { ended: "done" })], queued: [], while_working: "queue", ...more });
}

after(() => p.notes().forEach((n) => p.unnote(n.id)));

beforeEach(() => {
  while (past.at > 0) past.go(-1);
  hear(state(), first(row("s:1"), row("s:2"), row("c:1", { way: "arena", folder: undefined })));
  for (const n of p.notes()) p.unnote(n.id);
  for (const r of Object.keys(p.boxes)) p.setBoxes(r, undefined as never);
  said.length = 0;
});

test("the page says that it is there, once the channel is", () => {
  assert.equal(p.there(), true);
  assert.deepEqual(p.list.rows.map((r) => r.row), ["c:1", "s:1", "s:2"]);
});

test("a chat that is opened is followed, and left with its screen; its other screens keep it", () => {
  followed();
  assert.deepEqual(of("phone_follow").map((m) => m.row), ["s:1"]);
  assert.deepEqual(texts(), ["user:Hello", "A:Hi."]);
  p.goTo({ at: "changes", row: "s:1" });
  p.goBack();
  assert.equal(of("phone_leave").length, 0);
  assert.equal(of("phone_follow").length, 1);
  p.goBack();
  assert.equal(of("phone_leave").length, 1);
  assert.deepEqual(texts(), []);
});

test("what still comes of the chat before is not put into the one on the screen", () => {
  followed("s:1");
  p.goBack();
  followed("s:2");
  hear({ type: "text", row: "s:1", delta: "Not here" }, { type: "user", row: "s:1", text: "Nor this", q: 2 });
  assert.deepEqual(texts(), ["user:Hello", "A:Hi."]);
});

test("a state in the middle of an answer and the words after it are there once", async () => {
  followed();
  hear({ type: "user", row: "s:1", text: "Go", q: 2 }, { type: "turn_start", row: "s:1", at: 100 }, { type: "text", row: "s:1", delta: "One " });
  await come();
  hear({ type: "behind", row: "s:1" });
  assert.deepEqual(of("state"), [{ type: "state", row: "s:1" }]);
  hear({ type: "state", row: "s:1", mode: "ask", running: true, turn_started_at: 100, messages: [user("Hello", 1), says("Hi.", 1), user("Go", 2), says("One ", 2)] }, { type: "text", row: "s:1", delta: "two." });
  await come();
  assert.deepEqual(texts(), ["user:Hello", "A:Hi.", "user:Go", "A:One two."]);
});

test("words leave the box only at took, user, queued or deferred", () => {
  followed();
  for (const type of ["took", "user", "queued", "deferred"]) {
    p.write("s:1", `Fix ${type}`);
    p.sendTo("s:1", "now");
    const { key, text } = of("phone_send").at(-1);
    assert.equal(text, `Fix ${type}`);
    hear({ type: "text", row: "s:1", delta: "x" });
    assert.equal(p.boxFor("s:1").text, `Fix ${type}`);
    hear({ type, row: "s:1", key, text, of: "phone_send" });
    assert.equal(p.boxFor("s:1").text, "", type);
  }
});

test("words that were refused stand in the box, with why", () => {
  followed();
  p.write("s:1", "/mode plan");
  p.sendTo("s:1", "after");
  assert.equal(of("phone_send")[0].when, "after");
  hear({ type: "refused", row: "s:1", of: "phone_send", key: of("phone_send")[0].key, reason: "Do that on the computer." });
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").said], ["/mode plan", "Do that on the computer."]);
});

test("words of more than 64 KB do not go out", () => {
  followed();
  p.write("s:1", "a".repeat(65_537));
  p.sendTo("s:1", "now");
  assert.equal(of("phone_send").length, 0);
  assert.match(p.boxFor("s:1").said!, /Too long/);
});

test("a note with the words' own number, row and key puts them back into the box, though another chat is open by now", () => {
  followed();
  p.write("s:1", "A long one");
  p.sendTo("s:1", "now");
  const { key } = of("phone_send")[0];
  p.goBack();
  followed("s:2");
  hear({ type: "app_note", n: 4, row: "s:1", key, of: "phone_send", text: "That was too long for the app, and nothing of it was sent." });
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").said], ["A long one", "That was too long for the app, and nothing of it was sent."]);
  assert.deepEqual(p.notes(), []);
});

test("New's words stand in its box until the chat is there, and come back with why it is not", () => {
  p.goTab("new");
  p.setFresh({ kind: "task", folder: "/shop", edits: true });
  p.write(p.NEW, "Tidy up");
  p.begin(false);
  const m = of("phone_new")[0];
  assert.deepEqual([m.folder, m.kind, m.text, m.edits], ["/shop", "task", "Tidy up", true]);
  hear({ type: "phone_new", key: m.key, error: "This folder is not trusted on the computer." });
  assert.deepEqual([p.boxFor(p.NEW).text, p.boxFor(p.NEW).said], ["Tidy up", "This folder is not trusted on the computer."]);
  p.begin(false);
  assert.equal(of("phone_new")[1].key, m.key);
  hear({ type: "phone_new", key: m.key, row: "s:2" });
  assert.equal(p.boxFor(p.NEW).text, "");
  assert.deepEqual(p.screen(), { at: "chat", row: "s:2" });
  assert.deepEqual(past.entries.map((e) => e.hash), ["#work", "#chat/s%3A2"]);
});

test("a chat of Arena's refused with 'Arena is away.' is followed again when the list says way: arena", async () => {
  hear({ type: "phone_list", part: "change", rows: [row("c:1", { way: "kept", folder: undefined })], at: 9 });
  hear({ type: "phone_list", part: "change", rows: [row("c:1", { way: "arena", folder: undefined })], at: 9 });
  p.goTo({ at: "chat", row: "c:1" });
  assert.equal(of("phone_follow").length, 1);
  hear({ type: "app_note", of: "phone_follow", row: "c:1", text: "Arena is away." });
  // What can be read is, and the words say why no more is there.
  const read = of("phone_thread")[0];
  hear({ type: "phone_thread", n: read.n, row: "c:1", way: "kept", messages: [user("Kept", 1)], at: 5 });
  await come();
  assert.deepEqual([texts(), p.open()!.why, p.open()!.how], [["user:Kept"], "Arena is away.", "read"]);
  p.write("c:1", "And now?");
  p.sendTo("c:1", "now");
  hear({ type: "app_note", of: "phone_send", row: "c:1", key: of("phone_send")[0].key, text: "Arena is away." });
  assert.equal(p.boxFor("c:1").text, "And now?");
  hear({ type: "phone_list", part: "change", rows: [row("c:1", { way: "arena", folder: undefined, updated: 6 })], at: 10 });
  assert.equal(of("phone_follow").length, 2);
});

test("a question that waits for a yes leads to the shell's own sheet, and to nothing else", () => {
  followed();
  hear({ type: "phone_ask", row: "s:1", id: "turn:7", tool: "run_shell", subject: "npm test", title: "Run a command?" });
  hear({ type: "phone_ask", row: "s:1", id: "turn:7", tool: "run_shell", subject: "npm test", title: "Run a command?" });
  assert.deepEqual(texts().at(-1), "ask:turn:7:");
  assert.equal(items.filter((x) => x.kind === "ask").length, 1);
  p.openQuestion("s:1", "turn:7");
  assert.deepEqual(said.at(-1), { type: "page_open", what: "ask", row: "s:1", id: "turn:7" });
  hear({ type: "answered", row: "s:1", id: "turn:7", answer: "yes", by: "Pixel 8" });
  assert.deepEqual(texts().at(-1), "ask:turn:7:yes");
  assert.ok(!said.some((m) => /answer/.test(m.type)));
});

test("a picture of the computer's screen waits there: its card says so, and that it can only be denied here", () => {
  followed();
  hear({ type: "phone_ask", row: "s:1", id: "turn:8", tool: "screenshot", subject: "the whole screen", title: "Take a picture of your screen and show it to the model?", computer_only: true });
  hear({ type: "phone_ask", row: "s:1", id: "turn:9", tool: "run_shell", subject: "ls", title: "Run a command?" });
  assert.deepEqual(items.flatMap((x) => (x.kind === "ask" ? [x.computerOnly === true] : [])).slice(-2), [true, false]);
});

test("after a fault of the engine the page says again that it is there, follows its chat again and keeps the words", () => {
  followed();
  p.write("s:1", "On its way");
  p.sendTo("s:1", "now");
  said.length = 0;
  hear({ type: "app_note", text: p.FAULT });
  assert.equal(of("page_ready").length, 1);
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").sent], ["On its way", undefined]);
  hear(state(), first(row("s:1"), row("s:2")));
  assert.deepEqual(of("phone_follow").map((m) => m.row), ["s:1"]);
});

test("an engine that stopped is told that the page is there once it says by itself how things stand, and words on their way stand in the box", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  followed();
  p.write("s:1", "On its way");
  p.sendTo("s:1", "now");
  said.length = 0;
  hear({ type: "app_note", text: p.DOWN });
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").sent], ["On its way", undefined]);
  // Nothing hears while it is down: nothing is guessed, and nothing said into the dark.
  t.mock.timers.tick(30_000);
  assert.equal(of("page_ready").length, 0);
  // "Start again" was pressed on the shell's screen: its first word of itself is the sign. What was on the screen is asked for.
  hear(state());
  assert.deepEqual(said.map((m) => m.type), ["page_draft", "page_ready", "phone_follow"]);
  // The answer to that is no second sign.
  hear(state(), first(row("s:1"), row("s:2")));
  assert.deepEqual(of("phone_follow").map((m) => m.row), ["s:1"]);
  t.mock.timers.tick(30_000);
  assert.equal(of("page_ready").length, 1);
  // The same words go under their first name: taken once, if they had arrived.
  const before = of("phone_send").length;
  hear({ type: "phone_follow", row: "s:1", write: true }, { type: "state", row: "s:1", mode: "ask", running: false, messages: [], queued: [] });
  p.sendTo("s:1", "now");
  assert.equal(of("phone_send").length, before + 1);
});

test("words sent to an engine that stopped are not left as on their way for ever: they stand in the box when it is heard again", () => {
  followed();
  hear({ type: "app_note", text: p.DOWN });
  p.write("s:1", "Into the dark");
  p.sendTo("s:1", "now");
  const { key } = of("phone_send").at(-1)!;
  assert.equal(p.boxFor("s:1").sent?.key, key);
  // It was started again: it knows nothing of them, and says nothing of them.
  hear(state(), first(row("s:1")));
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").sent], ["Into the dark", undefined]);
  hear({ type: "phone_follow", row: "s:1", write: true }, { type: "state", row: "s:1", mode: "ask", running: false, messages: [], queued: [] });
  p.sendTo("s:1", "now");
  assert.equal(of("phone_send").at(-1)!.key, key);
  // Had the first ones arrived after all, the word of it takes them out of the box.
  hear({ type: "took", row: "s:1", key });
  assert.equal(p.boxFor("s:1").text, "");
  // Later states of the app give nothing back that is on its way.
  p.write("s:1", "Next");
  p.sendTo("s:1", "now");
  hear(state());
  assert.equal(p.boxFor("s:1").sent?.text, "Next");
});

test("the two sentences of a fault are the engine's own, letter for letter", () => {
  const words = readFileSync(new URL("../../../crates/ca-phone/src/words/mod.rs", import.meta.url), "utf8");
  const of = (name: string) => new RegExp(`pub const ${name}: &str = "([^"]*)";`).exec(words)?.[1];
  assert.equal(p.FAULT, of("FAULT"));
  assert.equal(p.DOWN, of("DOWN"));
});

test("what was asked and did not come says so in words, never with an empty reason", async () => {
  const asked = p.ask({ type: "phone_find", words: "coupon" });
  hear({ type: "app_note", text: p.FAULT });
  const m = await asked;
  assert.equal(m.type, "app_note");
  assert.ok(String(m.text).trim().length > 10, JSON.stringify(m));
  hear(state(), first(row("s:1")));
});

test("a computer that goes away while it works: the words stay on the screen, and are fetched whole when it is back", () => {
  followed("s:1", { running: true, turn_started_at: 100, now: 200 });
  hear(state({ computer: { known: true, away: true, since: 1000, name: "SHOP-PC" }, can: [], rights: [] }));
  hear({ type: "phone_list", part: "change", rows: [row("s:1", { way: "arena" })], at: 9 });
  assert.equal(p.open()!.lost, 1000);
  assert.deepEqual(texts(), ["user:Hello", "A:Hi."]);
  assert.equal(of("phone_follow").length, 1);
  hear(state(), { type: "phone_list", part: "change", rows: [row("s:1")], at: 9 });
  assert.equal(of("phone_follow").length, 2);
  assert.equal(p.open()!.lost, undefined);
});

test("a chat at rest goes on through Arena when the computer is away", () => {
  followed();
  hear(state({ computer: { known: true, away: true, since: 1000, name: "SHOP-PC" }, can: [], rights: [] }), { type: "phone_list", part: "change", rows: [row("s:1", { way: "arena" })], at: 9 });
  assert.equal(of("phone_follow").length, 2);
});

test("a run the computer does not tell of any more is not shown as working, and is followed again only when the list says it can be again", () => {
  followed("s:1", { running: true, turn_started_at: 100, now: 200 });
  assert.equal(session.running, true);
  hear({ type: "phone_leave", row: "s:1", why: "It was closed on SHOP-PC." });
  assert.deepEqual([p.open()!.how, p.open()!.why, session.running, p.turn()], ["read", "It was closed on SHOP-PC.", false, undefined]);
  // What the computer closed is not opened there again by a list that merely changed.
  hear({ type: "phone_list", part: "change", rows: [row("s:1", { state: "working", title: "Another name" })], at: 9 });
  assert.equal(of("phone_follow").length, 1);
  // The list says it cannot be followed, and later that it can: then it is.
  hear({ type: "phone_list", part: "change", rows: [row("s:1", { follow: false, write: false, open: "terminal" })], at: 10 });
  hear({ type: "phone_list", part: "change", rows: [row("s:1", { state: "working" })], at: 11 });
  assert.equal(of("phone_follow").length, 2);
});

test("words whose line broke are in the box with why; a late word that they arrived takes them out, and a late no changes nothing", () => {
  followed();
  p.write("s:1", "Once");
  p.sendTo("s:1", "now");
  const { key } = of("phone_send")[0];
  hear({ type: "app_note", row: "s:1", key, of: "phone_send", text: "The line to SHOP-PC broke before it answered: it is not known whether this was done." });
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").sent], ["Once", undefined]);
  assert.match(p.boxFor("s:1").said!, /not known/);
  // Sent again, the same words go under the same name: the session takes them once.
  p.sendTo("s:1", "now");
  assert.deepEqual(of("phone_send").map((m) => m.key), [key, key]);
  hear({ type: "took", row: "s:1", key }, { type: "took", row: "s:1", key });
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").said], ["", undefined]);
  p.write("s:1", "Another");
  hear({ type: "refused", row: "s:1", of: "phone_send", key, reason: "Too late." });
  assert.deepEqual([p.boxFor("s:1").text, p.boxFor("s:1").said], ["Another", undefined]);
  assert.deepEqual(p.notes(), []);
});

test("Stop names the turn that runs", () => {
  followed("s:1", { running: true, turn_started_at: 1798230300000 });
  p.stop();
  assert.deepEqual(of("phone_stop"), [{ type: "phone_stop", row: "s:1", turn: 1798230300000 }]);
  hear({ type: "turn_end", row: "s:1", ok: false, stopped: true, ms: 900 });
  assert.equal(session.running, false);
  p.stop();
  assert.equal(of("phone_stop").length, 1);
});

test("earlier messages come before the first ones, by the thread's own mark", async () => {
  followed("s:1", { earlier: 4, first_turn: 5 });
  p.loadEarlier();
  p.loadEarlier();
  const [m, ...more] = of("phone_thread");
  assert.deepEqual([m.before, more.length], ["5", 0]);
  hear({ type: "phone_thread", n: m.n, row: "s:1", way: "computer", messages: [user("Before", 4), says("Yes.", 4, { ended: "done" })], at: 1 });
  await come();
  assert.deepEqual(texts(), ["user:Before", "A:Yes.", "user:Hello", "A:Hi."]);
  assert.equal(p.earlier.before, undefined);
});

test("an answer of Arena's that broke off is said over the box, once", () => {
  p.goTo({ at: "chat", row: "c:1" });
  hear({ type: "phone_follow", row: "c:1", write: true }, { type: "state", row: "c:1", mode: "chat", running: true, turn_started_at: 1, messages: [user("Why?", 1)] });
  hear({ type: "text", row: "c:1", delta: "Because" }, { type: "turn_end", row: "c:1", ok: false, error: "The answer was cut off." }, { type: "arena_state", row: "c:1", state: "cut", text: "The answer was cut off.", write: false, again: true, keep: true });
  assert.deepEqual(texts(), ["user:Why?", "A:Because"]);
  assert.deepEqual([p.open()!.arena!.text, p.open()!.arena!.keep], ["The answer was cut off.", true]);
});

test("a chat that has a session now keeps its screen, its address and its words", () => {
  p.goTo({ at: "chat", row: "c:1" });
  p.write("c:1", "Half a");
  hear({ type: "phone_list", part: "change", rows: [row("s:9", { was: "c:1" })], gone: ["c:1"], at: 9 });
  assert.deepEqual([p.open()!.row, p.boxFor("c:1").text, p.boxFor("s:9").text], ["s:9", "Half a", "Half a"]);
  assert.equal(past.entries[past.at]!.hash, "#chat/s%3A9");
});

test("the model and its window are the session's as it says them, on a phone that follows a chat", () => {
  const says = (model: string, size: number, tokens: number, used = 9000) => ({ context: { used, size, compact_at: 80, model, from: "gateway" }, compact: { at: 80, tokens } });
  followed("s:1", { model: "large", ...says("large", 1_000_000, 200_000) });
  const shown = () => [modelLine(session.context, session.model, session.running), windowLine(session.context!, session.compact)];
  assert.deepEqual(shown(), ["large", "9K of 1M tokens · compacts at 20%"]);
  // Changed on the computer, while an answer runs and after it.
  hear({ type: "turn_start", row: "s:1", at: 1 }, { type: "status", row: "s:1", model: "small", mode: "ask", running: true, compact: { at: 80, tokens: 200_000 } });
  hear({ type: "step_end", row: "s:1", context: { used: 12_000, size: 1_000_000, compact_at: 80, model: "large", from: "gateway" } });
  assert.deepEqual(shown(), ["large, then small", "12K of 1M tokens · compacts at 20%"]);
  hear({ type: "turn_end", row: "s:1", ok: true, ms: 5 }, { type: "status", row: "s:1", model: "small", mode: "ask", running: false, ...says("small", 256_000, 200_000) });
  assert.deepEqual(shown(), ["small", "9K of 256K tokens · compacts at 78%"]);
});
