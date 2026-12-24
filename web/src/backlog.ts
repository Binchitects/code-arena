// The backlog's board: what the driver says of a list (`backlog{…}`, crates/ca-cli/src/ide_backlog.rs) as columns, and
// the messages a change makes. No page in it: `backlog-view.tsx` draws it.

export type Status = "pending" | "in_progress" | "completed";
export type Task = {
  id: number;
  subject: string;
  status: Status;
  owner: string | null;
  blockedBy: number[];
  /** When it last changed, by which the driver knows that the page saw it as it is. Not said by an older driver. */
  updated: number | null;
  description: string;
  notes: string;
  /** Its long texts were left out: the reply was long enough. */
  cut: boolean;
};
export type List = { name: string; open: number | null; mine: boolean };
export type Board = { list: string; own: boolean; open: number; total: number; more: number; tasks: Task[]; lists: List[]; error: string; canChange: boolean };

export const COLUMNS: { status: Status; title: string }[] = [
  { status: "pending", title: "To do" },
  { status: "in_progress", title: "Doing" },
  { status: "completed", title: "Done" },
];

const text = (v: unknown) => (typeof v === "string" ? v : "");
const count = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const statusOf = (v: unknown): Status => (v === "in_progress" || v === "completed" ? v : "pending");

/** A `backlog` line as the board, whatever an older or a newer driver leaves out. */
export function boardOf(m: unknown): Board {
  const x = (m ?? {}) as Record<string, unknown>;
  const list = text(x.list);
  const lists = Array.isArray(x.lists) ? x.lists : null;
  return {
    list,
    own: x.own !== false,
    open: count(x.open),
    total: count(x.total),
    more: count(x.more),
    error: text(x.error),
    // A driver from before the board says no lists, and takes no change.
    canChange: lists !== null,
    lists: lists
      ? lists.filter((l) => l && typeof l.name === "string").map((l) => ({ name: l.name, open: typeof l.open === "number" ? l.open : null, mine: l.mine === true }))
      : [{ name: list, open: count(x.open), mine: true }],
    tasks: (Array.isArray(x.tasks) ? x.tasks : [])
      .filter((t) => t && typeof t.id === "number")
      .map((t) => ({
        id: t.id,
        subject: text(t.subject),
        status: statusOf(t.status),
        owner: text(t.owner) || null,
        blockedBy: Array.isArray(t.blockedBy) ? t.blockedBy.filter((b: unknown) => typeof b === "number") : [],
        updated: typeof t.updated === "number" ? t.updated : null,
        description: text(t.description),
        notes: text(t.notes),
        cut: t.cut === true,
      })),
  };
}

/** Whether a `backlog` line is of the list on show: the one picked, else the session's own. */
export function isShown(b: Board, picked: string | null): boolean {
  return picked === null ? b.own : b.list === picked;
}

/** The tasks of a column, in the order they were made. */
export function inColumn(tasks: Task[], status: Status): Task[] {
  return tasks.filter((t) => t.status === status).sort((a, b) => a.id - b.id);
}

/** The tasks `t` still waits for. One that is not in the list (removed, or not said) is not waited for. */
export function waitsFor(t: Task, tasks: Task[]): Task[] {
  return t.blockedBy.map((id) => tasks.find((x) => x.id === id)).filter((x): x is Task => x !== undefined && x.status !== "completed");
}

/** The column a key moves a card to: the one beside its own, or none at the edge. */
export function beside(status: Status, step: -1 | 1): Status | null {
  return COLUMNS[COLUMNS.findIndex((c) => c.status === status) + step]?.status ?? null;
}

type Message = Record<string, unknown> & { type: string };
const named = (picked: string | null) => (picked === null ? {} : { list: picked });

export function askMessage(picked: string | null): Message {
  return { type: "backlog", ...named(picked) };
}

/** A new task from the line typed; none when nothing is. */
export function addMessage(picked: string | null, subject: string): Message | null {
  const s = subject.trim();
  return s ? { type: "backlog_add", ...named(picked), subject: s } : null;
}

/** A change of a task, with the stamp it was seen by; none when nothing is to change. */
export function updateMessage(picked: string | null, t: Task, change: Partial<Pick<Task, "status" | "subject" | "description" | "owner">>): Message | null {
  const now: Record<string, unknown> = { status: t.status, subject: t.subject, description: t.description, owner: t.owner ?? "" };
  const other = Object.entries(change).map(([k, v]) => [k, typeof v === "string" ? v.trim() : ""] as const).filter(([k, v]) => v !== now[k]);
  if (!other.length) return null;
  return { type: "backlog_update", ...named(picked), id: t.id, updated: t.updated, ...Object.fromEntries(other) };
}

export function removeMessage(picked: string | null, t: Task): Message {
  return { type: "backlog_remove", ...named(picked), id: t.id, updated: t.updated };
}

/** What is told of a card that was moved, once the list says it stands there: none while it does not. */
export function movedLine(id: number, to: Status, tasks: Task[]): string {
  const t = tasks.find((x) => x.id === id);
  return t?.status === to ? `Task #${id} is in ${COLUMNS.find((c) => c.status === to)?.title}.` : "";
}

/** What a card's form says of a task. */
export type Change = Partial<Record<"subject" | "description" | "owner", string>>;

/** Whether the list has a task as its form was sent: what was typed is let go of only then, for a change may be refused. */
export function isKept(id: number, change: Change, tasks: Task[]): boolean {
  const t = tasks.find((x) => x.id === id);
  return t !== undefined && Object.entries(change).every(([k, v]) => v.trim() === (t[k as keyof Change] ?? ""));
}

/** Whether the list has a task of the line typed. */
export function isAdded(subject: string, tasks: Task[]): boolean {
  return tasks.some((t) => t.subject === subject.trim());
}

/** What the board is of, in a line. */
export function aboutLine(b: Board): string {
  const whose = b.own ? "This session's list, shared with its sub-agents" : `The list ${b.list}`;
  const more = b.more ? ` ${b.more} more are not shown.` : "";
  return `${whose}: ${b.open} open of ${b.total}. The agent keeps it with the backlog tool, and is reminded of what is open.${more}`;
}
