import assert from "node:assert/strict";
import { test } from "node:test";
import { footerLine, footerTip, speedParts, speedTip } from "./answer.ts";

// Golden footer strings for the measuring's edge cases: what was not measured is left out, never shown as zero.

test("a cached answer, with no first token and no speed, says its time and tokens and nothing of speed", () => {
  const u = { model: "qwen", ms: 40, prompt: 900, cached: 900, completion: 50 };
  assert.equal(footerLine(u), "qwen · 1 s · 900 in (100% cached) · 50 out");
  assert.deepEqual(speedParts(u), []);
  assert.equal(speedTip(u), "");
});

test("a provider that counts no reasoning tokens still says the thinking time, and none of its tokens", () => {
  const u = { model: "glm", ms: 9_000, think_ms: 2_500, first_ms: 400, tok_s: 12.34, gen_ms: 8_000, gen_tokens: 99, prompt: 10, completion: 99 };
  assert.equal(footerLine(u), "glm · 9 s · 12 tok/s · first token 0.4 s · thinking 2.5 s · 10 in · 99 out");
});

test("a speed too small to be a rate is said with a decimal and a turn with no time has no time", () => {
  assert.equal(footerLine({ model: "m", tok_s: 0.5, completion: 1 }), "m · 0.5 tok/s · 0 in · 1 out");
  assert.equal(footerLine({ model: "m", tok_s: 0, ms: 0 }), "m");
});

test("retries and the exact speed are in the tooltip, not the footer", () => {
  const u = { model: "m", ms: 5_000, tok_s: 20, gen_ms: 4_000, gen_tokens: 80, first_ms: 900, retries: 2, prompt: 5, completion: 80 };
  assert.ok(!footerLine(u).includes("tries"));
  assert.equal(speedTip(u), "20 tok/s over 4.0 s of writing (80 tokens); the first token took 0.9 s on average; 2 tries again");
  assert.ok(footerTip(u).endsWith("5 tokens in; 80 tokens out"));
});
