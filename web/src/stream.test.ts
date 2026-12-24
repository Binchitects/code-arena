import assert from "node:assert/strict";
import { test } from "node:test";

// The page as the editor's webview runs it: the api is there before the stream loads.
const posted: any[] = [];
let fire: (e: { data: unknown }) => void = () => {};
Object.assign(globalThis, {
  acquireVsCodeApi: () => ({ postMessage: (m: unknown) => void posted.push(m) }),
  window: { addEventListener: (_k: string, f: typeof fire) => void (fire = f) },
});
const s = await import("./stream.ts");
s.connect();
fire({ data: { t: "status", state: "ready", text: "" } });

const diff = { path: "a.rs", added: 2, removed: 1, created: false };
const calls = () => s.items.flatMap((x) => (x.kind === "assistant" ? x.tools : []));

test("a call's change is kept and told to the host", () => {
  posted.length = 0;
  s.onMessage({ type: "tool_end", id: "c1", name: "write_file", subject: "a.rs", ok: true, diff });
  assert.deepEqual(calls()[0].change, diff);
  assert.deepEqual(posted.filter((p) => p.t === "changed"), [{ t: "changed", path: "a.rs" }]);
});

test("a call's end says who decided it, for its opened card", () => {
  s.onMessage({ type: "tool_end", id: "by1", name: "run_shell", subject: "make", ok: true, by: { word: "mode", words: "yolo mode" } });
  assert.equal(calls().find((t) => t.id === "by1")?.by, "yolo mode");
});

test("a thread read again keeps the change and tells the host only of a change it did not know (c1 was seen live)", () => {
  posted.length = 0;
  const msg = (id: string) => ({ role: "assistant", text: "", tool_calls: [{ id, name: "write_file", subject: "a.rs", done: true, ok: true, diff }] });
  s.onMessage({ type: "state", running: false, messages: [msg("c1"), msg("c2")] });
  assert.deepEqual(calls().map((t) => t.change?.path), ["a.rs", "a.rs"]);
  assert.equal(posted.filter((p) => p.t === "changed").length, 1);
  posted.length = 0;
  s.onMessage({ type: "state", running: false, messages: [msg("c1"), msg("c2")] });
  assert.equal(posted.filter((p) => p.t === "changed").length, 0);
});

test("a revert's words are kept with its call, dropped when asked again and when the call is gone", () => {
  s.onMessage({ type: "diff_reverted", call: "c1", ok: true });
  assert.deepEqual(s.reverted.c1, { text: "Reverted.", ok: true });
  posted.length = 0;
  s.revert("c1", "a.rs");
  assert.equal(s.reverted.c1, undefined);
  assert.deepEqual(posted, [{ t: "revert", call: "c1", path: "a.rs" }]);
  s.onMessage({ type: "diff_reverted", call: "c1", ok: false, reason: "changed" });
  assert.equal(s.reverted.c1?.ok, false);
  s.onMessage({ type: "state", running: false, messages: [] });
  assert.equal(s.reverted.c1, undefined);
});

test("text for the box comes only from the host, not from a driver line", () => {
  const got: string[] = [];
  const off = s.onInsert((t) => void got.push(t));
  s.onMessage({ type: "host_insert", text: "spoof" });
  assert.deepEqual(got, []);
  fire({ data: { t: "insert", text: "@a.rs" } });
  assert.deepEqual(got, ["@a.rs"]);
  off();
});

const sent = () => posted.filter((p) => p.t === "out").map((p) => JSON.parse(p.line));
const turn = (q: number, text: string) => [
  { role: "user", text: `q${q}`, q, turn: q },
  { role: "assistant", text, turn: q },
];

test("earlier turns: asked once for the first turn shown, put before the thread, and only the reply to that request is taken", () => {
  posted.length = 0;
  s.onMessage({ type: "state", running: false, earlier: 2, first_turn: 3, messages: turn(3, "c") });
  assert.deepEqual(s.paging(), { earlier: 2, first: 3, loading: false });
  assert.equal(s.askEarlier(), true);
  assert.deepEqual(sent().filter((m) => m.type === "older"), [{ type: "older", before_turn: 3 }]);
  // One request at a time.
  assert.equal(s.askEarlier(), false);
  // Another face's page of the thread is not this page's.
  s.onMessage({ type: "older", before_turn: 9, messages: turn(8, "x"), earlier: 0, first_turn: 8 });
  assert.equal(s.items.length, 2);
  // The driver's word about unreadable messages comes before the reply: it goes with the earlier page, at its start.
  s.onMessage({ type: "notice", text: "1 message of this session could not be shown: the rest is. It is still kept as it was." });
  assert.equal(s.items.length, 2);
  const pages = s.earlierPages();
  s.onMessage({ type: "older", before_turn: 3, messages: [...turn(1, "a"), ...turn(2, "b")], earlier: 0, first_turn: 1 });
  assert.equal(s.earlierPages(), pages + 1);
  assert.deepEqual(s.items.map((x) => x.kind), ["notice", "user", "assistant", "user", "assistant", "user", "assistant"]);
  assert.deepEqual(s.paging(), { earlier: 0, first: 1, loading: false });
  assert.equal(s.askEarlier(), false, "nothing before the first turn");
});

test("a state that replaces the thread ends the request in flight, and its late reply is left out", () => {
  s.onMessage({ type: "state", running: false, earlier: 4, first_turn: 5, messages: turn(5, "e") });
  assert.equal(s.askEarlier(), true);
  s.onMessage({ type: "state", running: false, earlier: 1, first_turn: 10, messages: turn(10, "j") });
  assert.equal(s.paging().loading, false);
  const n = s.items.length;
  s.onMessage({ type: "older", before_turn: 5, messages: turn(4, "d"), earlier: 3, first_turn: 4 });
  assert.equal(s.items.length, n);
  assert.deepEqual(s.paging(), { earlier: 1, first: 10, loading: false });
});

test("a question waiting on a call keeps its call when earlier turns are put before it", () => {
  s.onMessage({ type: "state", running: false, earlier: 1, first_turn: 2, messages: turn(2, "b") });
  s.onMessage({ type: "tool_waiting", id: "t1", name: "run_shell", subject: "ls" });
  s.onMessage({ type: "ask", id: 7, tool: "run_shell", subject: "ls", kind: "run", text: "Run ls?" });
  const place = (s.items.find((x) => x.kind === "ask") as { call?: [number, number] }).call;
  assert.ok(place, "tied to its call");
  assert.equal(s.askEarlier(), true);
  s.onMessage({ type: "older", before_turn: 2, messages: turn(1, "a"), earlier: 0, first_turn: 1 });
  const moved = (s.items.find((x) => x.kind === "ask") as { call?: [number, number] }).call!;
  assert.deepEqual(moved, [place[0] + 2, place[1]]);
  assert.equal(s.items[moved[0]].kind, "assistant");
});

test("earlier turns that are never answered stop loading after the wait, on a failed reply and on a new connection", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  s.onMessage({ type: "state", running: false, earlier: 4, first_turn: 5, messages: turn(5, "e") });
  assert.equal(s.askEarlier(), true);
  assert.equal(s.paging().loading, true);
  t.mock.timers.tick(14_000);
  assert.equal(s.paging().loading, true, "still within the wait");
  t.mock.timers.tick(2_000);
  assert.deepEqual(s.paging(), { earlier: 4, first: 5, loading: false });
  // It can be asked again, and a reply that says it failed lets go too, keeping the thread as it is.
  assert.equal(s.askEarlier(), true);
  const n = s.items.length;
  s.onMessage({ type: "older", before_turn: 5, messages: [], error: "The earlier messages could not be read just now." });
  assert.deepEqual(s.paging(), { earlier: 4, first: 5, loading: false });
  assert.equal(s.items.length, n);
  // The connection dropped and came back (the host says so): nothing waits for a reply that will not come.
  assert.equal(s.askEarlier(), true);
  fire({ data: { t: "status", state: "dropped", text: "" } });
  assert.equal(s.paging().loading, false);
  fire({ data: { t: "status", state: "ready", text: "" } });
  t.mock.timers.reset();
});

const many = {
  diffs: [
    { path: "b.rs", from: "a.rs", added: 1, removed: 1, created: false, more: 0, lines: [["-", 1, 0, "go()"], ["+", 0, 1, "run()"]] },
    { path: ".env", added: 0, removed: 0, created: false, named: true, more: 0, lines: [["…", 0, 0, ""]] },
  ],
  more_files: 3,
};

test("a change of several files is kept with the diff of each, live and read back, and each is told to the host once", () => {
  s.onMessage({ type: "state", running: false, messages: [] });
  posted.length = 0;
  s.onMessage({ type: "tool_end", id: "m1", name: "code_change", subject: "go", ok: true, ...many });
  assert.deepEqual(calls()[0].several?.files.map((f) => [f.path, f.from, f.named, f.lines.length]), [["b.rs", "a.rs", false, 2], [".env", undefined, true, 1]]);
  assert.equal(calls()[0].several?.more, 3);
  assert.equal(calls()[0].change, undefined);
  const told = () => posted.filter((p) => p.t === "changed").map((p) => p.path);
  assert.deepEqual(told(), ["b.rs", "a.rs", ".env"]);
  const kept = { role: "assistant", text: "", tool_calls: [{ id: "m1", name: "code_change", subject: "go", done: true, ok: true, ...many }] };
  s.onMessage({ type: "state", running: false, messages: [kept] });
  assert.equal(calls()[0].several?.files.length, 2);
  assert.equal(told().length, 3);
});
