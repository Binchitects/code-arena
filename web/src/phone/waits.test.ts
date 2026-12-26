import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { rowsOf, waitingOf } from "../queue.ts";
import { wordsOf } from "./waits.ts";

test("a waiting message says whose words it holds, and what became of it in words anybody understands", () => {
  const items = waitingOf([
    { id: 1, text: "a", after: true, phone: "Pixel 8" },
    { id: 2, text: "b", after: true, files: ["x.ts"] },
    { id: 3, text: "c", after: true, phone: "Pixel 8", again: true, files_gone: true },
  ]);
  const said = (pc?: string) => rowsOf(items).map((r) => wordsOf(r, items.find((i) => i.id === r.id), pc));
  assert.deepEqual(said("SHOP-PC"), ["From Pixel 8", "From SHOP-PC · 1 file", "From Pixel 8 · its files were lost · was cut off when Code Arena closed"]);
  // An Arena chat's queue is this phone's alone: nobody else's words are in it.
  assert.deepEqual(said(), ["", "1 file", "its files were lost · was cut off when Code Arena closed"]);
});

test("the protocol's own example of a queue says whose each row is", () => {
  const lines = readFileSync(new URL("../../../crates/ca-cli/tests/fixtures/phone/queue.jsonl", import.meta.url), "utf8").trim().split("\n").map((l) => JSON.parse(l));
  const { items } = lines.find((l) => l.way === "engine>page" && l.m.held === "yolo").m;
  assert.deepEqual(rowsOf(waitingOf(items)).map((r) => wordsOf(r, items[0], "SHOP-PC")), ["From Pixel 8"]);
});
