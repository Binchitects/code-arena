import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { HEARS, SAYS, heard } from "./lines.ts";

/** Every example of docs/phone-protocol.md, one a line: `{"way": "engine>page", "m": {...}}`. */
const examples = new URL("../../../crates/ca-cli/tests/fixtures/phone/", import.meta.url);
type Example = { way: string; m: { type: string; row?: string; session?: string } };

function all(): Example[] {
  if (!existsSync(examples)) return []; // the page built apart from the program's sources
  return readdirSync(examples)
    .filter((f) => f.endsWith(".jsonl"))
    .flatMap((f) => readFileSync(new URL(f, examples), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l) as Example));
}

test("the page says and hears the messages of the protocol, and no other", () => {
  const read = all();
  if (!read.length) return;
  const names = (way: string) => [...new Set(read.filter((e) => e.way === way).map((e) => e.m.type))].sort();
  assert.deepEqual([...SAYS].sort(), names("page>engine"));
  assert.deepEqual([...HEARS].sort(), names("engine>page"));
});

test("each example for the page is read as it is, and names a row where the computer's names a session", () => {
  for (const { way, m } of all()) {
    if (way === "engine>page") assert.deepEqual(heard(JSON.stringify(m)), m);
    if (way === "engine>page" || way === "page>engine") assert.equal(m.session, undefined, m.type);
  }
  for (const line of ["", "null", "[]", '"state"', '{"type":"phone_challenge"}', '{"type":5}']) assert.equal(heard(line), null, line);
});

test("the page has no word for a yes, for pairing, for a password or for forgetting", () => {
  for (const name of ["phone_answer", "phone_pair", "phone_proof", "phone_arena", "shell_sheet", "shell_signin", "shell_forget"])
    assert.ok(!(SAYS as readonly string[]).includes(name), name);
});
