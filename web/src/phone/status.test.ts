import assert from "node:assert/strict";
import { test } from "node:test";
import type { App } from "./may.ts";
import type { Row } from "./rows.ts";
import { cellOf, countsOf, insteadArena, searchWords } from "./status.ts";

const app = (computer: App["computer"], arena: App["arena"] = {}) => ({ computer, arena });
const PC = { known: true, away: false, name: "SHOP-PC" };
const rows = ["working", "working", "waiting", "failed", "done"].map((state, i) => ({ row: `s:${i}`, state }) as Row);

test("the first cell names the computer, says when it is away, and is Arena's where there is no computer", () => {
  assert.deepEqual(cellOf(app(PC)), { sign: "remote", words: "SHOP-PC", away: false });
  assert.deepEqual(cellOf(app({ ...PC, away: true })), { sign: "debug-disconnect", words: "SHOP-PC away", away: true });
  // Not heard yet is not away.
  assert.equal(cellOf(app({ ...PC, name: "saras-notebook" })).words, "saras-notebook");
  assert.equal(cellOf(app({ known: true })).words, "The computer");
  assert.deepEqual(cellOf(app({ known: false }, { known: true })), { sign: "cloud", words: "Arena", away: false });
  assert.equal(cellOf(app({}, { known: true, away: true })).words, "Arena away");
});

test("only what was told is counted, and a kept copy tells nothing of now", () => {
  assert.deepEqual(countsOf(app(PC), { there: true, old: false, rows }), { running: 2, waits: 1 });
  for (const l of [{ there: false, old: false, rows }, { there: true, old: true, rows }]) assert.deepEqual(countsOf(app(PC), l), { running: 0, waits: 0 });
  assert.deepEqual(countsOf(app({ ...PC, away: true }), { there: true, old: false, rows }), { running: 0, waits: 0 });
});

test("the search says what it looks through", () => {
  const ARENA = { known: true, away: false };
  assert.equal(searchWords(app(PC, ARENA)), "Search SHOP-PC");
  assert.equal(searchWords(app({ ...PC, away: true }, ARENA)), "Search what is kept here");
  assert.equal(searchWords(app({}, ARENA)), "Search what is kept here");
  assert.equal(searchWords(app({}, { known: true, away: true })), "Search what is kept here");
  assert.deepEqual([insteadArena(app({ ...PC, away: true }, ARENA)), insteadArena(app(PC, ARENA)), insteadArena(app({}, ARENA))], [true, false, false]);
});
