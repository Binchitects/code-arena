// The one list, as the engine tells it in parts: which rows there are, in which order, and which of them stand where on
// the screens Work and History.
import type { Screen } from "./nav.ts";
import { dayOf, dayWords } from "./when.ts";

export type Kind = "chat" | "task" | "sub-agent" | "loop" | "schedule" | "arena";
export type State = "waiting" | "working" | "failed" | "interrupted" | "stopped" | "done" | "idle";
export type Row = {
  row: string;
  was?: string;
  kind: Kind;
  state: State;
  title: string;
  folder?: string;
  now?: string;
  since?: number;
  updated: number;
  first?: string;
  files?: { count: number; added: number; removed: number };
  cost?: number;
  cost_approx?: boolean;
  open?: "window" | "page" | "editor" | "terminal" | "run" | "phone" | "elsewhere";
  way: "computer" | "arena" | "kept";
  follow: boolean;
  write: boolean;
  why?: string;
  ask?: string;
  seen?: boolean;
};

export type List = {
  /** Whether a first part came yet. */
  there: boolean;
  rows: Row[];
  /** There is more: asked for with it. */
  after?: string;
  /** When what is shown was read. */
  at?: number;
  /** The kept copy: grey, with its time. */
  old: boolean;
  /** Rows of the list before this one that the parts so far have not told of: they stand until the rest came, so that
   * a list told anew does not shrink under the reader's finger. */
  before: string[];
  /** The names rows had, and have now. */
  names: Record<string, string>;
};

export const NONE: List = { there: false, rows: [], old: false, before: [], names: {} };

type Part = { part?: unknown; rows?: unknown; gone?: unknown; after?: unknown; at?: unknown; old?: unknown };

const failed = (r: Row) => r.state === "failed" || r.state === "interrupted";

/** What waits for the person, what works, what went wrong and was not looked at, then the others. */
function place(r: Row): number {
  return r.state === "waiting" ? 0 : r.state === "working" ? 1 : failed(r) && !r.seen ? 2 : 3;
}

export function order(a: Row, b: Row): number {
  return place(a) - place(b) || b.updated - a.updated || (a.row < b.row ? -1 : a.row > b.row ? 1 : 0);
}

/** The name a row has now. */
export function nameOf(list: Pick<List, "names">, row: string): string {
  for (let i = 0; i < 8; i++) {
    const next = list.names[row];
    if (!next || next === row) break;
    row = next;
  }
  return row;
}

/** The list after a part of it came. */
export function taken(list: List, m: Part & Record<string, unknown>): List {
  const came = (Array.isArray(m.rows) ? m.rows : []).filter((r): r is Row => !!r && typeof r.row === "string");
  const after = typeof m.after === "string" ? m.after : undefined;
  const names = { ...list.names };
  for (const r of came) if (r.was && r.was !== r.row) names[r.was] = r.row;
  // A name that is a row's again is no old name.
  for (const r of came) delete names[r.row];
  const gone = new Set([...(Array.isArray(m.gone) ? m.gone : []), ...came.flatMap((r) => (r.was ? [r.was] : []))]);
  for (const r of came) gone.delete(r.row);

  const rows = new Map(list.rows.filter((r) => !gone.has(r.row)).map((r) => [r.row, r]));
  let before = new Set(list.before);
  if (m.part === "first") before = new Set(rows.keys());
  for (const r of came) {
    rows.set(r.row, r);
    before.delete(r.row);
  }
  const more = m.part === "change" ? (after ?? list.after) : after;
  if (m.part !== "change") {
    // Of the rows before, those that would have come by now are not there any more.
    const last = came[came.length - 1];
    for (const name of before) {
      const r = rows.get(name);
      if (!r || !more || (last && order(r, last) < 0)) {
        rows.delete(name);
        before.delete(name);
      }
    }
  }
  return {
    there: true,
    rows: [...rows.values()].sort(order),
    after: more,
    at: typeof m.at === "number" ? m.at : list.at,
    old: m.old === true,
    before: [...before].filter((n) => rows.has(n)),
    names,
  };
}

export type Groups = { needs: Row[]; running: Row[]; finished: Row[] };

/** Work's three groups. Finished: today's. */
export function groups(rows: readonly Row[], now: number): Groups {
  const out: Groups = { needs: [], running: [], finished: [] };
  const today = dayOf(now);
  for (const r of rows) {
    const p = place(r);
    if (p === 0 || p === 2) out.needs.push(r);
    else if (p === 1) out.running.push(r);
    else if (dayOf(r.updated) === today) out.finished.push(r);
  }
  return out;
}

const newer = (a: Row, b: Row) => b.updated - a.updated || (a.row < b.row ? -1 : 1);

/** The last few there are, to go on with. */
export const newest = (rows: readonly Row[], most: number): Row[] => [...rows].sort(newer).slice(0, most);

/** History: every row by its day, the newest first. */
export function days(rows: readonly Row[], now: number): { day: string; rows: Row[] }[] {
  const out: { day: string; rows: Row[] }[] = [];
  let last: number | undefined;
  for (const r of [...rows].sort(newer)) {
    const d = dayOf(r.updated);
    if (d !== last) out.push({ day: dayWords(r.updated, now), rows: [] });
    last = d;
    out[out.length - 1]!.rows.push(r);
  }
  return out;
}

const STATES: Record<State, string> = {
  waiting: "Waits for you",
  working: "Working",
  failed: "Failed",
  interrupted: "Interrupted",
  stopped: "Stopped",
  done: "Done",
  idle: "",
};
export const stateWords = (s: State): string => STATES[s] ?? "";

const KINDS: Record<Kind, string> = { chat: "", task: "Background task", "sub-agent": "Sub-agent", loop: "Loop", schedule: "Schedule", arena: "Arena agent" };
/** What a row is, where it is no chat. A task the person began carries it in its name. */
export const whatOf = (r: Row): string => kindWords(r.kind === "sub-agent" && r.row.split("/")[1]?.startsWith("yours-") ? "task" : r.kind);

/** The screen a row opens: a sub-agent's or a background task's is its own report, which its session's thread does not have. */
export function screenOfRow(r: Row): Screen {
  const id = r.kind === "sub-agent" ? r.row.split("/")[1] : undefined;
  return id ? { at: "task", row: r.row, id } : { at: "chat", row: r.row };
}

export const kindWords = (k: Kind): string => KINDS[k] ?? "";

/** A folder by its last name; "Arena" for a chat that has none. */
export function folderName(folder: string | undefined): string {
  if (!folder) return "Arena";
  const parts = folder.split(/[/\\]+/).filter(Boolean);
  return parts[parts.length - 1] ?? folder;
}

const OPEN: Partial<Record<NonNullable<Row["open"]>, string>> = {
  terminal: "open in a terminal",
  run: "runs from a script",
  elsewhere: "open on another computer",
};
/** Where it is open, when that is why it can only be read here. */
export const openWords = (r: Row): string => (r.open && !r.write ? (OPEN[r.open] ?? "") : "");

/** An answer's first line for the list: without the signs of its Markdown. */
export const firstWords = (line: string): string =>
  line.replace(/^\s*(#{1,6}\s+|>\s+|[-*+]\s+|\d+[.)]\s+)+/, "").replace(/\*\*|__|`/g, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").trim();

/** A row as it is read out, one button: what it is, how it stands, where, and `time` in words. */
export function saidOf(r: Row, time: string): string {
  const lower = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);
  const stands = r.state === "waiting" || r.state === "working" ? r.now || stateWords(r.state) : stateWords(r.state);
  const files = r.files?.count ? (r.files.count === 1 ? "1 file changed" : `${r.files.count} files changed`) : "";
  return [r.title || "Chat without a title", lower(stands), lower(whatOf(r)), folderName(r.folder), openWords(r), files, time].filter(Boolean).join(", ");
}
