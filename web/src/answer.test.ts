import assert from "node:assert/strict";
import { test } from "node:test";
import {
  canRate,
  duration,
  endLine,
  costWords,
  footerLine,
  footerTip,
  rateRequest,
  shortTime,
  speedTip,
  speedWords,
  ratingOf,
  runningWords,
  startedHere,
  storedEndLine,
  timeTip,
  tokens,
} from "./answer.ts";

test("a cost is said with its currency, small ones too, and an estimate is marked", () => {
  assert.equal(costWords(1.254), "$1.25");
  assert.equal(costWords(0.0123, "EUR"), "0.012 EUR");
  assert.equal(costWords(0.000125, "$", true), "~$0.000125");
  assert.equal(costWords(0.002), "$0.002");
  assert.equal(costWords(0, "\u20ac"), "\u20ac0.000");
  assert.equal(footerLine({ cost: 0.5, currency: "EUR", cost_approx: true }), "~0.500 EUR");
});

test("times read as the chat says them, a running one by whole seconds gone by", () => {
  assert.equal(duration(12_000), "12 s");
  assert.equal(duration(400), "1 s");
  assert.equal(duration(125_000), "2 min 5 s");
  assert.equal(runningWords(1_000, 1_999), "0 s");
  assert.equal(runningWords(0, 65_000), "1 min 5 s");
  assert.equal(runningWords(5_000, 1_000), "0 s", "a clock behind the session's");
  // Counted on the page's clock: a page whose clock is an hour behind the session's still says 12 s.
  const theirs = 1_700_000_000_000;
  const here = theirs - 3_600_000;
  assert.equal(runningWords(startedHere(theirs - 12_000, theirs, here), here), "12 s");
  assert.equal(startedHere(theirs, undefined, here), here, "as it happens: just now");
});

test("the footer says the model, the whole time and the tokens; its tooltip the time's parts", () => {
  assert.deepEqual([tokens(950), tokens(8_600), tokens(12_400), tokens(1_230_000)], ["950", "8.6K", "12K", "1.2M"]);
  const u = { prompt: 8_600, cached: 6_278, completion: 1_200, ms: 65_000, tools_ms: 20_000, wait_ms: 5_000, model: "qwen" };
  assert.equal(footerLine(u), "qwen · 1 min 5 s · 8.6K in (73% cached) · 1.2K out");
  assert.equal(timeTip(u), "Took 1 min 5 s: 1 min 0 s of work (the model 40 s, the calls 20 s) and 5 s waiting for you");
  assert.equal(footerTip(u), `${timeTip(u)}\n8,600 tokens in, 6,278 of them cached; 1,200 tokens out`);
  assert.equal(timeTip({ ms: 28_400, wait_ms: 27_900 }), "Took 29 s: 1 s of work (the model 1 s) and 28 s waiting for you");
  // A call of some milliseconds is a second of the work, not one more.
  assert.equal(
    timeTip({ ms: 80_000, tools_ms: 3, wait_ms: 47_000 }),
    "Took 1 min 20 s: 33 s of work (the model 32 s, the calls 1 s) and 47 s waiting for you",
  );
  // Under a second of work and a wait: the whole second is one side's, and the parts still add up.
  assert.equal(timeTip({ ms: 900, tools_ms: 0, wait_ms: 500 }), "Took 1 s: the model 1 s");
  // A stopped turn: its time alone, the model's.
  assert.equal(footerLine({ ms: 7_000, model: "qwen" }), "qwen · 7 s");
  assert.equal(footerTip({ ms: 7_000, tools_ms: 0, wait_ms: 0 }), "Took 7 s: the model 7 s");
  // A turn of the terminal's: its parts not measured, the whole alone.
  assert.equal(footerTip({ ms: 7_000 }), "Took 7 s");
  assert.equal(footerTip({}), "");
});

test("a turn that did not end well says so live and read back alike, with its time when it said nothing", () => {
  assert.deepEqual(endLine("stopped", null, 7_000), { kind: "notice", text: "Stopped after 7 s." });
  assert.deepEqual(endLine("failed", "The gateway said 500.", 3_000), { kind: "error", text: "The gateway said 500. (after 3 s)" });
  assert.equal(endLine("ok", null, 3_000), undefined);
  // Read back: on the request when the model said nothing, its time with it; under an answer, its footer has it.
  assert.deepEqual(storedEndLine({ role: "user", ended: "stopped", usage: { ms: 900 } }), { kind: "notice", text: "Stopped after 1 s." });
  assert.deepEqual(storedEndLine({ role: "assistant", ended: "stopped", usage: { ms: 9_000 } }), { kind: "notice", text: "Stopped." });
  assert.deepEqual(storedEndLine({ role: "tool", ended: "failed", error: "the gateway said 400" }), {
    kind: "error",
    text: "the gateway said 400",
  });
  assert.deepEqual(storedEndLine({ role: "tool", ended: "interrupted" }), {
    kind: "error",
    text: "Interrupted: Code Arena closed before the turn ended.",
  });
  assert.equal(storedEndLine({ role: "assistant" }), undefined);
});

test("every session's answers can be rated, and a rating is read whole or from a session before", () => {
  assert.deepEqual(canRate({ can: true, arena: false }), { can: true, arena: false });
  assert.deepEqual(canRate(true), { can: true, arena: true });
  assert.deepEqual(canRate(undefined), { can: false, arena: false });
  assert.deepEqual(ratingOf(true), { up: true });
  assert.deepEqual(ratingOf({ up: false, reason: "wrong", comment: "too short" }), {
    up: false,
    reason: "wrong",
    comment: "too short",
    share: false,
  });
  assert.equal(ratingOf(null), undefined);
  assert.equal(ratingOf({}), undefined);
});

test("the rate asked says what the box says, shares only a chat kept in Arena, and a take-back only that", () => {
  assert.deepEqual(rateRequest(2, false, "wrong", "  not so ", true, true), {
    type: "rate",
    q: 2,
    key: "rate:2",
    up: false,
    share: true,
    reason: "wrong",
    comment: "not so",
  });
  assert.deepEqual(rateRequest(2, true, "wrong", " ", true, false), { type: "rate", q: 2, key: "rate:2", up: true, share: false });
  assert.deepEqual(rateRequest(2, null), { type: "rate", q: 2, key: "rate:2", clear: true });
});

test("the footer says the speed where the calls measured it, and nothing where they did not", () => {
  const u = {
    prompt: 8_600,
    cached: 6_278,
    completion: 1_200,
    ms: 12_000,
    model: "qwen",
    tok_s: 41,
    first_ms: 800,
    think_ms: 3_200,
    think_tokens: 1_100,
    gen_ms: 10_000,
    gen_tokens: 410,
  };
  assert.equal(
    footerLine(u),
    "qwen · 12 s · 41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K) · 8.6K in (73% cached) · 1.2K out",
  );
  assert.equal(
    speedTip(u),
    "41 tok/s over 10 s of writing (410 tokens); the first token took 0.8 s on average",
  );
  assert.ok(footerTip(u).includes("41 tok/s over 10 s"));
  // A session from before, or a turn that measured nothing: the line is as it was.
  const before = { prompt: 8_600, cached: 6_278, completion: 1_200, ms: 65_000, tools_ms: 20_000, wait_ms: 5_000, model: "qwen" };
  assert.equal(footerLine(before), "qwen · 1 min 5 s · 8.6K in (73% cached) · 1.2K out");
  assert.equal(speedTip(before), "");
  // Each part alone: no speed (no generation time), thinking with tokens only, a slow model, tries.
  assert.equal(footerLine({ first_ms: 12_000 }), "first token 12 s");
  assert.equal(footerLine({ think_tokens: 500 }), "thinking (500)");
  assert.equal(footerLine({ think_ms: 400 }), "thinking 0.4 s");
  assert.equal(speedWords(3.46), "3.5 tok/s");
  assert.equal(speedWords(9.96), "10 tok/s");
  assert.equal(speedWords(120.4), "120 tok/s");
  assert.equal(speedWords(0), "");
  assert.equal(speedWords(undefined), "");
  assert.equal(shortTime(800), "0.8 s");
  assert.equal(shortTime(65_000), "1 min 5 s");
  assert.equal(speedTip({ retries: 2 }), "2 tries again");
});
