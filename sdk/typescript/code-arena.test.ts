// The TypeScript client against a stand-in for the program: node --test sdk/typescript/code-arena.test.ts
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";

import { CodeArenaError, findProgram, Session, start, type Event, type Options } from "./code-arena.ts";

const standIn = join(dirname(fileURLToPath(import.meta.url)), "..", "python", "stand_in.py");
// The stand-in is started as a program is, by its first line, which Windows does not read.
const skip = process.platform === "win32" ? "the stand-in is a script" : false;

let folder = "";
let program = "";

before(() => {
  if (skip) return;
  folder = mkdtempSync(join(tmpdir(), "code-arena-sdk-"));
  program = join(folder, "code-arena");
  // Written by a process of its own: one that this process still had open to write could not be started.
  execFileSync("cp", [standIn, program]);
  execFileSync("chmod", ["755", program]);
});
after(() => {
  if (folder) rmSync(folder, { recursive: true, force: true });
});

const run = (part = "answers", options: Options = {}, prompt = "hi") =>
  start(prompt, { program, env: { STAND_IN: part }, ...options });
const given = (raw: Record<string, unknown> | null) => raw?.given as { args: string[]; prompt: string };
const code = (wanted: string) => (e: unknown) => e instanceof CodeArenaError && e.code === wanted;

test("the lines are events, and what is not known is passed over", { skip }, async () => {
  const r = run();
  const all: Event[] = [];
  for await (const e of r) all.push(e);
  assert.deepEqual(all, [
    { type: "start", session: "s-1", model: "qwen", edition: "standalone", format: 1 },
    { type: "thinking", text: "Hm." },
    { type: "tool_start", id: "c1", name: "read_file", subject: "a.txt" },
    { type: "tool_end", id: "c1", name: "read_file", subject: "a.txt", isError: false, output: "sal\u00e2m \u2028 \u4f60", ms: 2 },
    { type: "notice", text: "said" },
    { type: "text", text: "It says sal\u00e2m." },
    { type: "step_end" },
  ]);
  const end = await r.end();
  assert.deepEqual([end.code, end.exitReason, end.result], [0, "completed", "It says sal\u00e2m."]);
  assert.deepEqual([end.session, end.model, end.steps, end.toolCalls], ["s-1", "qwen", 2, 1]);
  assert.deepEqual([end.cost, end.currency, end.usage.input_tokens], [0.5, "$", 9]);
  assert.deepEqual(await r.end(), end);
  assert.match(r.stderr, /a hint for a person/);
});

test("the prompt and the options reach the program as they are", { skip }, async () => {
  const prompt = '--help; $(touch x) `id` "quoted"\n\u4f60';
  const model = "a b; echo $HOME";
  const end = await run("answers", {
    folder, mode: "plan", model, addDirs: ["--x"], onlyTools: ["read_file", "grep"], maxSeconds: 9, maxTurns: 2,
    maxCost: "0.5", fork: true, thinking: "off", goal: "it works",
  }, prompt).end();
  assert.equal(given(end.raw).prompt, prompt);
  assert.deepEqual(given(end.raw).args, [
    "-p", "-", "--output=stream-json", `--cd=${folder}`, "--add-dir=--x", "--mode=plan", `--model=${model}`,
    "--thinking=off", "--fork-session", "--goal=it works", "--only-tools=read_file,grep", "--max-turns=2",
    "--max-seconds=9", "--max-cost=0.5",
  ]);
});

test("one folder given alone is that folder", { skip }, async () => {
  const end = await run("answers", { addDirs: "/work/shop" as unknown as string[] }).end();
  assert.deepEqual(given(end.raw).args.filter((a) => a.startsWith("--add-dir")), ["--add-dir=/work/shop"]);
});

test("a session goes on from run to run, one at a time", { skip }, async () => {
  const talk = new Session({ program, env: { STAND_IN: "answers" }, mode: "plan" });
  assert.equal(talk.id, null);
  const first = await talk.start("one").end();
  assert.ok(!given(first.raw).args.some((a) => a.startsWith("--resume")));
  assert.equal(talk.id, "s-1");
  const going = talk.start("two", { mode: "auto-edit" });
  assert.throws(() => talk.start("three"), code("busy"));
  const args = given((await going.end()).raw).args;
  assert.ok(args.includes("--resume=s-1") && args.includes("--mode=auto-edit"), args.join(" "));
  const kept = new Session({ program, env: { STAND_IN: "answers" } }, "s-9");
  assert.equal((await kept.start("four").end()).session, "s-9");
});

test("a call that waits for a person can be allowed once", { skip }, async () => {
  const end = await run("waits").end();
  assert.deepEqual([end.code, end.exitReason], [3, "needs_decision"]);
  assert.deepEqual(end.needsDecision, [{ tool: "run_shell", subject: "make all\nmake test", title: "Run it?" }]);
  const again = await run("answers", { resume: end.session!, allowOnce: end.needsDecision[0]! }).end();
  assert.ok(given(again.raw).args.includes("--allow-once=run_shell make all\nmake test"));
});

test("a run is stopped, by a call or by a signal, and says so", { skip }, async () => {
  const r = run("slow");
  for await (const e of r) if (e.type === "text") await r.stop();
  const end = await r.end();
  assert.deepEqual([end.exitReason, end.code, end.session], ["stopped", 143, "s-1"]);
  const abort = new AbortController();
  const other = run("slow", { signal: abort.signal });
  for await (const e of other) if (e.type === "text") abort.abort();
  assert.equal((await other.end()).exitReason, "stopped");
  assert.equal((await run("slow", { signal: AbortSignal.abort() }).end()).exitReason, "stopped");
});

test("a run that may take any time to stop is not ended at once", { skip }, async () => {
  const r = run("lingers");
  for await (const e of r) if (e.type === "text") await r.stop(Infinity);
  assert.equal((await r.end()).code, 143);
});

test("a run that does not stop when it is asked is ended", { skip }, async () => {
  const r = run("stubborn");
  for await (const e of r) if (e.type === "text") await r.stop(200);
  const end = await r.end();
  assert.deepEqual([end.exitReason, end.code], ["stopped", null]);
});

test("what ends it early is said", { skip }, async () => {
  const late = await run("late").end();
  assert.deepEqual([late.exitReason, late.code, late.session], ["max_seconds", 4, "s-1"]);
  const unsigned = await run("unsigned").end();
  assert.deepEqual([unsigned.exitReason, unsigned.code, unsigned.result, unsigned.session], ["error", 1, "not signed in", null]);
  const wrong = await run("wrong").end();
  assert.deepEqual([wrong.exitReason, wrong.code], ["error", 2]);
  assert.match(wrong.result, /unexpected argument/);
  const crashed = await run("crashes").end();
  assert.deepEqual([crashed.exitReason, crashed.code], ["error", null]);
  assert.match(crashed.result, /overflowed its stack/);
});

test("much on both outputs is read, a prompt nobody reads holds nothing up, and the loop may be left", { skip }, async () => {
  const r = run("loud");
  for await (const _ of r) break;
  let texts = 0;
  for await (const e of r) if (e.type === "text") texts++;
  assert.equal(texts, 20000);
  assert.equal((await r.end()).exitReason, "completed");
  assert.ok(r.stderr.length <= 64 * 1024);
  assert.equal((await run("deaf", {}, "x".repeat(1_000_000)).end()).exitReason, "completed");
});

test("a program left behind does not hold up the end", { skip }, async () => {
  const began = Date.now();
  assert.equal((await run("outlived").end()).exitReason, "error");
  assert.ok(Date.now() - began < 25_000);
});

test("a later format is refused, and one without a number is read", { skip }, async () => {
  const later = run("later");
  await assert.rejects(later.end(), code("unknown_format"));
  assert.ok(later.over);
  const old = run("old");
  for await (const e of old) if (e.type === "start") assert.ok(!("format" in e));
  assert.equal((await old.end()).exitReason, "completed");
});

test("the program is the one given, then the variable's, then the one on the path", { skip }, async () => {
  const env = { CODE_ARENA_PROGRAM: standIn, PATH: folder };
  assert.equal(findProgram(program, env), program);
  assert.equal(findProgram(undefined, env), standIn);
  assert.equal(findProgram(undefined, { PATH: `relative:${folder}` }), program);
  assert.throws(() => findProgram("/no/such", env), code("not_found"));
  assert.throws(() => findProgram(undefined, { CODE_ARENA_PROGRAM: "/no/such" }), code("not_found"));
  const was = process.cwd();
  process.chdir(folder);
  try {
    assert.throws(() => findProgram(undefined, { PATH: ".:" }), code("not_found"));
  } finally {
    process.chdir(was);
  }
  // A file that cannot be started is told by the run itself.
  const broken = start("hi", { program: fileURLToPath(import.meta.url) });
  await assert.rejects(broken.end(), code("not_started"));
});
