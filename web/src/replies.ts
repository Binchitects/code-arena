// What the thread shows of a reply to a request the page sent about the plan: a word that it was done, or why it
// could not be. Kept apart from the stream so it is read without a page.

/** A line of the thread a reply adds. */
export type Said = { kind: "notice" | "error"; text: string };

/** The replies of plan requests this page sends (Carry on with the plan, Not now). */
export const PLAN_REPLIES = ["plan_resume", "plan_left_dismiss", "turn_continue"] as const;

/** A plan request's reply, `{text}` or `{error}`, as a line of the thread; none when it says neither. */
export function planReply(m: { text?: unknown; error?: unknown }): Said | undefined {
  if (typeof m.error === "string" && m.error) return { kind: "error", text: m.error };
  if (typeof m.text === "string" && m.text) return { kind: "notice", text: m.text };
  return undefined;
}
