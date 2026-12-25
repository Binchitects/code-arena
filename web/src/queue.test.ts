import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { INTO, QUEUE, RUNS_WITH, askMeanwhile, givenBack, knowsOf, moveOf, notesOf, otherKey, rowsOf, waitingOf, whenOf } from "./queue.ts";
import { type Item, lateCame, nowWaiting, tookIn } from "./thread.ts";

const items = [
  { id: 1, text: "into it", later: false },
  { id: 2, text: "then this", later: true, after: true, quote: "a part", files: [{}, {}] },
  { id: 3, text: "سلام", later: true, after: true, again: true, files_gone: true, attachments: [{ id: "a", name: "a.png" }] },
  { id: 4, text: "last", later: true, after: true },
];

test("the queue is what waits for the work to be over, in its order, each with what goes with it", () => {
  const rows = rowsOf(waitingOf(items));
  assert.deepEqual(rows.map((r) => r.text), ["then this", "سلام", "last"]);
  assert.deepEqual(rows.map(notesOf), ["a quote · 2 files", "attach its files again · was begun before", ""]);
  assert.deepEqual(rowsOf(waitingOf(undefined)), [], "a session of an older version says none");
});

test("a message is moved by naming the one it goes before", () => {
  const rows = rowsOf(waitingOf(items));
  assert.equal(moveOf(rows, 2, true), undefined);
  assert.deepEqual(moveOf(rows, 2, false), { id: 2, before: 4 });
  assert.deepEqual(moveOf(rows, 3, false), { id: 3, before: null });
  assert.deepEqual(moveOf(rows, 4, true), { id: 4, before: 3 });
  assert.equal(moveOf(rows, 4, false), undefined);
  assert.equal(moveOf(rows, 9, true), undefined);
});

test("Enter goes the way the setting says and the other key the other; at rest a message is sent as ever", () => {
  const at = (running: boolean, queues: boolean, any = false) => [false, true].map((o) => whenOf({ knows: true, running, queues, any }, o));
  assert.deepEqual(at(false, false), [undefined, undefined]);
  assert.deepEqual(at(false, true), [undefined, undefined]);
  assert.deepEqual(at(true, false), ["now", "after"]);
  assert.deepEqual(at(true, true), ["after", "now"]);
  assert.deepEqual(at(false, false, true), [undefined, "after"], "behind what a held queue holds");
  assert.equal(otherKey("Linux x86_64"), "Ctrl+Enter");
  assert.equal(otherKey("MacIntel"), "Cmd+Enter");
  assert.equal(askMeanwhile(false, "Ctrl+Enter"), "Enter: into this run · Ctrl+Enter: queue");
  assert.equal(askMeanwhile(true, "Cmd+Enter"), "Enter: queue · Cmd+Enter: into this run");
});

test("a program from before the queue is offered the one way it has", () => {
  let knows = knowsOf(false, { type: "state" });
  assert.equal(knows, false);
  assert.deepEqual([false, true].map((o) => whenOf({ knows, running: true, queues: false, any: false }, o)), [undefined, undefined]);
  assert.equal(askMeanwhile(false, "Ctrl+Enter", knows), "Enter: into this run");
  knows = knowsOf(knows, { type: "state", while_working: "steer" });
  assert.equal(knowsOf(knows, { type: "status" }), true, "said once, it holds");
  assert.equal(knowsOf(knows, { type: "state" }), false, "until another program's state");
});

test("words refused come back after what is typed since, and not twice", () => {
  assert.equal(givenBack("", "a"), "a");
  assert.equal(givenBack("b", "a"), "b\n\na");
  assert.equal(givenBack("a ", "a"), "a ");
  assert.equal(givenBack("b", ""), "b");
});

test("the thread shows what waits for the running answer, until it is read, removed or its turn begins", () => {
  const l: Item[] = [{ kind: "user", text: "first", q: 1 }];
  nowWaiting(l, waitingOf(items.slice(0, 2)), true);
  const seen = () => l.map((x) => (x.kind === "queued" ? `${x.text}${x.waits ? " waits" : ""}` : x.kind));
  assert.deepEqual(seen(), ["user", "into it waits"], "a page that came late");
  // One of the queue sent into this run after all, and the first one's words changed elsewhere.
  nowWaiting(l, waitingOf([{ id: 1, text: "into it, too", later: false }, { id: 2, text: "then this", later: false }]), false, new Set([2]));
  assert.deepEqual(seen(), ["user", "into it, too waits", "then this waits"]);
  // Read: it stays, as sent meanwhile. What the list then leaves out is not taken for removed.
  tookIn(l, { type: "took_in", id: 1, text: "into it, too" });
  nowWaiting(l, waitingOf([{ id: 2, text: "then this", later: false }]), false);
  assert.deepEqual(seen(), ["user", "into it, too", "then this waits"]);
  // Removed, here or in another face; a card after it keeps its call's place.
  l.push({ kind: "ask", id: 1, call: [4, 0] } as unknown as Item);
  nowWaiting(l, [], false);
  assert.deepEqual(seen(), ["user", "into it, too", "ask"]);
  assert.deepEqual((l[2] as { call?: [number, number] }).call, [3, 0]);
  // Not known here, and not of the queue before: it is told by its own `queued`.
  nowWaiting(l, waitingOf([{ id: 7, text: "x", later: false }]), false);
  assert.equal(l.length, 3);
  // Too late for the answer: its question takes its place.
  l.push({ kind: "queued", id: 8, text: "late", waits: true });
  lateCame(l, { type: "user", late: true, queued: [8], text: "late" });
  assert.equal(l.length, 3);
});

test("the page and the window call the two ways the same", () => {
  const at = new URL("../../crates/ca-native/src/agent/queue_bar.rs", import.meta.url);
  if (!existsSync(at)) return; // the page built apart from the program's sources
  const rust = readFileSync(at, "utf8").replace(/\\\r?\n\s*/g, "");
  for (const words of [INTO, QUEUE, RUNS_WITH]) assert.ok(rust.includes(`"${words}"`), words);
});
