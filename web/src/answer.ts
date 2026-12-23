// An answer's footer and its rating, as the native window draws them: the model, how long the turn took (the model's
// part, the calls' and the wait for the person in its tooltip), the tokens, and the thumbs with what is said with
// them. Plain functions, so the page and its tests share them.

/** What a turn used, as the session says it at its end and keeps it with its last answer. */
export type Usage = {
  prompt?: number;
  cached?: number;
  completion?: number;
  ms?: number;
  tools_ms?: number;
  wait_ms?: number;
  model?: string;
  cost?: number;
  /** The cost's currency, as the person labelled their prices, and whether some of the cost is an estimate. */
  currency?: string;
  cost_approx?: boolean;
  /** Speed of the model's calls, where they measured it (optional: sessions from before have none). */
  first_ms?: number;
  gen_ms?: number;
  gen_tokens?: number;
  tok_s?: number;
  think_ms?: number;
  think_tokens?: number;
  retries?: number;
};

/** The person's rating of an answer, as the session keeps it. */
export type Rating = { up: boolean; reason?: string; comment?: string; share?: boolean };

/** The reasons a down vote may give, as Arena names them. */
export const REASONS: [string, string][] = [
  ["wrong", "Wrong"],
  ["incomplete", "Incomplete"],
  ["too_long", "Too long"],
  ["unsafe", "Unsafe"],
  ["ignored_instructions", "Ignored instructions"],
  ["other", "Other"],
];

/** How long, as the chat says it: "12 s", "2 min 5 s" (a part of a second is a second). */
export function duration(ms: number): string {
  const s = Math.max(Math.ceil(ms / 1000), ms > 0 ? 1 : 0);
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
}

/** When the running turn began on this page's clock (`here`, its now): as long before it as the session's clock
 * says the turn began (`at`) before its own now (`now`); either not said, just now. A page on another machine, whose
 * clock is off, still counts right. */
export function startedHere(at: unknown, now: unknown, here: number): number {
  const since = typeof at === "number" && typeof now === "number" ? Math.max(0, now - at) : 0;
  return here - since;
}

/** How long a running turn has run, as it ticks: whole seconds gone by. */
export function runningWords(began: number, now: number): string {
  const s = Math.floor(Math.max(0, now - began) / 1000);
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
}

/** Tokens in short: 950, 8.6K, 12K, 1.2M. */
export function tokens(n: number): string {
  const short = (v: number, unit: string) => (v < 10 ? v.toFixed(1) : v.toFixed(0)).replace(/\.0$/, "") + unit;
  if (n < 1000) return String(n);
  if (n < 1_000_000) return short(n / 1000, "K");
  return short(n / 1_000_000, "M");
}

/** A short time, as the speed words say it: "0.8 s", "3.2 s" under ten seconds, then as the chat says it. */
export function shortTime(ms: number): string {
  if (ms >= 10_000) return duration(ms);
  return `${(Math.max(ms, 0) / 1000).toFixed(1)} s`;
}

/** Tokens a second: "41 tok/s", "3.5 tok/s" under ten. Empty when not measured. */
export function speedWords(tokS: number | undefined): string {
  if (tokS === undefined || !(tokS > 0)) return "";
  const tenth = Math.round(tokS * 10) / 10;
  return `${tenth < 10 ? tenth.toFixed(1).replace(/\.0$/, "") : Math.round(tokS)} tok/s`;
}

/** The speed's part of the footer: "41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K)" (what was not measured
 * left out, so a session from before says nothing here). */
export function speedParts(u: Usage): string[] {
  const parts: string[] = [];
  const speed = speedWords(u.tok_s);
  if (speed) parts.push(speed);
  if (u.first_ms !== undefined) parts.push(`first token ${shortTime(u.first_ms)}`);
  const [tms, ttok] = [u.think_ms ?? 0, u.think_tokens ?? 0];
  if (tms > 0 || ttok > 0) {
    const time = tms > 0 ? shortTime(tms) : "";
    const count = ttok > 0 ? `(${tokens(ttok)})` : "";
    parts.push(["thinking", time, count].filter(Boolean).join(" "));
  }
  return parts;
}

/** A cost with its currency: "$0.012", "$1.25", "0.012 EUR", "~$0.000125" ("~": some of it is an estimate). A sign goes
 * before the amount, a word after it; an amount too small for three digits is said with six. */
export function costWords(cost: number, currency = "$", approx = false): string {
  let number = cost >= 1 ? cost.toFixed(2) : cost.toFixed(3);
  if (cost > 0 && cost < 0.01) number = cost.toFixed(6).replace(/0{1,3}$/, "");
  const label = currency || "$";
  return (approx ? "~" : "") + (/^\p{L}/u.test(label) ? `${number} ${label}` : `${label}${number}`);
}

/** The footer's line: "qwen · 12 s · 41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K) · 8.6K in (73% cached) ·
 * 1.2K out · $0.012" (what is not said left out). */
export function footerLine(u: Usage): string {
  const parts: string[] = [];
  if (u.model) parts.push(u.model);
  if (u.ms) parts.push(duration(u.ms));
  parts.push(...speedParts(u));
  const [prompt, cached, completion] = [u.prompt ?? 0, u.cached ?? 0, u.completion ?? 0];
  if (prompt + completion > 0) {
    const share = cached > 0 && prompt > 0 ? ` (${Math.floor((cached * 100) / prompt)}% cached)` : "";
    parts.push(`${tokens(prompt)} in${share} · ${tokens(completion)} out`);
  }
  if (u.cost != null) parts.push(costWords(u.cost, u.currency, u.cost_approx));
  return parts.join(" · ");
}

/** Where the time went: "Took 1 min 5 s: 1 min 0 s of work (the model 40 s, the calls 20 s) and 5 s waiting for
 * you". Waiting for the person is not the work's. The whole alone when its parts were not measured (a turn of the
 * terminal's). Empty when no time is said. */
export function timeTip(u: Usage): string {
  const ms = u.ms ?? 0;
  if (!ms) return "";
  if (u.tools_ms === undefined && u.wait_ms === undefined) return `Took ${duration(ms)}`;
  // Said in whole seconds that add up: the model's and the calls' make the work, the work's and the wait's the whole
  // (the calls' as they are, the model's what is left of the work, the wait's what is left of the whole).
  const secs = (v: number) => Math.ceil(v / 1000);
  const wait = Math.min(u.wait_ms ?? 0, ms);
  const tools = Math.min(u.tools_ms ?? 0, ms - wait);
  let split = `the model ${duration(Math.max(0, secs(ms - wait) - secs(tools)) * 1000)}`;
  if (tools > 0) split += `, the calls ${duration(tools)}`;
  const waited = secs(ms) - secs(ms - wait);
  if (waited > 0) return `Took ${duration(ms)}: ${duration(ms - wait)} of work (${split}) and ${duration(waited * 1000)} waiting for you`;
  return `Took ${duration(ms)}: ${split}`;
}

/** The line a turn that did not end well leaves under it, by how it ended as the session says it (`ended`:
 * "stopped", "failed" with its `error`, "interrupted"): none for one that ended well, or still runs. With the time it
 * took (`after`) when it has no answer whose footer says it. The same live (`turn_end`) and read back. */
export function endLine(ended: string, error?: string | null, after?: number): { kind: "notice" | "error"; text: string } | undefined {
  const took = after ? duration(after) : "";
  switch (ended) {
    case "stopped":
      return { kind: "notice", text: took ? `Stopped after ${took}.` : "Stopped." };
    case "failed": {
      const said = error ?? "The turn failed.";
      return { kind: "error", text: took ? `${said} (after ${took})` : said };
    }
    case "interrupted":
      return { kind: "error", text: "Interrupted: Code Arena closed before the turn ended." };
    default:
      return undefined;
  }
}

/** The end line a message read back says (the session keeps how a turn ended on its last message), with the turn's
 * time when the model said nothing in it (kept on that message then). */
export function storedEndLine(m: { role: string; ended?: string | null; error?: string | null; usage?: Usage }) {
  return endLine(m.ended ?? "", m.error, m.role !== "assistant" ? m.usage?.ms : undefined);
}

/** What the speed was measured over: "41 tok/s over 10 s of writing (410 tokens); the first token took 0.8 s on
 * average; 2 tries again". Empty when nothing was measured. */
export function speedTip(u: Usage): string {
  const parts: string[] = [];
  if (u.tok_s !== undefined && u.gen_ms && u.gen_tokens) {
    parts.push(`${speedWords(u.tok_s)} over ${shortTime(u.gen_ms)} of writing (${u.gen_tokens.toLocaleString("en-US")} tokens)`);
  }
  if (u.first_ms !== undefined) parts.push(`the first token took ${shortTime(u.first_ms)} on average`);
  if (u.retries) parts.push(`${u.retries} ${u.retries === 1 ? "try" : "tries"} again`);
  const said = parts.join("; ");
  return said ? said[0].toUpperCase() + said.slice(1) : "";
}

/** The footer's tooltip: where the time went, the speed, then the tokens exactly. */
export function footerTip(u: Usage): string {
  const [prompt, cached, completion] = [u.prompt ?? 0, u.cached ?? 0, u.completion ?? 0];
  const exact = (n: number) => n.toLocaleString("en-US");
  const tokensSaid =
    prompt + completion > 0
      ? `${exact(prompt)} tokens in${cached > 0 ? `, ${exact(cached)} of them cached` : ""}; ${exact(completion)} tokens out`
      : "";
  return [timeTip(u), speedTip(u), tokensSaid].filter(Boolean).join("\n");
}

/** What `state.rating` says: whether answers can be rated, and whether the chat is kept in Arena (the box offers
 * to share it with the admins only then). A session before said one bool for both. */
export function canRate(v: unknown): { can: boolean; arena: boolean } {
  if (typeof v === "boolean") return { can: v, arena: v };
  const o = (v ?? {}) as { can?: unknown; arena?: unknown };
  return { can: o.can === true, arena: o.arena === true };
}

/** A rating as the session says it (`rating`, or a bool from a session before); undefined: none. */
export function ratingOf(v: unknown): Rating | undefined {
  if (typeof v === "boolean") return { up: v };
  const o = v as Rating | null | undefined;
  if (!o || typeof o.up !== "boolean") return undefined;
  return { up: o.up, reason: o.reason, comment: o.comment, share: o.share === true };
}

/** The `rate` the session is asked for: question `q`'s answer rated up or down with what the box says, or taken back
 * (`up` null). The chat is shared only when it is kept in Arena. */
export function rateRequest(q: number, up: boolean | null, reason = "", comment = "", share = false, arena = false): Record<string, unknown> {
  const m: Record<string, unknown> = { type: "rate", q, key: `rate:${q}` };
  if (up === null) {
    m.clear = true;
    return m;
  }
  m.up = up;
  m.share = share && arena;
  if (!up && reason) m.reason = reason;
  if (comment.trim()) m.comment = comment.trim();
  return m;
}
