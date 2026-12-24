// The agent's question before a call that needs a yes, in the same words as the native window's
// (crates/ca-native/src/agent/ask.rs): what it would do, what else the call was asked with, how a command waits, Laya's
// reading of it, and Allow, Always for this session (only when the session offers it, with its sentence on what it
// spares), Deny. Answered, a plain Allow leaves nothing unless Laya read the call as risky, and so does a Deny its call's
// line says already (`showsRow` in thread.ts); the rest leave a row.

/** From this likelihood on, Laya's line is a warning (the driver asks even in yolo then). */
const RISKY = 0.6;

/** Laya's reading of a command, each from 0 to 1. */
export type Risk = { destructive: number; outside: number; network: number };

/** A line of a change: '-' taken away, '+' put in, ' ' around them, '…' lines left out; its number in the old and in the
 * new text (0: not in it, or not known). */
export type ChangeLine = { op: string; old: number; new: number; text: string };

/** One change of an edit that is asked about (`change`): what is said over its lines (the place where it is named by
 * line, a new file, every place, what a text not compared with its file is), its lines, and how many changed lines more
 * it has. */
export type Change = { heads: string[]; lines: ChangeLine[]; more: number; numbered: boolean };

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
  /** What an edit would change (none: no edit, or a session that does not say it). */
  change?: Change[];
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

/** A change as the session says it (`lines: [[op, old, new, text]]`); none when it cannot be read. */
export function changeOf(v: unknown): Change | undefined {
  if (!v || typeof v !== "object" || !Array.isArray((v as Record<string, unknown>).lines)) return undefined;
  const o = v as Record<string, unknown>;
  const n = (x: unknown) => (typeof x === "number" ? x : 0);
  const lines: ChangeLine[] = [];
  let last = [0, 0];
  for (const l of o.lines as unknown[]) {
    if (!Array.isArray(l)) return undefined;
    const row = { op: String(l[0]), old: n(l[1]), new: n(l[2]), text: String(l[3] ?? "") };
    // Numbers that do not follow each other: lines are left out.
    const jumps = (now: number, before: number) => now > 0 && before > 0 && now !== before + 1;
    if (jumps(row.old, last[0]) || jumps(row.new, last[1])) lines.push({ op: "…", old: 0, new: 0, text: "" });
    last = [row.old || last[0], row.new || last[1]];
    lines.push(row);
  }
  const more = n(o.more);
  const heads = [
    typeof o.at === "string" ? `line ${o.at}` : "",
    o.created === true ? "New file:" : "",
    o.everywhere === true ? "In every place that has this text:" : "",
    ...(typeof o.note === "string" ? o.note.split("\n") : []),
    lines.length || more ? "" : "No line changes.",
  ].filter(Boolean);
  return { heads, lines, more, numbered: lines.some((l) => l.old > 0 || l.new > 0) };
}

/** The changes of a question; none when one of them cannot be read (its arguments are shown then). */
function changesOf(v: unknown): Change[] | undefined {
  if (!Array.isArray(v) || !v.length) return undefined;
  const all = v.map(changeOf);
  return all.every((c) => c !== undefined) ? (all as Change[]) : undefined;
}

/** "… N more changed lines". */
export function moreLines(n: number): string {
  return `… ${n} more changed line${n === 1 ? "" : "s"}`;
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
    change: changesOf(m.change),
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

/** The arguments of an edit that its changes show in their stead. */
const IN_CHANGE = ["edits", "old_string", "new_string", "content", "source", "tag", "read_tag", "first", "at", "numbered"];

/** What the call was asked with that the question does not say already (its subject, how a command waits): an edit's
 * text where its changes are not shown, a command's other options. None when there is none. */
export function more(a: Asked): unknown {
  const v = a.arguments;
  if (v === undefined || v === null) return undefined;
  if (typeof v !== "object" || Array.isArray(v)) return v;
  const rest = Object.entries(v as Record<string, unknown>).filter(
    ([k, x]) => x !== a.subject && k !== "no_time_limit" && k !== "background" && !(a.change && IN_CHANGE.includes(k)),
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
