// The agent's question before a call that needs a yes, in the same words as the native window's
// (crates/ca-native/src/agent/ask.rs): what it would do, what else the call was asked with, how a command waits, Laya's
// reading of it, and Allow, Always for this session (only when the session offers it, with its sentence on what it
// spares), Deny. Answered, a plain Allow leaves nothing unless Laya read the call as risky, and so does a Deny its call's
// line says already (`showsRow` in thread.ts); the rest leave a row.

/** From this likelihood on, Laya's line is a warning (the driver asks even in yolo then). */
const RISKY = 0.6;

/** Laya's reading of a command, each from 0 to 1. */
export type Risk = { destructive: number; outside: number; network: number };

/** A question as the session put it (`ask`). */
export type Asked = {
  tool: string;
  /** What the call is about, past how a command waits. */
  subject: string;
  title: string;
  /** What "always" would spare; none when the call asks every time (and no Always is offered). */
  always?: string;
  risk?: Risk;
  timeless: boolean;
  background: boolean;
  /** What the call was asked with (none: not said). */
  arguments?: unknown;
};

/** A call's subject past how a command waits, which the question says on a line of its own. */
export function plain(subject: string): string {
  for (const p of ["[no time limit] ", "[in the background] "]) if (subject.startsWith(p)) return subject.slice(p.length);
  return subject;
}

function riskOf(v: unknown): Risk | undefined {
  if (!v || typeof v !== "object" || Array.isArray(v)) return undefined;
  const o = v as Record<string, unknown>;
  const f = (k: string) => (typeof o[k] === "number" ? (o[k] as number) : 0);
  return { destructive: f("destructive"), outside: f("outside"), network: f("network") };
}

/** The question of an `ask` message. */
export function askOf(m: Record<string, unknown>): Asked {
  const s = (k: string) => (typeof m[k] === "string" ? (m[k] as string) : "");
  return {
    tool: s("tool"),
    subject: plain(s("subject")),
    title: s("title"),
    always: s("always") || undefined,
    risk: riskOf(m.risk),
    timeless: m.timeless === true,
    background: m.background === true,
    arguments: m.arguments ?? undefined,
  };
}

/** Whether any likelihood is 60% or more. */
export function asks(r: Risk): boolean {
  return r.destructive >= RISKY || r.outside >= RISKY || r.network >= RISKY;
}

/** "Laya: destructive 96%, outside the workspace 93%, network 3%". */
export function riskLine(r: Risk): string {
  const pc = (v: number) => Math.round(Math.min(1, Math.max(0, v)) * 100);
  return `Laya: destructive ${pc(r.destructive)}%, outside the workspace ${pc(r.outside)}%, network ${pc(r.network)}%`;
}

/** How the command waits: "With no time limit", "In the background"; none for the rest. */
export function waits(a: Asked): string | undefined {
  if (a.background) return "In the background";
  if (a.timeless) return "With no time limit";
  return undefined;
}

/** What the call was asked with that the question does not say already (its subject, how a command waits): an edit's
 * text, a command's other options. None when there is none. */
export function more(a: Asked): unknown {
  const v = a.arguments;
  if (v === undefined || v === null) return undefined;
  if (typeof v !== "object" || Array.isArray(v)) return v;
  const rest = Object.entries(v as Record<string, unknown>).filter(
    ([k, x]) => x !== a.subject && k !== "no_time_limit" && k !== "background",
  );
  return rest.length ? Object.fromEntries(rest) : undefined;
}

/** Arguments as the card shows them: short ones as "name value", long texts as code, the rest as JSON. */
export function shownArguments(v: unknown): { short: [string, string][]; code: [string, string][]; rest?: string } {
  const out: { short: [string, string][]; code: [string, string][]; rest?: string } = { short: [], code: [], rest: undefined };
  if (v === undefined || v === null) return out;
  if (typeof v !== "object" || Array.isArray(v)) {
    out.rest = JSON.stringify(v, null, 2);
    return out;
  }
  const rest: Record<string, unknown> = {};
  for (const [k, x] of Object.entries(v as Record<string, unknown>)) {
    if (typeof x === "string") (x.includes("\n") || [...x].length > 120 ? out.code : out.short).push([k, x]);
    else if (x === null || typeof x === "number" || typeof x === "boolean") out.short.push([k, String(x)]);
    else rest[k] = x;
  }
  if (Object.keys(rest).length) out.rest = JSON.stringify(rest, null, 2);
  return out;
}

/** What the card says once answered (a plain Allow of a call not read as risky leaves no row: `leavesRow`). */
export function said(answer: string): string {
  return (
    {
      no: "Denied",
      always: "Always allowed for this session:",
      yes: "Allowed",
      gone: "No longer asked: the turn ended",
      mode: "No longer asked: the mode now refuses it",
    } as Record<string, string>
  )[answer] ?? "";
}

/** Whether an answered question leaves a row in the thread: all but a plain Allow, whose call's line says it ran; a
 * plain Allow of a call Laya read as risky leaves one too, so what was let through stays on record. */
export function leavesRow(answer: string | undefined, risk: Risk | undefined): boolean {
  return answer !== "yes" || (risk !== undefined && asks(risk));
}

/** The waiting question's buttons: each one's words, the answer it sends and its class. Always is offered only where
 * the session says what it would spare. */
export function choices(a: Asked): [string, "yes" | "always" | "no", string?][] {
  const always: [string, "always"][] = a.always ? [["Always for this session", "always"]] : [];
  return [["Allow", "yes", "primary"], ...always, ["Deny", "no", "quiet"]];
}

/** The mark of an answered question's row: allowed, denied, or no longer asked. */
export function mark(answer: string): "check" | "denied" | "info" {
  return answer === "yes" || answer === "always" ? "check" : answer === "no" ? "denied" : "info";
}
