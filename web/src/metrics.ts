// The Metrics view's data and the live line, as the page keeps them. The session works the numbers out (`metrics`,
// asked for, answered ready to draw) and says `live` while a turn writes; this file takes them in and holds the plain
// functions the view draws with, so a test can run them without a page. Nothing here is sent anywhere but to the
// session the page is connected to.
import { createStore } from "solid-js/store";
import { listen, send } from "./stream.ts";
import { costWords, duration, shortTime, speedWords, tokens } from "./answer.ts";

export type Scope = "session" | "project" | "all";

export type TurnPoint = { at: number; ms: number; model_ms: number; tools_ms: number; wait_ms: number; tok_s: number | null; model: string };
export type SessionRow = { id: string; day: string; turns: number; ms: number; cost: number | null; currency?: string; cost_approx?: boolean; prompt: number; completion: number };
export type ToolRow = { tool: string; ms: number; calls: number };
export type Totals = {
  turns: number;
  ms: number;
  work_ms: number;
  wait_ms: number;
  tools_ms: number;
  prompt: number;
  cached: number;
  completion: number;
  cost: number | null;
  tok_s: number | null;
  tok_s_median: number | null;
  tok_s_p95: number | null;
  first_token_ms: number | null;
  think_ms: number;
  thinking_percent: number | null;
};
export type Data = { total: Totals; tool_calls: number; cost_known: boolean; turns: TurnPoint[]; sessions: SessionRow[]; tools: ToolRow[] };

/** What the page asks with: its replies are the ones with this key (the other faces' are not its own). */
export const KEY = "web";

const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const numOrNull = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const list = (v: unknown): any[] => (Array.isArray(v) ? v.filter((x) => typeof x === "object" && x !== null) : []);

/** A reply read as the view draws it: a missing or odd field is none (never a failure), so an older or newer session
 * does not break the view. */
export function dataOf(m: any): Data {
  const t = m?.total ?? {};
  return {
    total: {
      turns: num(t.turns),
      ms: num(t.ms),
      work_ms: num(t.work_ms),
      wait_ms: num(t.wait_ms),
      tools_ms: num(t.tools_ms),
      prompt: num(t.prompt),
      cached: num(t.cached),
      completion: num(t.completion),
      cost: numOrNull(t.cost),
      tok_s: numOrNull(t.tok_s),
      tok_s_median: numOrNull(t.tok_s_median),
      tok_s_p95: numOrNull(t.tok_s_p95),
      first_token_ms: numOrNull(t.first_token_ms),
      think_ms: num(t.think_ms),
      thinking_percent: numOrNull(t.thinking_percent),
    },
    tool_calls: num(m?.tool_calls),
    cost_known: m?.cost_known === true,
    turns: list(m?.turns).map((x) => ({
      at: num(x.at),
      ms: num(x.ms),
      model_ms: num(x.model_ms),
      tools_ms: num(x.tools_ms),
      wait_ms: num(x.wait_ms),
      tok_s: numOrNull(x.tok_s),
      model: String(x.model ?? ""),
    })),
    sessions: list(m?.sessions).map((x) => ({
      id: String(x.id ?? ""),
      day: String(x.day ?? ""),
      turns: num(x.turns),
      ms: num(x.ms),
      cost: numOrNull(x.cost),
      ...(typeof x.currency === "string" ? { currency: x.currency } : {}),
      ...(x.cost_approx === true ? { cost_approx: true } : {}),
      prompt: num(x.prompt),
      completion: num(x.completion),
    })),
    tools: list(m?.tools).map((x) => ({ tool: String(x.tool ?? ""), ms: num(x.ms), calls: num(x.calls) })),
  };
}

export const [metrics, setMetrics] = createStore<{ open: boolean; scope: Scope; loading: boolean; error?: string; data?: Data }>({
  open: false,
  scope: "session",
  loading: false,
});

/** What the running turn has written so far and how fast it writes now (none: not writing, or no turn runs). */
export const [live, setLive] = createStore<{ tokens?: number; tokS?: number | null }>({});

/** Asks for the numbers of `scope`. The reply is read when it comes (nothing is worked out per frame). */
export function ask(scope: Scope = metrics.scope): void {
  setMetrics({ scope, loading: true, error: undefined });
  if (!send({ type: "metrics", key: `${KEY}:${scope}`, scope })) setMetrics({ loading: false, error: "Not connected." });
}

/** Opens the view (and asks) or closes it. */
export function toggle(): void {
  const open = !metrics.open;
  setMetrics("open", open);
  if (open) ask();
}

/** One message from the session: the view's data, the live line, and the end of a turn (which clears the line and
 * asks again while the view is open). */
export function onMetricsMessage(m: any): void {
  switch (m?.type) {
    case "metrics":
      // Another face's reply, or one for a scope the person has since left, is not this page's.
      if (m.key !== `${KEY}:${metrics.scope}`) return;
      if (typeof m.error === "string") setMetrics({ loading: false, error: m.error });
      else setMetrics({ loading: false, error: undefined, data: dataOf(m) });
      break;
    case "live":
      setLive({ tokens: num(m.tokens), tokS: numOrNull(m.tok_s) });
      break;
    case "turn_start":
      setLive({ tokens: undefined, tokS: undefined });
      break;
    case "turn_end":
      setLive({ tokens: undefined, tokS: undefined });
      // Only the session's own numbers: the project's and all time's are a scan of the store, asked for by hand.
      if (metrics.open && metrics.scope === "session") ask();
      break;
    case "state":
      if (m.running !== true) setLive({ tokens: undefined, tokS: undefined });
      break;
  }
}

listen(onMetricsMessage);

/** The live line under the clock: "~1.2K tokens · ~38 tok/s" (the tokens are counted from the words, so "~"; the
 * speed only while it writes). Empty when nothing has been written. */
export function liveWords(l: { tokens?: number; tokS?: number | null }): string {
  if (!l.tokens || l.tokens <= 0) return "";
  const parts = [`~${tokens(l.tokens)} tokens`];
  const speed = l.tokS ? speedWords(l.tokS) : "";
  if (speed) parts.push(`~${speed}`);
  return parts.join(" · ");
}

/** Money as the view says it: "not known" when the model's price is not (never $0). */
export function moneyWords(cost: number | null | undefined, currency?: string, approx?: boolean): string {
  if (cost === null || cost === undefined) return "not known";
  return costWords(cost, currency, approx);
}

/** The totals as one line: "12 turns · 4 min 5 s · 41 tok/s (median 38, p95 52) · 8.6K in · 1.2K out". */
export function totalsLine(t: Totals): string {
  const parts = [`${t.turns} ${t.turns === 1 ? "turn" : "turns"}`];
  if (t.ms > 0) parts.push(duration(t.ms));
  const speed = speedWords(t.tok_s ?? undefined);
  if (speed) {
    const spread = t.tok_s_median && t.tok_s_p95 ? ` (median ${Math.round(t.tok_s_median)}, p95 ${Math.round(t.tok_s_p95)})` : "";
    parts.push(speed + spread);
  }
  if (t.first_token_ms !== null) parts.push(`first token ${shortTime(t.first_token_ms)}`);
  parts.push(`${tokens(t.prompt)} in · ${tokens(t.completion)} out`);
  return parts.join(" · ");
}

/** A turn's bar: the width of the whole as a share of the longest turn, and each part's share of the whole (they add
 * up to 100 where the turn has time). */
export function barOf(t: TurnPoint, longest: number): { whole: number; model: number; tools: number; wait: number } {
  if (t.ms <= 0 || longest <= 0) return { whole: 0, model: 0, tools: 0, wait: 0 };
  const share = (v: number) => Math.max(0, Math.min(100, (100 * v) / t.ms));
  const tools = share(t.tools_ms);
  const wait = Math.min(share(t.wait_ms), 100 - tools);
  return { whole: Math.max(2, Math.min(100, (100 * t.ms) / longest)), model: 100 - tools - wait, tools, wait };
}

/** The speeds of the turns as lines to draw in a box `w` by `h`: a turn with no speed breaks the line, so a gap is not
 * drawn as a speed of zero. One string of points for each stretch. */
export function sparkline(values: (number | null)[], w: number, h: number): { lines: string[]; dots: [number, number][]; max: number } {
  const max = values.reduce<number>((a, v) => (v !== null && v > a ? v : a), 0);
  const lines: string[] = [];
  const dots: [number, number][] = [];
  if (max <= 0) return { lines, dots, max: 0 };
  const step = values.length > 1 ? w / (values.length - 1) : 0;
  const at = (v: number, i: number): [number, number] => [Math.round(i * step * 10) / 10, Math.round((h - (v / max) * h) * 10) / 10];
  let run: [number, number][] = [];
  const end = () => {
    if (run.length > 1) lines.push(run.map(([x, y]) => `${x},${y}`).join(" "));
    else if (run.length === 1) dots.push(run[0]);
    run = [];
  };
  values.forEach((v, i) => (v === null || !(v > 0) ? end() : run.push(at(v, i))));
  end();
  return { lines, dots, max };
}
