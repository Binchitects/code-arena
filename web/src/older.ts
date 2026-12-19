// Earlier messages of a long thread: the driver's `state` carries the last turns and says how many come before
// (`earlier`, `first_turn`); `older{before_turn}` brings the turns before them. This is the page's side of it, with no
// page in it: what is held between a request and its reply, whether a reply is still wanted, and how a page of earlier
// messages joins the thread.
import type { Item } from "./thread.ts";

/** How much of the thread is not shown: `earlier` turns come before the turn `first` (the first one shown). */
export type Paging = { earlier: number; first: number | null; loading: boolean };

export const NO_PAGING: Paging = { earlier: 0, first: null, loading: false };

/** What `state` says of the thread's start; it replaces the thread, so any request in flight is of no use. */
export function pagingOfState(m: unknown): Paging {
  const x = (m ?? {}) as { earlier?: unknown; first_turn?: unknown };
  const earlier = typeof x.earlier === "number" && Number.isFinite(x.earlier) && x.earlier > 0 ? Math.floor(x.earlier) : 0;
  const first = typeof x.first_turn === "number" && Number.isFinite(x.first_turn) ? Math.floor(x.first_turn) : null;
  // Without a first turn to ask before, nothing can be asked.
  return { earlier: first === null ? 0 : earlier, first, loading: false };
}

/** The request for the turns before the first one shown; none when there is nothing before, or one is on its way. */
export function olderRequest(p: Paging): Record<string, unknown> | null {
  if (p.earlier <= 0 || p.first === null || p.loading) return null;
  return { type: "older", before_turn: p.first };
}

/**
 * Whether an `older` reply is the one asked for. Replies are said to every face, and `state` may have replaced the
 * thread since the request: only the reply to the request this page made, for the turn it holds as its first, is taken.
 */
export function olderWanted(p: Paging, m: unknown): boolean {
  const x = (m ?? {}) as { before_turn?: unknown };
  return p.loading && p.first !== null && x.before_turn === p.first;
}

/** What the page holds after an accepted reply. */
export function pagingAfter(m: unknown): Paging {
  return pagingOfState(m);
}

/**
 * The earlier messages put before the thread, in place. A question's card holds the place of the call that waits on
 * it (`call: [item, tool]`): those items move down by the number put before them.
 */
export function prepend(list: Item[], earlier: Item[]): void {
  const n = earlier.length;
  if (!n) return;
  for (const x of list) if (x.kind === "ask" && x.call) x.call = [x.call[0] + n, x.call[1]];
  list.unshift(...earlier);
}

/** The words the driver says when it could not read some messages of a page (`ide.rs` `told_unreadable`). */
export function isUnreadableNotice(text: string): boolean {
  return /messages? of this session could not be shown/.test(text);
}
