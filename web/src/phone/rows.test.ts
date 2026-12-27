import assert from "node:assert/strict";
import { test } from "node:test";
import { type List, NONE, type Row, days, firstWords, folderName, groups, nameOf, newest, saidOf, screenOfRow, taken, whatOf } from "./rows.ts";
import { lastsLong } from "./when.ts";

const NOW = new Date(2026, 11, 26, 15, 0).getTime();
const DAY = 86_400_000;
const row = (row: string, updated: number, more: Partial<Row> = {}): Row => ({ row, kind: "chat", state: "done", title: row, updated, way: "computer", follow: true, write: true, ...more });
const names = (l: List) => l.rows.map((r) => r.row);

test("what waits stands first, then what works and what went wrong, then the newest", () => {
  const l = taken(NONE, { part: "first", rows: [row("s:a", 1), row("s:b", 5), row("s:w", 2, { state: "waiting" }), row("s:f", 9, { state: "failed", seen: true }), row("s:g", 3, { state: "interrupted" }), row("s:r", 1, { state: "working" })], at: 7 });
  assert.deepEqual(names(l), ["s:w", "s:r", "s:g", "s:f", "s:b", "s:a"]);
  assert.equal(l.at, 7);
});

test("a list told anew does not shrink before the rest of it came", () => {
  let l = taken(NONE, { part: "first", rows: [row("s:9", 9), row("s:8", 8)], after: "2" });
  l = taken(l, { part: "next", rows: [row("s:7", 7), row("s:6", 6)], after: "4" });
  l = taken(l, { part: "next", rows: [row("s:5", 5)] });
  // Anew, and s:8 and s:6 are not there any more.
  l = taken(l, { part: "first", rows: [row("s:9", 9), row("s:7", 7)], after: "2" });
  assert.deepEqual(names(l), ["s:9", "s:7", "s:6", "s:5"]);
  assert.deepEqual(l.before, ["s:6", "s:5"]);
  l = taken(l, { part: "next", rows: [row("s:5", 5)] });
  assert.deepEqual(names(l), ["s:9", "s:7", "s:5"]);
  assert.deepEqual(l.before, []);
});

test("a chat that has a session now is one row under its new name, and the old name leads to it", () => {
  let l = taken(NONE, { part: "first", rows: [row("c:1", 5, { way: "arena" })] });
  l = taken(l, { part: "change", rows: [row("s:1", 6, { was: "c:1" })], gone: ["c:1"] });
  assert.deepEqual(names(l), ["s:1"]);
  assert.equal(nameOf(l, "c:1"), "s:1");
  assert.equal(nameOf(l, "s:other"), "s:other");
});

test("a change keeps what comes after, and takes away what is gone", () => {
  let l = taken(NONE, { part: "first", rows: [row("s:1", 5), row("s:2", 4)], after: "2", at: 1 });
  l = taken(l, { part: "change", rows: [row("s:2", 9)], gone: ["s:1"], at: 2 });
  assert.deepEqual([names(l), l.after, l.at, l.old], [["s:2"], "2", 2, false]);
  l = taken(l, { part: "change", rows: [], old: true, at: 2 });
  assert.equal(l.old, true);
});

test("Work has what waits, what runs and what ended today; a failure that was looked at is not under Needs you", () => {
  const g = groups([
    row("s:w", NOW, { state: "waiting" }), row("s:f", NOW - 3 * DAY, { state: "failed" }), row("s:g", NOW, { state: "failed", seen: true }),
    row("s:r", NOW, { state: "working" }), row("s:d", NOW - 1000), row("s:o", NOW - DAY),
  ], NOW);
  assert.deepEqual([g.needs, g.running, g.finished].map((l) => l.map((r) => r.row)), [["s:w", "s:f"], ["s:r"], ["s:g", "s:d"]]);
});

test("History is by day, the newest first, whatever a row's state", () => {
  const d = days([row("s:old", NOW - 400 * DAY), row("s:y", NOW - DAY), row("s:t", NOW), row("s:m", NOW - 3 * DAY, { state: "waiting" })], NOW);
  assert.deepEqual(d.map((x) => [x.day, x.rows.map((r) => r.row)]), [["Today", ["s:t"]], ["Yesterday", ["s:y"]], ["Wednesday", ["s:m"]], ["21 Nov 2025", ["s:old"]]]);
});

test("a folder is called by its last name, on Windows too", () => {
  assert.deepEqual(["/home/sara/shop", "C:\\work\\shop\\", undefined, "/"].map(folderName), ["shop", "shop", "Arena", "/"]);
});

test("an answer's first line stands on the list without its Markdown", () => {
  assert.equal(firstWords("## What I found"), "What I found");
  assert.equal(firstWords("The **total** is in `src/basket.ts`, see [the rules](https://x.example/a)."), "The total is in src/basket.ts, see the rules.");
  assert.equal(firstWords("2 * 3 is 6, and a_b stays"), "2 * 3 is 6, and a_b stays");
});

test("a sub-agent's row opens what it did, every other one its chat", () => {
  assert.deepEqual(screenOfRow(row("j:sub-agent:7f3a/yours-1", NOW, { kind: "sub-agent" })), { at: "task", row: "j:sub-agent:7f3a/yours-1", id: "yours-1" });
  assert.deepEqual(screenOfRow(row("s:7f3a", NOW)), { at: "chat", row: "s:7f3a" });
  assert.deepEqual(screenOfRow(row("j:schedule:nightly:1", NOW, { kind: "schedule" })), { at: "chat", row: "j:schedule:nightly:1" });
});

test("a task the person began is not called a sub-agent", () => {
  assert.equal(whatOf(row("j:sub-agent:7f3a/yours-1798-1", NOW, { kind: "sub-agent" })), "Background task");
  assert.equal(whatOf(row("j:sub-agent:7f3a/c51", NOW, { kind: "sub-agent" })), "Sub-agent");
  assert.equal(whatOf(row("s:7f3a", NOW)), "");
});

test("a row is read out as one sentence: what it is, how it stands, where, and since when", () => {
  assert.equal(saidOf(row("s:1", 1, { title: "Fix the basket's total", state: "waiting", now: "Asks to run npm test", folder: "/home/sara/shop" }), "4 minutes"), "Fix the basket's total, asks to run npm test, shop, 4 minutes");
  assert.equal(saidOf(row("j:1", 1, { title: "nightly", kind: "schedule", state: "failed", folder: "/a/shop", files: { count: 2, added: 1, removed: 0 } }), "05:06"), "nightly, failed, schedule, shop, 2 files changed, 05:06");
  assert.deepEqual([lastsLong(0, 4 * 60_000), lastsLong(0, 60_000), lastsLong(0, 2 * 3_600_000), lastsLong(0, 10), lastsLong(0, 2 * DAY)], ["4 minutes", "1 minute", "2 hours", "now", "2 days"]);
});

test("the newest few are to go on with, whatever their state", () => {
  assert.deepEqual(newest([row("s:1", 1), row("s:4", 4, { state: "failed" }), row("s:2", 2), row("s:3", 3)], 3).map((r) => r.row), ["s:4", "s:3", "s:2"]);
});
