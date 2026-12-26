// A thread as the engine tells it (`phone_thread`, `state`) made into the page's own items, which its chat in a browser
// draws too. What differs on the phone: a call has no word of its own for being over (its result or its state says so),
// a mark stands in the thread where a compaction was or something could not be read, and an answer that Arena's stream
// broke off is said by the chat's own state over the box, not by the words for a program that closed.
import type { Usage } from "../answer.ts";
import { type Item, type Stored, fromStored } from "../thread.ts";

type Message = Record<string, unknown> & { role?: unknown };

const over = (c: Record<string, unknown>) => typeof c.text === "string" || c.ok === false || (typeof c.status === "string" && !["running", "waiting"].includes(c.status));

/** What a turn used, for the line under its answer: how long it took, and the model. */
export function usedOf(v: unknown, model?: unknown): Usage | undefined {
  if (!v || typeof v !== "object") return undefined;
  const u = v as Record<string, unknown>;
  const n = (x: unknown) => (typeof x === "number" && Number.isFinite(x) ? x : undefined);
  const out: Usage = { ms: n(u.ms), tools_ms: n(u.tools_ms), wait_ms: n(u.wait_ms), model: typeof u.model === "string" ? u.model : typeof model === "string" ? model : undefined };
  return out.ms || out.model ? out : undefined;
}

function storedOf(m: Message): Stored {
  const s: Stored = { ...(m as object), role: String(m.role), text: typeof m.text === "string" ? m.text : "", tools: [] };
  if (Array.isArray(m.tool_calls)) s.tool_calls = m.tool_calls.filter((c) => c && typeof c === "object").map((c) => ({ ...c, done: over(c) }));
  s.usage = usedOf(m.usage);
  if (m.ended === "beside") s.ended = undefined;
  else if (m.ended === "interrupted" && typeof m.error === "string") s.ended = "failed";
  return s;
}

/** The items of a page of a thread. */
export function itemsOf(messages: unknown, running: boolean): Item[] {
  const out: Item[] = [];
  let run: Stored[] = [];
  const end = () => {
    // Of a turn that runs only the last messages do.
    if (run.length) out.push(...fromStored(run, running, true));
    run = [];
  };
  for (const m of Array.isArray(messages) ? (messages as Message[]) : []) {
    if (!m || typeof m !== "object") continue;
    if (m.role === "mark") {
      end();
      if (typeof m.text === "string" && m.text) out.push({ kind: "notice", text: m.text });
    } else run.push(storedOf(m));
  }
  end();
  return out;
}

/** What was opened by hand in the thread before stays open in the same thread read again. */
export function openAsBefore(was: readonly Item[], now: Item[]): Item[] {
  now.forEach((x, i) => {
    const w = was[i];
    if (x.kind === "assistant" && w?.kind === "assistant" && w.open !== undefined && w.tools[0]?.id === x.tools[0]?.id) x.open = w.open;
  });
  return now;
}
