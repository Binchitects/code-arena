// The pull request that is being opened (`/pr`): where it is (`pr{id, state, …}`, or `state.pr` for a page that joins),
// what its card shows and what it sends. Nothing goes to a remote before the person's yes (`pr_answer`); the thread says
// what came of it (the driver's own notice), so the card is gone once it is over. No imports: a test reads it.

export type Proposal = { kind: string; draft: boolean; facts: { name: string; text: string }[]; title: string; body: string };
export type Pr = { id: unknown } & ({ at: "preparing" } | { at: "opening" } | { at: "question"; proposal: Proposal });

const words = (v: unknown) => (typeof v === "string" ? v : "");
const object = (v: unknown): Record<string, unknown> => (v && typeof v === "object" ? (v as Record<string, unknown>) : {});

/** Where it is; none when it is over, or nothing this page knows. */
export function prOf(v: unknown): Pr | undefined {
  const m = object(v);
  if (m.state === "preparing" || m.state === "opening") return { id: m.id, at: m.state };
  if (m.state !== "question") return undefined;
  const p = object(m.proposal);
  return {
    id: m.id,
    at: "question",
    proposal: {
      kind: words(p.kind) || "pull request",
      draft: p.draft === true,
      facts: (Array.isArray(p.facts) ? p.facts : []).map(object).map((f) => ({ name: words(f.name), text: words(f.text) })),
      title: words(p.title),
      body: words(p.body),
    },
  };
}

/** Whether two are drawn alike: one said again keeps what is being written in its card. */
export const samePr = (a: Pr | undefined, b: Pr | undefined): boolean => JSON.stringify(a) === JSON.stringify(b);

/** Whether a notice is the question in words, for a face that has no card for it. */
export const saysCard = (m: { card?: unknown }): boolean => m.card === "pr";

export const asks = (p: Proposal): string => `Open this ${p.draft ? "draft " : ""}${p.kind}?`;

/** The yes, with the title and the body as they are now; none without a title. */
export function yesMessage(id: unknown, title: string, body: string) {
  return title.trim() ? { type: "pr_answer", id, yes: true, title: title.trim(), body } : undefined;
}

export const noMessage = (id: unknown) => ({ type: "pr_answer", id, yes: false });
export const stopMessage = () => ({ type: "pr_stop" });
