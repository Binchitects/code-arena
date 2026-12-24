import assert from "node:assert/strict";
import { test } from "node:test";
import {
  actionText,
  blank,
  formOf,
  keptOf,
  keptStop,
  lateness,
  messageOf,
  parseAction,
  parseTrigger,
  pastLine,
  previewOf,
  problem,
  secondsWords,
  stateLine,
  triggerText,
  trendLine,
  type Past,
  type Schedule,
} from "./schedules.ts";

const sched = (over: Partial<Schedule> = {}): Schedule => ({
  name: "nightly",
  prompt: "look around",
  folder: "/w",
  every: 60,
  every_words: "1m",
  timing: 'cron "0 9 * * 1-5"',
  at: null,
  cron: "0 9 * * 1-5",
  cron_words: "every weekday at 09:00",
  mode: "plan",
  model: null,
  on: true,
  running: false,
  next: 1,
  next_words: "2026-12-21 09:00",
  last_words: null,
  last_status: null,
  last_question: null,
  last_summary: null,
  next_times: [],
  triggers: [],
  actions: [],
  guard: null,
  only_if_changes: false,
  hours: null,
  retries: 0,
  retry_delay: 0,
  timeout: 0,
  overlap: "skip",
  catch_up: "once",
  dry_first: false,
  tools: [],
  idle: 0,
  power: "",
  windows: [],
  holidays: [],
  if_unmet: "skip",
  confirmed: false,
  held: false,
  notes: [],
  not_run: null,
  ...over,
});

test("triggers and actions are rows in the form and words for the driver, and back", () => {
  for (const t of ["signal", "git:commit", "git:tag", "files:src/**/*.rs", "after:nightly", "ci:.ci/result", "issue:kind: bug"]) {
    const row = parseTrigger(t);
    assert.ok(row, t);
    assert.equal(triggerText(row), t);
  }
  assert.equal(parseTrigger("webhook"), null);
  for (const a of ["success:run:report", "failure:prompt:Say what broke: now", "always:write:out/a.md", "failure:notify", "success:webhook:https://h.example.com/x?y=1", "success:pr", "success:pr:Fix the docs", "always:chat"]) {
    const row = parseAction(a);
    assert.ok(row, a);
    assert.equal(actionText(row), a);
  }
  assert.equal(parseAction("sometimes:run:x"), null);
  assert.equal(parseAction("success:fly"), null);
});

test("a new form asks for a schedule in plain words, with every field the driver reads", () => {
  const f = { ...blank("/w"), name: "morning", prompt: "check", words: "every weekday at 9" };
  assert.equal(problem(f), null);
  const m = messageOf(f);
  assert.deepEqual(
    { type: m.type, edit: m.edit, name: m.name, when: m.when, every: m.every, cron: m.cron, triggers: m.triggers, actions: m.actions },
    { type: "schedule_save", edit: false, name: "morning", when: "every weekday at 9", every: undefined, cron: undefined, triggers: [], actions: [] },
  );
  for (const k of ["guard", "only_if_changes", "hours", "retries", "retry_delay", "timeout", "overlap", "catch_up", "dry_first", "tools", "idle", "power", "windows", "holidays", "if_unmet"]) assert.ok(k in m, k);
  assert.equal(m.retries, 0);
});

test("the four ways to say when become the one field each", () => {
  const base = { ...blank("/w"), name: "n", prompt: "p" };
  const every = messageOf({ ...base, timing: "every", every: "2h", at: "" });
  assert.deepEqual([every.every, every.at, every.when, every.cron], ["2h", undefined, undefined, undefined]);
  assert.equal(messageOf({ ...base, timing: "every", every: "1d", at: "09:30" }).at, "09:30");
  assert.equal(messageOf({ ...base, timing: "cron", cron: "0 9 * * 1-5" }).cron, "0 9 * * 1-5");
  const only = messageOf({ ...base, timing: "triggers", triggers: [{ kind: "signal", arg: "" }, { kind: "files", arg: " src/** " }] });
  assert.deepEqual([only.every, only.triggers], [0, ["signal", "files:src/**"]]);
});

test("a form that cannot be asked yet says why", () => {
  const ok = { ...blank("/w"), name: "n", prompt: "p" };
  assert.equal(problem({ ...ok, name: "" }), "It needs a name.");
  assert.match(problem({ ...ok, name: "a/b" }) ?? "", /slash/);
  assert.match(problem({ ...ok, prompt: " " }) ?? "", /prompt/);
  assert.match(problem({ ...ok, words: "" }) ?? "", /when it runs/);
  assert.match(problem({ ...ok, timing: "every", every: "soon" }) ?? "", /30m/);
  assert.match(problem({ ...ok, timing: "every", every: "1d", at: "9am" }) ?? "", /09:00/);
  assert.match(problem({ ...ok, timing: "cron", cron: "0 9 * *" }) ?? "", /five fields/);
  assert.match(problem({ ...ok, timing: "triggers" }) ?? "", /trigger/);
  assert.match(problem({ ...ok, triggers: [{ kind: "files", arg: "" }] }) ?? "", /glob/);
  assert.match(problem({ ...ok, actions: [{ on: "failure", kind: "webhook", arg: "" }] }) ?? "", /address/);
  assert.match(problem({ ...ok, retries: "two" }) ?? "", /Retries/);
});

test("editing reads a schedule back into the form it came from", () => {
  const s = sched({
    guard: "test -f x",
    only_if_changes: true,
    hours: "09:00-17:00",
    retries: 2,
    retry_delay: 300,
    timeout: 5400,
    overlap: "queue",
    catch_up: "skip",
    dry_first: true,
    triggers: [{ text: "git:tag", words: "a new tag" }],
    actions: [{ text: "failure:notify", words: "" }],
  });
  const f = formOf(s);
  assert.equal(f.timing, "cron");
  assert.deepEqual([f.retryDelay, f.timeout, f.overlap, f.catchUp, f.dryFirst], ["5m", "90m", "queue", "skip", true]);
  assert.deepEqual(f.triggers, [{ kind: "tag", arg: "" }]);
  const m = messageOf(f);
  assert.equal(m.edit, true);
  assert.equal(m.cron, "0 9 * * 1-5");
  assert.deepEqual([m.retry_delay, m.timeout, m.triggers, m.actions], ["5m", "90m", ["git:tag"], ["failure:notify"]]);
  assert.equal(formOf(sched({ cron: null, every: 0 })).timing, "triggers");
  assert.equal(formOf(sched({ cron: null, every: 7200, at: "08:00" })).every, "2h");
});

test("what a form previews, and the words of seconds", () => {
  const f = { ...blank("/w"), name: "n", prompt: "p" };
  assert.deepEqual(previewOf(f), { type: "schedule_words", text: "every weekday at 9" });
  assert.equal(previewOf({ ...f, words: " " }), null);
  assert.deepEqual(previewOf({ ...f, timing: "cron", cron: "*/5 * * * *" }), { type: "schedule_words", cron: "*/5 * * * *" });
  assert.equal(previewOf({ ...f, timing: "every", every: "soon" }), null);
  assert.equal(previewOf({ ...f, timing: "triggers" }), null);
  assert.deepEqual([secondsWords(0), secondsWords(45), secondsWords(120), secondsWords(7200), secondsWords(86400), secondsWords(90)], ["", "45s", "2m", "2h", "1d", "90s"]);
});

test("a row says its state, and the page says honestly how late a run may be", () => {
  assert.equal(stateLine(sched({ running: true })), "running now");
  assert.equal(stateLine(sched({ on: false })), "paused");
  assert.match(stateLine(sched({ held: true })), /confirm/);
  assert.equal(stateLine(sched({ cron: null, every: 0 })), "waits for a trigger");
  assert.equal(stateLine(sched()), "next 2026-12-21 09:00");
  assert.match(lateness(true), /on the minute while Code Arena is open/);
  assert.match(lateness(true), /up to 5 minutes late/);
  assert.match(lateness(false), /up to 5 minutes late/);
});

test("a past run says what it came to and the history its trend", () => {
  const p: Past = {
    id: "r", started: 1, started_words: "2026-12-18 09:00", outcome: "ok", ok: true, failed: false, took_ms: 4000, prompt: 12000,
    completion: 300, cost: 0.5, tok_s: 41.6, files: 1, summary: "Two files need a fix", dry: false, then: [],
  };
  assert.equal(pastLine(p), "4 s · 12k in, 300 out · 42 tok/s · cost 0.5000 · 1 file changed");
  assert.equal(pastLine({ ...p, took_ms: 125000, prompt: 0, completion: 0, tok_s: null, cost: null, files: null }), "2 min 5 s");
  assert.equal(trendLine({ runs: 4, failed: 1, avg_ms: 20000, avg_cost: null }), "1 of 4 runs failed (25%) · 20 s on average");
  assert.equal(trendLine({ runs: 0, failed: 0, avg_ms: null, avg_cost: null }), "");
});

test("what 2.1 added is a field each: a tool list, power, idle time, windows, holidays and waiting", () => {
  const s = sched({ tools: ["read_file", "mcp__docs__*"], idle: 600, power: "battery", windows: ["mon-fri 09:00-17:00", "sat"], holidays: ["2026-12-25", "03-21"], if_unmet: "wait" });
  const f = formOf(s);
  assert.deepEqual([f.tools, f.idle, f.power, f.windows, f.holidays, f.ifUnmet], ["read_file, mcp__docs__*", "10m", "battery", "mon-fri 09:00-17:00\nsat", "2026-12-25, 03-21", "wait"]);
  const m = messageOf(f);
  assert.deepEqual(m.tools, ["read_file", "mcp__docs__*"]);
  assert.deepEqual([m.idle, m.power, m.if_unmet], ["10m", "battery", "wait"]);
  assert.deepEqual(m.windows, ["mon-fri 09:00-17:00", "sat"]);
  assert.deepEqual(m.holidays, ["2026-12-25", "03-21"]);
  // A form of a schedule that has none of them sends them empty (clearing is a choice the form makes), and a driver of 2.0 sends none.
  const plain = messageOf(formOf(sched({})));
  assert.deepEqual([plain.tools, plain.idle, plain.power, plain.windows, plain.holidays, plain.if_unmet], [[], "", "", [], [], "skip"]);
  const old = formOf({ ...sched({}), tools: undefined, idle: undefined, power: undefined, windows: undefined, holidays: undefined, if_unmet: undefined });
  assert.deepEqual([old.tools, old.idle, old.power, old.ifUnmet], ["", "", "any", "skip"]);
  assert.match(problem({ ...blank("/w"), name: "n", prompt: "p", idle: "a while" }) ?? "", /idle time/);
  assert.equal(problem({ ...blank("/w"), name: "n", prompt: "p", idle: "10m" }), null);
  // A CI trigger and the two new actions come back from a schedule that has them.
  const g = formOf(sched({ triggers: [{ text: "ci:.ci/result", words: "" }], actions: [{ text: "success:pr", words: "" }, { text: "always:chat", words: "" }] }));
  assert.deepEqual(g.triggers, [{ kind: "ci", arg: ".ci/result" }]);
  assert.deepEqual(messageOf(g).actions, ["success:pr", "always:chat"]);
  assert.match(problem({ ...blank("/w"), name: "n", prompt: "p", triggers: [{ kind: "ci", arg: "" }] }) ?? "", /file/);
  // A run that waits for the computer says why on its row.
  assert.equal(stateLine(sched({ waiting: "the computer is on battery" })), "waiting: the computer is on battery");
});

test("the runs kept going are listed by their first line, and one that died is only kept from starting again", () => {
  const runs = keptOf({
    runs: [
      { id: "run-1", prompt: "tidy up\nall of it", folder: "/w", state: "runs", alive: true, log: "/d/run-1.log" },
      { id: "run-2", state: "died; the next `code-arena schedule due` starts it again" },
      { prompt: "no id" },
    ],
  });
  assert.deepEqual(runs.map((r) => [r.id, r.prompt, keptStop(r), r.log]), [
    ["run-1", "tidy up", "Stop", "/d/run-1.log"],
    ["run-2", "", "Do not start again", null],
  ]);
  assert.deepEqual(keptOf({}), []);
});
