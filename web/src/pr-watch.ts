// The watch of a pull request's checks (`/pr watch`): where it is (`pr_watch{id, state, text, …}`, or `state.pr_watch`
// for a page that joins), and what its card shows and sends. A fix is pushed only after the person's yes
// (`pr_watch_answer`). The thread says what came of it (the driver's own notice), so the line is gone once it has ended.
// No imports: a test reads it.

export type Fix = { asks: string; facts: { name: string; text: string }[] };
export type Watch = { id: unknown; line: string; fix?: Fix };

const words = (v: unknown) => (typeof v === "string" ? v : "");
const object = (v: unknown): Record<string, unknown> => (v && typeof v === "object" ? (v as Record<string, unknown>) : {});

/** Where it is; none when nothing is watched. A state this page does not know is its line alone. */
export function watchOf(v: unknown): Watch | undefined {
  const m = object(v);
  const line = words(m.text);
  if (!words(m.state) || m.state === "ended" || !line) return undefined;
  if (m.state !== "question") return { id: m.id, line };
  const p = object(m.proposal);
  const facts = (Array.isArray(p.facts) ? p.facts : []).map(object).map((f) => ({ name: words(f.name), text: words(f.text) }));
  return { id: m.id, line, fix: { asks: words(p.asks) || "Push the fix?", facts } };
}

export const sameWatch = (a: Watch | undefined, b: Watch | undefined): boolean => JSON.stringify(a) === JSON.stringify(b);

/** Whether a notice is the question in words, for a face that has no card for it. */
export const saysWatchCard = (m: { card?: unknown }): boolean => m.card === "pr_watch";

export const answerWatch = (id: unknown, yes: boolean) => ({ type: "pr_watch_answer", id, yes });
export const stopWatch = () => ({ type: "pr_watch_stop" });
