// The thread as the page shows it, apart from the stream that fills it: which question each answer is of, where a
// turn and a question's answer end, and the thread read again from what the session kept.
import { type Rating, type Usage, ratingOf, storedEndLine } from "./answer.ts";
import { type Tool, stateOf, storedCalls } from "./calls.ts";
import { type Attachment, attachmentsOf } from "./attach.ts";
import type { Waiting } from "./queue.ts";
import { type Closed, type Question, TURN_ENDED, closedOf, questionsOf } from "./question.ts";
import { type Asked, askOf, asks, leavesRow, plain } from "./ask.ts";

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
      /** The files that went with it. */
      attachments?: Attachment[];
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
  /** Sent while an answer was written, for that answer. `waits`: not read yet (until then it can be changed); `later`: a
   * command, which waits for the answer's end. */
  | { kind: "queued"; text: string; id?: number; attachments?: Attachment[]; waits?: boolean; later?: boolean }
  /** Questions the agent put to the person (`question`), and how they ended. */
  | { kind: "question"; id: unknown; questions: Question[]; closed?: Closed }
  | ({
      kind: "ask";
      id: number;
      answer?: string;
      /** On a phone: it is allowed on the computer alone (a picture of its screen), and can be denied here. */
      computerOnly?: true;
      /** The call that waits on it (`waitingCall`): its answer's place in the thread and its own among that answer's
       * calls (none: a sub-agent's, which the thread does not show as waiting). Items and calls are only added. */
      call?: [number, number];
    } & Asked);

export type Answer = Extract<Item, { kind: "assistant" }>;

/** A message as the session kept it, read again. */
export type Stored = {
  role: string;
  text: string;
  /** The words as the person typed them, where the model read others (a command's text, the files sent with them). */
  typed?: string;
  tools: string[];
  tool_calls?: Record<string, unknown>[];
  q?: number | null;
  turn?: number;
  note?: boolean;
  within?: number | null;
  attachments?: unknown;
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

/** A request as the session says it, with the files that went with it: a note that is no question with the question its
 * turn is part of. */
export function request(text: string, q: number | null | undefined, note?: boolean, within?: number | null, attachments?: unknown): Item {
  const files = attachmentsOf(attachments);
  if (!note) return { kind: "user", text, q: q ?? undefined, ...(files ? { attachments: files } : {}) };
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
export function fromStored(messages: Stored[], running = false, withChange = false): Item[] {
  const out: Item[] = [];
  let turn: number | undefined;
  for (const m of messages) {
    const begins = m.turn === undefined || m.turn !== turn;
    turn = m.turn;
    if (m.role === "user") {
      if (!m.note || begins) out.push(request(m.typed || m.text, m.q, m.note, m.within, m.attachments));
    } else if (m.role === "assistant") {
      const a = current(out);
      if (m.text) a.text += (a.text ? "\n\n" : "") + m.text;
      a.tools.push(...storedCalls(m, running, withChange));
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

type Ask = Extract<Item, { kind: "ask" }>;

/** The call that waits on a question as it comes: the nearest in its turn of its tool and subject that waits, has not
 * ended and has no earlier question's claim on it. The agent's own call is said to wait just before its question
 * (`tool_waiting`); a sub-agent's never is. */
function waitingCall(list: readonly Item[], q: Asked): [number, number] | undefined {
  const claimed: [number, number][] = [];
  let start = list.length;
  for (; start > 0 && list[start - 1].kind !== "user"; start--) {
    const x = list[start - 1];
    if (x.kind === "ask" && x.call) claimed.push(x.call);
  }
  for (let i = list.length - 1; i >= start; i--) {
    const x = list[i];
    if (x.kind !== "assistant") continue;
    for (let n = x.tools.length - 1; n >= 0; n--) {
      const t = x.tools[n];
      if (t.done || t.status !== "waiting" || t.name !== q.tool || plain(t.subject) !== q.subject) continue;
      if (!claimed.some(([a, b]) => a === i && b === n)) return [i, n];
    }
  }
  return undefined;
}

/** An `ask` message taken into the thread, tied to the call that waits on it. */
export function askCame(list: Item[], m: Record<string, unknown>): void {
  const q = askOf(m);
  list.push({ kind: "ask", id: m.id as number, ...q, ...(m.computer_only === true && { computerOnly: true as const }), call: waitingCall(list, q) });
}

/** An `answered` message: its question's answer. */
export function answerCame(list: Item[], m: { id?: unknown; answer?: unknown }): void {
  const q = list.find((x): x is Ask => x.kind === "ask" && x.id === m.id);
  if (q) q.answer = String(m.answer ?? "");
}

/** Whether the call a Deny asked about says so itself: it stands as not allowed, which its line says in every mode
 * ("Run ls -la · Not allowed", pinned when its line is closed or hidden). A question with no call waiting on it (a
 * sub-agent's) keeps its row, and so does one Laya read as risky: what was refused stays on record with its reading,
 * as a risky Allow. A `task` call draws its own line, not 'Not allowed'. */
function deniedByCall(list: readonly Item[], q: Ask): boolean {
  if (q.tool === "task" || (q.risk && asks(q.risk)) || !q.call) return false;
  const [i, n] = q.call;
  const x = list[i];
  const t = x?.kind === "assistant" ? x.tools[n] : undefined;
  return !!t && stateOf(t, true) === "denied";
}

/** Whether an answered question is drawn: all but an answer that leaves no row (`leavesRow`), and a Deny its call
 * says already. */
export function showsRow(list: readonly Item[], q: Ask): boolean {
  return leavesRow(q.answer, q.risk) && !(q.answer === "no" && deniedByCall(list, q));
}

/** What was sent while an answer was written begins its own turn (`user{late, queued}`): the row that waited goes, as the
 * question now says it, by its number, or by its words where the session gives none. */
export function lateCame(list: Item[], m: Record<string, unknown>): void {
  const numbers = Array.isArray(m.queued) ? m.queued : [];
  for (let i = list.length - 1; i >= 0; i--) {
    const x = list[i]!;
    if (x.kind !== "queued" || !(numbers.length ? numbers.includes(x.id) : x.text === m.text)) continue;
    drop(list, i);
    if (!numbers.length) return;
  }
}

/** An item taken out of the thread: a card holds the place of its call. */
function drop(list: Item[], i: number): void {
  list.splice(i, 1);
  for (const a of list) if (a.kind === "ask" && a.call && a.call[0] > i) a.call = [a.call[0] - 1, a.call[1]];
}

/** The answer read a message at its step (`took_in`): it waits no more, and its words are those that were read. */
export function tookIn(list: Item[], m: Record<string, unknown>): void {
  for (const x of list) {
    if (x.kind !== "queued" || x.id === undefined || x.id !== m.id) continue;
    x.waits = false;
    if (typeof m.text === "string") x.text = m.text;
  }
}

/** What waits for the running answer now (`queue{items}`): a message it leaves out was removed, one changed has its new
 * words. One not in the thread is put there when it was in the queue until now (`were`), or when the thread was read
 * anew (`all`); any other is told by its own `queued`. */
export function nowWaiting(list: Item[], items: Waiting[], all: boolean, were: ReadonlySet<number> = new Set()): void {
  const now = new Map(items.filter((i) => i.after !== true && i.id !== undefined).map((i) => [i.id!, i]));
  for (let i = list.length - 1; i >= 0; i--) {
    const x = list[i]!;
    if (x.kind !== "queued" || !x.waits || x.id === undefined) continue;
    const at = now.get(x.id);
    now.delete(x.id);
    if (!at) drop(list, i);
    else if (x.text !== at.text) x.text = at.text;
  }
  for (const [id, i] of now) if (all || were.has(id)) list.push({ kind: "queued", id, text: i.text, attachments: i.attachments, waits: true, later: i.later === true });
}

/** A `question` message taken into the thread. One that waits already (said again to a page that joined) is not put
 * twice: the card, and what is filled in on it, stays. */
export function questionCame(list: Item[], m: Record<string, unknown>): void {
  const questions = questionsOf(m);
  if (!questions.length || list.some((x) => x.kind === "question" && x.id === m.id && !x.closed)) return;
  list.push({ kind: "question", id: m.id, questions });
}

/** A `question_closed` message: how its questions ended. The first word on it stands. */
export function questionClosed(list: Item[], m: Record<string, unknown>): void {
  for (const x of list) if (x.kind === "question" && x.id === m.id && !x.closed) x.closed = closedOf(m);
}

/** The turn ended: what it still asked is asked no longer. */
export function questionsEnded(list: Item[]): void {
  for (const x of list) if (x.kind === "question" && !x.closed) x.closed = { why: TURN_ENDED };
}
