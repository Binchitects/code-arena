// The thread as the page shows it, apart from the stream that fills it: which question each answer is of, where a
// turn and a question's answer end, and the thread read again from what the session kept.
import { type Rating, type Usage, ratingOf, storedEndLine } from "./answer.ts";
import { type Tool, storedCalls } from "./calls.ts";
import type { Asked } from "./ask.ts";

export type Item =
  | {
      kind: "user";
      text: string;
      q?: number;
      /** A note of Code Arena's own (a job's end, a goal's turn). One that is no question (a job's end, a goal's
       * next turn) has no `q`: its turn is part of the answer of question `within` (0: the answer before the first
       * question). A goal's start is a question, numbered as one. */
      note?: boolean;
      within?: number;
    }
  | {
      kind: "assistant";
      text: string;
      reasoning: string;
      tools: Tool[];
      open?: boolean;
      /** The question it answers (none: not known). */
      q?: number;
      /** What its turn used, on the turn's last answer once it ended (stopped or failed too). */
      usage?: Usage;
      /** The person's rating of it, on the last answer of its question. */
      rating?: Rating;
    }
  | { kind: "notice"; text: string }
  | { kind: "error"; text: string }
  | { kind: "queued"; text: string }
  | ({ kind: "ask"; id: number; answer?: string } & Asked);

export type Answer = Extract<Item, { kind: "assistant" }>;

/** A message as the session kept it, read again. */
export type Stored = {
  role: string;
  text: string;
  tools: string[];
  tool_calls?: Record<string, unknown>[];
  q?: number | null;
  turn?: number;
  note?: boolean;
  within?: number | null;
  usage?: Usage;
  rating?: unknown;
  /** How the turn ended, on its last message, and why when it failed. */
  ended?: string | null;
  error?: string | null;
};

/** Whether a turn this request starts begins a question: the person's request, or a note the session numbered (a
 * goal's start). Any other note's turn goes on the answer before it. */
function beginsQuestion(x: Extract<Item, { kind: "user" }>): boolean {
  return !x.note || x.q !== undefined;
}

/** The question a request begins the answer of: its own, or the one a note's turn is part of. */
function asked(x: Extract<Item, { kind: "user" }>): number | undefined {
  return beginsQuestion(x) ? x.q : (x.within ?? 0);
}

/** A request as the session says it: a note that is no question with the question its turn is part of. */
export function request(text: string, q: number | null | undefined, note?: boolean, within?: number | null): Item {
  if (!note) return { kind: "user", text, q: q ?? undefined };
  return q == null ? { kind: "user", text, note: true, within: within ?? 0 } : { kind: "user", text, note: true, q };
}

/** The answer being written: the last assistant item, made when there is none after the last message (with the
 * question it answers: the last one asked, or the one a note's turn is part of). */
export function current(list: Item[]): Answer {
  const last = list[list.length - 1];
  if (last?.kind === "assistant") return last;
  let q: number | undefined;
  for (let i = list.length - 1; i >= 0 && q === undefined; i--) {
    const x = list[i];
    if (x.kind === "user") q = asked(x);
  }
  const made: Item = { kind: "assistant", text: "", reasoning: "", tools: [], q };
  list.push(made);
  return made as Answer;
}

/** The last answer of the last turn (none: the model said nothing since its request). */
export function lastAnswer(list: Item[]): Answer | undefined {
  for (let i = list.length - 1; i >= 0; i--) {
    const x = list[i];
    if (x.kind === "user") return undefined;
    if (x.kind === "assistant") return x;
  }
  return undefined;
}

/** Whether the answer at `i` is its turn's last: no other answer before the next request. */
export function lastOfTurn(list: readonly Item[], i: number): boolean {
  for (let j = i + 1; j < list.length; j++) {
    if (list[j].kind === "user") return true;
    if (list[j].kind === "assistant") return false;
  }
  return true;
}

/** Whether the answer at `i` is its question's last (the one rated): no other answer before the next question, the
 * turns of notes after it being part of its answer. */
export function lastOfQuestion(list: readonly Item[], i: number): boolean {
  for (let j = i + 1; j < list.length; j++) {
    const x = list[j];
    if (x.kind === "user" && beginsQuestion(x)) return true;
    if (x.kind === "assistant") return false;
  }
  return true;
}

/** A rating the session kept for question `q`'s answer (none: taken back): on its last answer, and on no other.
 * While a note's turn of that answer runs (`beforeRunning`), on the last before that turn: its steps do not hold it. */
export function rated(list: Item[], q: number, rating: Rating | undefined, beforeRunning = false): void {
  let to = list.length;
  if (beforeRunning) {
    for (let i = list.length - 1; i >= 0; i--) {
      const x = list[i];
      if (x.kind === "user" && asked(x) === q) {
        to = i;
        break;
      }
    }
  }
  let held = -1;
  list.forEach((x, i) => {
    if (i < to && x.kind === "assistant" && x.q === q) held = i;
  });
  list.forEach((x, i) => {
    if (x.kind === "assistant" && x.q === q) x.rating = i === held ? rating : undefined;
  });
}

/** The thread read again: each request, the answers of each turn (a turn a note of Code Arena's began an answer of
 * its own, part of the answer of the question before it, as it was shown when it came), and how each turn ended. A
 * note within a turn is the model's, not shown. */
export function fromStored(messages: Stored[], running = false): Item[] {
  const out: Item[] = [];
  let turn: number | undefined;
  for (const m of messages) {
    const begins = m.turn === undefined || m.turn !== turn;
    turn = m.turn;
    if (m.role === "user") {
      if (!m.note || begins) out.push(request(m.text, m.q, m.note, m.within));
    } else if (m.role === "assistant") {
      const a = current(out);
      if (m.text) a.text += (a.text ? "\n\n" : "") + m.text;
      a.tools.push(...storedCalls(m, running));
      if (m.usage) a.usage = m.usage;
      const r = ratingOf(m.rating);
      if (r) a.rating = r;
    }
    // A turn's last message says how it ended, as its end said it when it came.
    const line = storedEndLine(m);
    if (line) out.push(line);
  }
  return out;
}

/** The questions in the thread not answered yet, by their tool and subject: a call that waits for one of them has no
 * row of its own (`askedFor`). Wherever they came: a question may come before the call it is about. */
export function openAsks(list: readonly Item[]): [string, string][] {
  const out: [string, string][] = [];
  for (const x of list) if (x.kind === "ask" && !x.answer) out.push([x.tool, x.subject]);
  return out;
}
