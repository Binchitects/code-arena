import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { summary } from "../calls.ts";
import type { Item } from "../thread.ts";
import { itemsOf, openAsBefore, usedOf } from "./kept.ts";

const kinds = (l: Item[]) => l.map((x) => x.kind);

test("a thread as the engine tells it is the page's own: its calls are over by what they say, a mark stands in its place", () => {
  const l = itemsOf(
    [
      { role: "mark", text: "2 earlier turns were made shorter here." },
      { role: "user", text: "The files are here.", typed: "Fix it", turn: 4, q: 4 },
      { role: "assistant", text: "I look.", turn: 4, tool_calls: [{ id: "c1", name: "run_shell", subject: "npm test", ok: false, status: "failed", text: "Exit code 1" }, { id: "c2", name: "edit_file", subject: "a.ts", ok: true, status: "done", text: "Changed.", diff: { path: "a.ts", added: 2, removed: 1 } }] },
      { role: "tool", text: "left alone", turn: 4 },
      { role: "assistant", text: "Done.", turn: 4, ended: "done", usage: { input: 5, output: 2, ms: 41_000 } },
    ],
    false,
  );
  assert.deepEqual(kinds(l), ["notice", "user", "assistant"]);
  assert.equal((l[1] as any).text, "Fix it");
  const a = l[2] as Extract<Item, { kind: "assistant" }>;
  assert.deepEqual([a.text, summary(a.tools), a.tools[1]!.change?.added, a.usage?.ms], ["I look.\n\nDone.", "Ran 1 command, edited a.ts · 1 failed", 2, 41_000]);
});

test("in a turn that runs a call with no result still runs; in one that ended it was interrupted", () => {
  const m = [{ role: "assistant", text: "", turn: 1, tool_calls: [{ id: "c1", name: "run_shell", subject: "make" }] }];
  const status = (running: boolean) => (itemsOf(m, running)[0] as any).tools[0].status;
  assert.deepEqual([status(true), status(false)], [undefined, "skipped"]);
});

test("a part of an answer from Arena says why it broke off, and one that is not in Arena is an answer", () => {
  const l = itemsOf([{ role: "assistant", text: "Because", ended: "interrupted", error: "The answer was cut off." }, { role: "mark", text: "x" }, { role: "assistant", text: "Whole", ended: "beside" }], false);
  assert.deepEqual(l.map((x) => (x as any).text), ["Because", "The answer was cut off.", "x", "Whole"]);
});

test("calls opened by hand stay open when the thread is read again", () => {
  const m = [{ role: "assistant", text: "a", tool_calls: [{ id: "c1", name: "read_file", text: "" }] }];
  const was = itemsOf(m, false);
  (was[0] as any).open = true;
  assert.equal((openAsBefore(was, itemsOf(m, false))[0] as any).open, true);
  assert.equal((openAsBefore(was, itemsOf([{ role: "assistant", text: "b", tool_calls: [{ id: "c9", name: "read_file", text: "" }] }], false))[0] as any).open, undefined);
});

test("what a turn used is its time and its model; nothing is said of nothing", () => {
  assert.deepEqual([usedOf(null), usedOf({ input: 3 }), usedOf({ ms: 5 }, "qwen3")?.model], [undefined, undefined, "qwen3"]);
});

test("every thread of the example files is drawn: no message with words is lost", () => {
  const dir = new URL("../../../crates/ca-cli/tests/fixtures/phone/", import.meta.url);
  for (const name of ["phone_thread", "state"]) {
    const file = new URL(`${name}.jsonl`, dir);
    if (!existsSync(file)) return; // the page built apart from the program's sources
    for (const line of readFileSync(file, "utf8").split("\n").filter(Boolean)) {
      const { way, m } = JSON.parse(line);
      if (way !== "engine>page") continue;
      const all = JSON.stringify(itemsOf(m.messages, m.running === true));
      for (const x of m.messages) if (x.role !== "tool" && x.text && !x.note) assert.ok(all.includes(JSON.stringify(x.typed || x.text).slice(1, -1)), x.text);
    }
  }
});
