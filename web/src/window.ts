// The model's window in words: whose it is, how full, where the chat compacts. The numbers are the session's, said
// again whenever the model or its window is another; nothing is kept here.
import { tokens } from "./answer.ts";

/** `model`: whose window it is (the one that answers, whichever is chosen meanwhile); `from`: who says how large. */
export type Context = { used: number; size: number; compact_at?: number | null; model?: string; from?: string };
/** Where it compacts: a share of the window, and that in tokens (a large window is let grow to so many only). */
export type Compact = { at: number; tokens?: number };

/** The share used, in percent, at most 100. */
export const percent = (c: Context | undefined): number => (c?.size ? Math.min(100, (100 * c.used) / c.size) : 0);

/** The share of the window it compacts at; none: only when a message would not fit. */
export function compactsAt(c: Context | undefined, k: Compact | undefined): number | undefined {
  const at = c?.compact_at || undefined;
  if (!at || !c?.size || !k?.tokens) return at;
  // To the nearest: 80% of 32,768 is 26,214 tokens, which is 80% and not 79.
  return Math.min(at, Math.max(1, Math.round((100 * k.tokens) / c.size)));
}

/** The line about it: "12K of 256K tokens · compacts at 80%". */
export function windowLine(c: Context, k: Compact | undefined): string {
  const at = compactsAt(c, k);
  return `${tokens(c.used)} of ${tokens(c.size)} tokens${at ? ` · compacts at ${at}%` : ""}`;
}

/** What the ring's tooltip says. */
export function ringTip(c: Context | undefined, k: Compact | undefined): string {
  if (!c) return "Context";
  return `Context${c.model ? ` of ${c.model}` : ""}: ${Math.round(percent(c))}%, ${windowLine(c, k).replace(" · ", ", ")}`;
}

/** The model that answers, where another is chosen by now: its window is the one shown until its answer ends. */
export function answering(c: Context | undefined, chosen: string | undefined, running: boolean): string | undefined {
  return running && c?.model && chosen && c.model !== chosen ? c.model : undefined;
}

/** The model that reads what is sent now: the one that answers, where the message joins its turn; else the one chosen. */
export const readerOf = (c: Context | undefined, chosen: string | undefined, running: boolean, joins: boolean): string | undefined =>
  (joins ? answering(c, chosen, running) : undefined) ?? chosen;

/** The model as it is shown: the one chosen, and while the other still answers, both. */
export function modelLine(c: Context | undefined, chosen: string | undefined, running: boolean): string {
  const now = answering(c, chosen, running);
  return now ? `${now}, then ${chosen}` : (chosen ?? "");
}
