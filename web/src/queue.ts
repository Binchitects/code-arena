// The messages that wait: those of the queue, each a turn of its own once the work is over, and which way a message sent
// while the agent works goes (into this run, or into the queue). Pure: `queue-view.tsx` draws it. As the window's
// (crates/ca-native/src/agent/queue_bar.rs), whose names these are.
import { type Attachment, attachmentsOf } from "./attach.ts";

/** What each way is called, on its button and in its tooltip. */
export const INTO = "Send into this run";
export const QUEUE = "Queue";

/** Which mode a message of the queue runs in, and why. */
export const RUNS_WITH =
  "Each runs as a turn of its own, with the mode, the model and the project in force when its turn begins: what you chose last holds, so a queued message never brings a freer mode back.";

/** A message of the queue. */
export type Row = {
  id: number;
  text: string;
  quote: boolean;
  files: number;
  attachments: number;
  /** Its turn had begun when Code Arena ended. */
  again: boolean;
  /** Code Arena was started again since: what was attached is to be attached anew. */
  filesGone: boolean;
};

/** What the session says still waits (`queue{items}`, `state{queued}`). */
export type Waiting = { id?: number; text: string; after?: boolean; attachments?: Attachment[]; [k: string]: unknown };

export const waitingOf = (items: unknown): Waiting[] =>
  Array.isArray(items) ? items.filter((i) => i && typeof i === "object").map((i) => ({ ...i, text: String(i.text ?? ""), attachments: attachmentsOf(i.attachments) })) : [];

/** Those of the queue, in its order. */
export function rowsOf(items: Waiting[]): Row[] {
  const many = (v: unknown) => (Array.isArray(v) ? v.length : 0);
  return items
    .filter((i) => i.after === true && typeof i.id === "number")
    .map((i) => ({
      id: i.id!,
      text: i.text,
      quote: typeof i.quote === "string" && i.quote !== "",
      files: many(i.files),
      attachments: i.attachments?.length ?? 0,
      again: i.again === true,
      filesGone: i.files_gone === true,
    }));
}

/** What is said of a message after its words (empty: nothing). */
export function notesOf(r: Row): string {
  const n = (count: number, what: string) => (count ? `${count} ${what}${count === 1 ? "" : "s"}` : "");
  return [r.quote && "a quote", n(r.files, "file"), r.filesGone ? "attach its files again" : n(r.attachments, "attachment"), r.again && "was begun before"]
    .filter(Boolean)
    .join(" · ");
}

/** The request that moves a message a place up or down (`before`: the one it goes before; null: last); none at the
 * list's end. */
export function moveOf(rows: Row[], id: number, up: boolean): { id: number; before: number | null } | undefined {
  const at = rows.findIndex((r) => r.id === id);
  if (at < 0 || (up ? at === 0 : at === rows.length - 1)) return undefined;
  return { id, before: up ? rows[at - 1]!.id : (rows[at + 2]?.id ?? null) };
}

/** Which way a message sent now goes, for its `when`; none: nothing runs, it is sent as ever. `other`: not the way the
 * setting says. With nothing running the other way is behind what the queue holds, if it holds anything. */
export function whenOf(at: { knows: boolean; running: boolean; queues: boolean; any: boolean }, other: boolean): "now" | "after" | undefined {
  if (!at.knows) return undefined; // a program from before the queue, which has one way
  if (at.running) return at.queues !== other ? "after" : "now";
  return other && at.any ? "after" : undefined;
}

/** Whether the program has a queue: its `state` says which way Enter takes. One from before 2.13 says nothing of it. */
export const knowsOf = (was: boolean, m: { type?: unknown; while_working?: unknown }) => typeof m.while_working === "string" || (m.type !== "state" && was);

/** The key that sends the way Enter does not. */
export const otherKey = (platform: string) => (/mac|iphone|ipad/i.test(platform) ? "Cmd+Enter" : "Ctrl+Enter");

/** What the empty box says while the agent works: the two ways, each with its key; one, where the program has no queue. */
export const askMeanwhile = (queues: boolean, key: string, knows = true) =>
  !knows ? "Enter: into this run" : queues ? `Enter: queue · ${key}: into this run` : `Enter: into this run · ${key}: queue`;

/** Words given back to a box that may hold others since: after them, and not twice. */
export function givenBack(box: string, words: string): string {
  if (!words || box.trim() === words.trim()) return box;
  return box ? `${box}\n\n${words}` : words;
}
