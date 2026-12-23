import assert from "node:assert/strict";
import { test } from "node:test";

// As the editor's webview runs the page: the api is there before the stream loads.
const posted: any[] = [];
let fire: (e: { data: unknown }) => void = () => {};
Object.assign(globalThis, {
  acquireVsCodeApi: () => ({ postMessage: (m: unknown) => void posted.push(m) }),
  window: { addEventListener: (_k: string, f: typeof fire) => void (fire = f) },
});
const s = await import("./stream.ts");
const m = await import("./metrics.ts");
s.connect();
fire({ data: { t: "status", state: "ready", text: "" } });

const reply = (over: Record<string, unknown> = {}) => ({
  type: "metrics",
  key: "web:session",
  scope: "session",
  total: { turns: 2, ms: 17_000, work_ms: 15_000, wait_ms: 2_000, tools_ms: 3_000, prompt: 8600, cached: 6278, completion: 1200, cost: null, tok_s: 41, tok_s_median: 38, tok_s_p95: 52, first_token_ms: 800, think_ms: 0, thinking_percent: null },
  tool_calls: 4,
  cost_known: false,
  turns: [{ at: 1, ms: 10_000, model_ms: 5000, tools_ms: 4000, wait_ms: 1000, tok_s: 40, model: "qwen" }],
  sessions: [{ id: "ab12cd34", day: "2026-12-17", turns: 2, ms: 17_000, cost: null, prompt: 8600, completion: 1200 }],
  tools: [{ tool: "run_shell", ms: 5000, calls: 2 }],
  ...over,
});

test("the page asks for the numbers of a scope with a key of its own, and takes only its own reply", () => {
  posted.length = 0;
  m.ask("project");
  const sent = JSON.parse(posted.find((p) => p.t === "out")?.line ?? "null");
  assert.equal(sent.type, "metrics");
  assert.equal(sent.scope, "project");
  assert.equal(sent.key, "web:project");
  // The native window's reply, or one for the scope left, is not this page's.
  m.onMetricsMessage(reply({ key: "ide" }));
  m.onMetricsMessage(reply({ key: "web:session" }));
  assert.equal(m.metrics.data, undefined);
  m.onMetricsMessage(reply({ key: "web:project", scope: "project" }));
  assert.equal(m.metrics.data?.total.turns, 2);
  assert.equal(m.metrics.loading, false);
});

test("a reply with fields missing or odd is read as none, never as a failure", () => {
  const d = m.dataOf({ total: { turns: "x", cost: NaN }, turns: [{}], sessions: "no", tools: [null] });
  assert.equal(d.total.turns, 0);
  assert.equal(d.total.cost, null);
  assert.equal(d.turns.length, 1);
  assert.equal(d.turns[0].tok_s, null);
  assert.deepEqual(d.sessions, []);
  assert.deepEqual(d.tools, [], "a row that is not an object is left out");
  assert.equal(m.dataOf(undefined).total.prompt, 0);
});

test("an error in the reply is said and keeps no data from it", () => {
  m.ask("session");
  m.onMetricsMessage({ type: "metrics", key: "web:session", error: "the session store is busy" });
  assert.equal(m.metrics.error, "the session store is busy");
  assert.equal(m.metrics.loading, false);
});

test("the live line says the tokens about and the speed only while it writes, and the turn's end clears it", () => {
  m.onMetricsMessage({ type: "live", tokens: 1234, tok_s: 38.4, approx: true });
  assert.equal(m.liveWords(m.live), "~1.2K tokens · ~38 tok/s");
  m.onMetricsMessage({ type: "live", tokens: 1300, tok_s: null });
  assert.equal(m.liveWords(m.live), "~1.3K tokens");
  m.onMetricsMessage({ type: "live", tokens: 0, tok_s: null });
  assert.equal(m.liveWords(m.live), "");
  m.onMetricsMessage({ type: "live", tokens: 50, tok_s: 3.46 });
  assert.equal(m.liveWords(m.live), "~50 tokens · ~3.5 tok/s");
  m.onMetricsMessage({ type: "turn_end", ok: true });
  assert.equal(m.liveWords(m.live), "");
  m.onMetricsMessage({ type: "live", tokens: 50, tok_s: 3 });
  m.onMetricsMessage({ type: "turn_start" });
  assert.equal(m.liveWords(m.live), "");
  m.onMetricsMessage({ type: "live", tokens: 50, tok_s: 3 });
  m.onMetricsMessage({ type: "state", running: false });
  assert.equal(m.liveWords(m.live), "");
});

test("a turn that ends asks again only while the view is open", () => {
  m.setMetrics("open", false);
  posted.length = 0;
  m.onMetricsMessage({ type: "turn_end", ok: true });
  assert.equal(posted.length, 0);
  m.setMetrics("open", true);
  m.onMetricsMessage({ type: "turn_end", ok: true });
  assert.equal(posted.length, 1);
  // The project's and all time's numbers are a scan of the store: not asked again at every turn's end.
  m.setMetrics("scope", "project");
  m.onMetricsMessage({ type: "turn_end", ok: true });
  assert.equal(posted.length, 1);
  m.setMetrics({ open: false, scope: "session" });
});

test("money is not known rather than nothing, and the totals read as a line", () => {
  assert.equal(m.moneyWords(null), "not known");
  assert.equal(m.moneyWords(undefined), "not known");
  assert.equal(m.moneyWords(0.0123), "$0.012");
  assert.equal(m.moneyWords(12.5), "$12.50");
  assert.equal(m.totalsLine(m.dataOf(reply()).total), "2 turns · 17 s · 41 tok/s (median 38, p95 52) · first token 0.8 s · 8.6K in · 1.2K out");
  assert.equal(m.totalsLine(m.dataOf({ total: { turns: 1, prompt: 5, completion: 2 } }).total), "1 turn · 5 in · 2 out");
});

test("a turn's bar has parts that add up to the whole, whatever its parts say", () => {
  const bar = m.barOf({ at: 1, ms: 10_000, model_ms: 5000, tools_ms: 4000, wait_ms: 1000, tok_s: null, model: "" }, 20_000);
  assert.deepEqual(bar, { whole: 50, model: 50, tools: 40, wait: 10 });
  const odd = m.barOf({ at: 1, ms: 1000, model_ms: 0, tools_ms: 5000, wait_ms: 5000, tok_s: null, model: "" }, 1000);
  assert.equal(odd.model + odd.tools + odd.wait, 100);
  assert.deepEqual(m.barOf({ at: 1, ms: 0, model_ms: 0, tools_ms: 0, wait_ms: 0, tok_s: null, model: "" }, 0), { whole: 0, model: 0, tools: 0, wait: 0 });
  assert.equal(m.barOf({ at: 1, ms: 1, model_ms: 1, tools_ms: 0, wait_ms: 0, tok_s: null, model: "" }, 1_000_000).whole, 2, "a short turn is still seen");
});

test("the sparkline breaks at a turn with no speed and draws a lone speed as a dot", () => {
  const a = m.sparkline([10, 20, null, 40, 40, null, 5], 60, 10);
  assert.equal(a.max, 40);
  assert.deepEqual(a.lines, ["0,7.5 10,5", "30,0 40,0"]);
  assert.deepEqual(a.dots, [[60, 8.8]]);
  assert.deepEqual(m.sparkline([null, null], 60, 10), { lines: [], dots: [], max: 0 });
  assert.deepEqual(m.sparkline([], 60, 10), { lines: [], dots: [], max: 0 });
  assert.deepEqual(m.sparkline([7], 60, 10).dots, [[0, 0]]);
});

test("a session's cost is said in its own currency, and an estimate is marked", () => {
  const [a, b] = m.dataOf({ sessions: [{ cost: 0.5, currency: "EUR", cost_approx: true }, { cost: 2 }] }).sessions;
  assert.equal(m.moneyWords(a.cost, a.currency, a.cost_approx), "~0.500 EUR");
  assert.equal(m.moneyWords(b.cost, b.currency, b.cost_approx), "$2.00");
  assert.equal(m.moneyWords(null, "EUR"), "not known");
});
