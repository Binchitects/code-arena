// What a turn's calls say, worked out from the calls alone, in the same words as the native window's
// (crates/ca-native/src/agent/calls.rs and activity.rs): the line they fold into ("Ran 3 commands, read 4 files,
// edited cart.rs · 1 failed", or one call's own "Ran cargo test · exit 1 · 12.4s"), the call that runs said live, the
// failures pinned under the line, and the Commands list (the commands run, with the session's jobs).
import { type ChangeLine, changeOf as linesOf, plain } from "./ask.ts";
import { changeOf } from "./host.ts";
import { saidIn } from "./question.ts";

/** A call of a tool, as the session says it (`tool_waiting`, `tool_start`, `tool_end`, a kept step's `tool_calls`). */
export type Tool = {
  id?: string;
  name: string;
  subject: string;
  arguments?: unknown;
  done: boolean;
  ok?: boolean;
  /** "waiting", "running", "denied", "failed", "skipped"; none: read `done` and `ok`. */
  status?: string;
  text?: string;
  cut?: boolean;
  ms?: number;
  /** Who let it run or refused it, in words (`decidedBy`); none: the session does not say (one of an older version). */
  by?: string;
  /** When it began to run on this page (ms since the page's start), for its seconds. */
  began?: number;
  /** The change the call made to its file (kept only where the page offers to open or revert it). */
  change?: { path: string; added: number; removed: number; created: boolean };
  /** What a change of several files did in each (`diffs`), and how many files more it changed. */
  several?: Several;
};

/** Who let a call run or refused it, as its end or the session says it (`by{word, words}`). */
export function decidedBy(v: unknown): string | undefined {
  const words = v && typeof v === "object" ? (v as { words?: unknown }).words : undefined;
  return typeof words === "string" && words ? words : undefined;
}

/** A file of a change of several. `from`: where it was, when it moved; `named`: its lines are not said. */
export type FileChange = {
  path: string;
  from?: string;
  named: boolean;
  added: number;
  removed: number;
  created: boolean;
  lines: ChangeLine[];
  more: number;
  numbered: boolean;
};
export type Several = { files: FileChange[]; more: number };

/** The files of a change of several, of a `tool_end` or a kept call; none when it has none. */
export function severalOf(m: unknown): Several | undefined {
  const v = m as { diffs?: unknown; more_files?: unknown } | null;
  if (!Array.isArray(v?.diffs)) return undefined;
  const files = v.diffs.flatMap((d: Record<string, unknown> | null): FileChange[] => {
    const one = changeOf({ diff: d });
    const { lines = [], more = 0, numbered = false } = linesOf(d) ?? {};
    return one ? [{ ...one, from: typeof d?.from === "string" ? d.from : undefined, named: d?.named === true, lines, more, numbered }] : [];
  });
  return files.length ? { files, more: typeof v.more_files === "number" ? v.more_files : 0 } : undefined;
}

/** "3 files", its lines added and removed, and how many files have lines that are not counted. */
export function severalWords(s: Several): string {
  const n = s.files.length + s.more;
  const sum = (k: "added" | "removed") => s.files.reduce((a, f) => a + f[k], 0);
  const not = s.more + s.files.filter((f) => f.named).length;
  return `${n} ${n === 1 ? "file" : "files"}, +${sum("added")} −${sum("removed")}${not ? ` · ${not} not counted` : ""}`;
}

/** What an opened file with no line to show says. */
export function noLines(f: FileChange): string | undefined {
  if (f.named) return "Its lines are not shown: it may hold secrets, or is too big.";
  return f.lines.length || f.more ? undefined : "No line changes.";
}

/** Whether a file's text before the change is kept, so that it can be compared: its lines changed and may be said, also
 * where none of them is listed because the files before it took all the room. */
export function comparable(f: FileChange): boolean {
  return !f.named && (f.lines.length > 0 || f.more > 0);
}

/** The files whose text on the disk a call changed, each where it is and where it was. */
export function pathsOf(t: { change?: { path: string }; several?: Several }): string[] {
  if (t.change) return [t.change.path];
  return (t.several?.files ?? []).flatMap((f) => (f.from ? [f.path, f.from] : [f.path]));
}

/** Which of the page's open files a call that ended may have written, to be read again. One that changes many
 * (`code_change`) does not name them: all are. */
export function wroteOf(name: unknown, subject: unknown, ok: unknown, open: readonly string[]): string[] {
  if (!ok) return [];
  if (name === "code_change") return [...open];
  const one = name === "edit_file" || name === "write_file" || name === "notebook_edit";
  return one ? open.filter((p) => p === subject) : [];
}

/** How the chat shows its calls: `codeArena.chat.toolCalls`. */
export type Mode = "collapsed" | "expanded" | "hidden";

export function modeOf(v: unknown): Mode {
  return v === "expanded" || v === "hidden" ? v : "collapsed";
}

export type State = "waiting" | "running" | "done" | "failed" | "denied" | "interrupted";

/** Where a call stands; `running`: whether its turn still runs (a call not ended in a turn that ended did not run). */
export function stateOf(t: Tool, running: boolean): State {
  if (!t.done) return !running ? "interrupted" : t.status === "waiting" ? "waiting" : "running";
  if (t.status === "denied") return "denied";
  if (t.status === "skipped") return "interrupted";
  return t.ok === false ? "failed" : "done";
}

/** Whether a call is in its turn's line: all but one that waits for the person (drawn by itself, in every mode). */
export function inLine(t: Tool, running: boolean): boolean {
  return stateOf(t, running) !== "waiting";
}

/** Whether a call that waits is the one a question not answered yet stands for (`asks`: their tools and subjects), so
 * it has no row of its own while the question's card is in the thread. A sub-agent's call keeps its line. */
export function askedFor(t: Tool, running: boolean, asks: readonly (readonly [string, string])[]): boolean {
  if (t.name === "task" || stateOf(t, running) !== "waiting") return false;
  const subject = plain(t.subject);
  return asks.some(([tool, s]) => tool === t.name && s === subject);
}

/** A turn's calls drawn: the line's (by their place) and those that wait, each by itself. */
export function groups(tools: Tool[], running: boolean): { line: number[]; alone: number[] } {
  const line: number[] = [];
  const alone: number[] = [];
  tools.forEach((t, i) => (inLine(t, running) ? line : alone).push(i));
  return { line, alone };
}

/** The calls that wait, drawn each by itself: none while a question not answered stands for it (`askedFor`; its card
 * says the call). `asks` is read only when a call waits. */
export function aloneCalls(tools: Tool[], running: boolean, asks: () => readonly (readonly [string, string])[]): Tool[] {
  const waiting = groups(tools, running).alone.map((i) => tools[i]);
  if (!waiting.length) return waiting;
  const asked = asks();
  return waiting.filter((t) => !askedFor(t, running, asked));
}

/** The calls pinned under a closed line: those that failed or were not allowed (interrupted ones are counted). */
export function pinned(tools: Tool[], running: boolean): number[] {
  const out: number[] = [];
  tools.forEach((t, i) => {
    const s = stateOf(t, running);
    if (s === "failed" || s === "denied") out.push(i);
  });
  return out;
}

/** The exit code `run_shell`'s result begins with ("Exit code 1", "Exit code 137: killed by SIGKILL"). */
export function exitOf(text: string | undefined): number | undefined {
  const m = /^Exit code (-?\d+)/.exec(text ?? "");
  return m ? Number(m[1]) : undefined;
}

/** The job a command became, as its result says it ("Job 4 runs with no time limit…"). */
export function jobOf(text: string | undefined): number | undefined {
  const m = /^Job (\d+) (runs|ended) /.exec(text ?? "");
  return m ? Number(m[1]) : undefined;
}

/** A time as the chat says one: "320 ms", "1.4s", "2m 5s". */
export function took(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  return `${Math.floor(ms / 60_000)}m ${Math.floor(ms / 1000) % 60}s`;
}

/** A call's main argument: its subject's first line, else its first short text argument. */
function argument(t: Tool): string {
  const lines = (t.subject ?? "").split("\n").filter((l) => l.trim());
  if (lines.length) return lines[0].trimEnd() + (lines.length > 1 ? " …" : "");
  const args = t.arguments && typeof t.arguments === "object" ? Object.values(t.arguments as Record<string, unknown>) : [];
  const s = args.find((v): v is string => typeof v === "string" && !!v && !v.includes("\n"));
  return s ? (s.length > 80 ? s.slice(0, 80) + "…" : s) : "";
}

const VERBS: Record<string, [string, string, string]> = {
  run_shell: ["Ran", "Running", "Run"],
  run_steps: ["Ran", "Running", "Run"],
  read_file: ["Read", "Reading", "Read"],
  edit_file: ["Edited", "Editing", "Edit"],
  write_file: ["Wrote", "Writing", "Write"],
  notebook_edit: ["Edited", "Editing", "Edit"],
  grep: ["Searched", "Searching", "Search"],
  glob: ["Searched", "Searching", "Search"],
  code_search: ["Searched", "Searching", "Search"],
  search_sessions: ["Searched", "Searching", "Search"],
  session_search: ["Searched", "Searching", "Search"],
  list_dir: ["Listed", "Listing", "List"],
  ask_person: ["Asked", "Asking", "Ask"],
  screenshot: ["Took a picture of", "Taking a picture of", "Take a picture of"],
};

/** A call's verb and main argument (`form`: 0 done, 1 doing, 2 to do). */
function said(t: Tool, form: 0 | 1 | 2): string {
  const v = VERBS[t.name];
  const verb = v ? v[form] : form === 1 ? `Running ${t.name}` : t.name;
  const arg = argument(t);
  return arg ? `${verb} ${arg}` : verb;
}

/** A call that runs, live: "Running cargo test · 12s" (`secs`: how long it has run). */
export function live(t: Tool, secs = 0): string {
  return said(t, 1) + (secs > 0 ? ` · ${secs}s` : "");
}

/** One call's own line: "Ran cargo test · exit 1 · 12.4s", "Run make · Not allowed". */
export function lineOf(t: Tool, running: boolean, secs = 0): string {
  const s = stateOf(t, running);
  const time = t.ms ? took(t.ms) : "";
  const parts: string[] = [];
  switch (s) {
    case "running":
    case "waiting":
      return live(t, secs);
    case "done":
      // Of a question to the person: what they said, not how long they took.
      parts.push(said(t, 0), t.name === "ask_person" ? saidIn(t.text ?? "") : time);
      break;
    case "failed": {
      const code = t.name === "run_shell" ? exitOf(t.text) : undefined;
      parts.push(said(t, 0), code === undefined ? "Failed" : `exit ${code}`, time);
      break;
    }
    case "denied":
      parts.push(said(t, 2), "Not allowed");
      break;
    case "interrupted":
      parts.push(said(t, 2), "Interrupted");
      break;
  }
  return parts.filter(Boolean).join(" · ");
}

function kind(name: string): number {
  if (name === "read_file") return 0;
  if (["grep", "glob", "list_dir", "code_search", "search_sessions", "session_search"].includes(name)) return 1;
  if (name === "run_shell" || name === "run_steps") return 2;
  if (name === "edit_file" || name === "write_file" || name === "notebook_edit") return 3;
  return 4;
}

/** A line's words: its calls by what they did, in the order first done, and how many failed, were not allowed or
 * were interrupted; one call's own line. */
export function summary(tools: Tool[], running = false): string {
  if (tools.length === 1) return stateOf(tools[0], running) === "running" ? "" : lineOf(tools[0], running);
  const order: number[] = [];
  const counts = [0, 0, 0, 0, 0];
  const edited: string[] = [];
  for (const t of tools) {
    const k = kind(t.name);
    if (!order.includes(k)) order.push(k);
    counts[k]++;
    if (k === 3) {
      const args = (t.arguments ?? {}) as Record<string, unknown>;
      const path = typeof args.path === "string" ? args.path : t.subject;
      const name = path.split("/").pop() ?? path;
      if (!edited.includes(name)) edited.push(name);
    }
  }
  const many = (n: number, one: string, more: string) => `${n} ${n === 1 ? one : more}`;
  const parts = order.map((k) => {
    if (k === 0) return `read ${many(counts[0], "file", "files")}`;
    if (k === 1) return `searched ${many(counts[1], "time", "times")}`;
    if (k === 2) return `ran ${many(counts[2], "command", "commands")}`;
    if (k === 3) return edited.length > 2 ? `edited ${edited.length} files` : `edited ${edited.join(", ")}`;
    return many(counts[4], "other call", "other calls");
  });
  const line = parts.join(", ");
  const states = tools.map((t) => stateOf(t, running));
  const n = (s: State) => states.filter((x) => x === s).length;
  const tail = (
    [
      [n("failed"), "failed"],
      [n("denied"), "not allowed"],
      [n("interrupted"), "interrupted"],
    ] as const
  )
    .filter(([c]) => c > 0)
    .map(([c, w]) => ` · ${c} ${w}`)
    .join("");
  return line.charAt(0).toUpperCase() + line.slice(1) + tail;
}

/** The line's call that runs now, live (none: none runs). */
export function liveLine(tools: Tool[], running: boolean, now = 0): string | undefined {
  const runs = tools.filter((t) => stateOf(t, running) === "running");
  if (!runs.length) return undefined;
  const secs = runs[0].began !== undefined && now ? Math.floor((now - runs[0].began) / 1000) : 0;
  return live(runs[0], secs) + (runs.length > 1 ? ` · ${runs.length} running` : "");
}

/** A kept step's calls: each as the session kept it (`tool_calls`), else by their names alone (`tools`). In a turn
 * that ended, one not ended was interrupted. `withChange` (the editor): the change a call made is kept with it. */
export function storedCalls(m: { tools?: string[]; tool_calls?: Record<string, unknown>[] }, running = false, withChange = false): Tool[] {
  if (Array.isArray(m.tool_calls)) {
    return m.tool_calls.map((c) => {
      const t: Tool = {
        id: typeof c.id === "string" ? c.id : undefined,
        name: String(c.name ?? ""),
        subject: String(c.subject ?? ""),
        arguments: c.arguments,
        done: c.done === true,
        ok: c.ok !== false,
        status: typeof c.status === "string" ? c.status : undefined,
        text: typeof c.text === "string" ? c.text : undefined,
        cut: c.cut === true,
        ms: typeof c.ms === "number" ? c.ms : undefined,
        by: decidedBy(c.by),
        change: withChange ? changeOf(c) : undefined,
      };
      const several = severalOf(c);
      if (several) t.several = several;
      return running || t.done ? t : { ...t, done: true, ok: false, status: "skipped" };
    });
  }
  return (m.tools ?? []).map((name) => ({ name, subject: "", done: true, ok: true }));
}

/** A job as the session's tasks say it; `status`: "running", "ended" or "stopped". */
export type Job = { id: number; command: string; running: boolean; exit?: number | null; background: boolean; status?: string };

/** A row of the Commands list. */
export type Command = { key: string; command: string; state: State; exit?: number; ms?: number; job?: Job; text?: string };

/** The commands of the thread (its `run_shell` and `run_steps` calls), with the jobs they became and the jobs whose
 * call is not in it: those that run first, then the newest. */
export function commands(turns: Tool[][], jobs: Job[], running: boolean): Command[] {
  const out: Command[] = [];
  const seen = new Set<number>();
  turns.forEach((tools, i) =>
    tools.forEach((t, n) => {
      if (t.name !== "run_shell" && t.name !== "run_steps") return;
      const id = t.name === "run_shell" ? jobOf(t.text) : undefined;
      const job = id === undefined ? undefined : jobs.find((j) => j.id === id);
      if (job) seen.add(job.id);
      const args = (t.arguments ?? {}) as Record<string, unknown>;
      const command = (typeof args.command === "string" ? args.command : t.subject).split("\n")[0];
      const state: State = job ? jobState(job) : stateOf(t, running);
      const exit = job ? (job.exit ?? undefined) : t.name === "run_shell" ? exitOf(t.text) : undefined;
      out.push({ key: `${i}.${n}`, command, state, exit, ms: t.ms, job, text: t.text });
    }),
  );
  out.reverse();
  for (const j of [...jobs].reverse()) {
    if (!seen.has(j.id)) out.push({ key: `job ${j.id}`, command: j.command, state: jobState(j), exit: j.exit ?? undefined, job: j });
  }
  // A stable sort: the newest first among those that run, and among the rest.
  return out.sort((a, b) => Number(a.state !== "running") - Number(b.state !== "running"));
}

/** Where a job stands, as a row's: one stopped is said stopped (interrupted), not failed, as the native window says. */
export function jobState(j: Job): State {
  if (j.running) return "running";
  if (j.status === "stopped") return "interrupted";
  return j.exit === 0 ? "done" : "failed";
}

/** Where a command stands, in words: "exit code 1 · 12.4s", "running", "not allowed". */
export function commandWords(c: Command): string {
  const time = c.ms ? ` · ${took(c.ms)}` : "";
  if (c.state === "running") return c.job ? (c.job.background ? "running in the background" : "running, no time limit") : "running";
  if (c.state === "waiting") return "waiting for you";
  if (c.state === "denied") return "not allowed";
  if (c.state === "interrupted") return c.job ? "stopped" : "interrupted";
  if (c.exit !== undefined) return `exit code ${c.exit}${time}`;
  return (c.state === "failed" ? "failed" : "done") + time;
}

/** How many calls the turn of the item at `index` made (from after its request to the next), for the line under its
 * last answer while calls are hidden: a turn split by a question or a notice is counted whole, as the native
 * window counts it. */
export function turnCalls(list: readonly { kind: string; tools?: Tool[] }[], index: number): number {
  let start = index;
  while (start > 0 && list[start - 1].kind !== "user") start--;
  let n = 0;
  for (let i = start; i < list.length && list[i].kind !== "user"; i++) n += list[i].tools?.length ?? 0;
  return n;
}

/** The places of the answers of the turn of the item at `index` that made calls (from after its request to the next,
 * as `turnCalls` counts them): what the hidden line's Show opens, so that the turn's calls are drawn where they are,
 * their lines open. */
export function turnSteps(list: readonly { kind: string; tools?: Tool[] }[], index: number): number[] {
  let start = index;
  while (start > 0 && list[start - 1].kind !== "user") start--;
  const out: number[] = [];
  for (let i = start; i < list.length && list[i].kind !== "user"; i++) {
    if (list[i].kind === "assistant" && list[i].tools?.length) out.push(i);
  }
  return out;
}

/** Whether the hidden line under the turn of the item at `index` offers Show: one of its answers that made calls is
 * not opened (a line closed after Show is hidden again, and Show offered again). */
export function turnHidden(list: readonly { kind: string; tools?: Tool[]; open?: boolean }[], index: number): boolean {
  return turnSteps(list, index).some((i) => list[i].open !== true);
}

/** The call a message of a call (`tool_start`, `tool_end`) is about, among the thread's answers' calls (`answers`, the
 * one being written last): the one of its id not ended. An id is not a call's alone in a session (a gateway numbers
 * the calls of each completion that numbers none, from `call_0`), and a call refused before it ran is told by its end
 * alone: an end of an id whose calls all ended is a call of its own, as the native window takes it. For a session
 * that does not number its calls, the last one of its name and subject in the answer being written not ended (for a
 * start, one that waited). None: a call of its own. */
export function callOf(answers: Tool[][], m: { id?: string; name?: string; subject?: string }, end: boolean): Tool | undefined {
  const last = <T>(l: readonly T[], f: (x: T) => boolean): T | undefined => {
    for (let i = l.length - 1; i >= 0; i--) if (f(l[i])) return l[i];
    return undefined;
  };
  if (m.id) {
    for (const tools of [...answers].reverse()) {
      const t = tools.find((t) => t.id === m.id && !t.done);
      if (t) return t;
    }
    return undefined;
  }
  // A start is of a call that waited only: two calls alike may run at once, each its own.
  const of = (t: Tool) => !t.done && (end || t.status === "waiting") && t.name === m.name && t.subject === (m.subject ?? "");
  return last(answers[answers.length - 1] ?? [], of);
}
