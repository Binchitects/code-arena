// Which sign of the window's own font stands for what on the phone. A sign is never alone in saying it: its word stands
// beside it or in its button's name. `page-parity.test.ts` checks that the font has each.
import type { State } from "./rows.ts";

/** How a row stands. One that works has the ring that turns instead. */
export const STATE: Record<Exclude<State, "working">, string> = {
  waiting: "question",
  failed: "warning",
  interrupted: "warning",
  stopped: "circle-slash",
  done: "check",
  idle: "comment-discussion",
};
/** One at rest that has a sign of its own: a chat of Arena's, and what is no chat. */
export const REST = { arena: "cloud", other: "history" };

/** A step of a plan, by its state; one that is worked at has the ring. */
export const STEP: Record<string, string> = { done: "check", failed: "warning", skipped: "circle-slash", todo: "circle-large" };

/** What a call of a tool does, and how one ended that did not do it. */
export const DOES = { read: "go-to-file", search: "search", edit: "edit", run: "terminal", web: "globe", other: "tools" };
export const ENDED = { failed: "warning", denied: "circle-slash", interrupted: "circle-slash", waiting: "question" };

/** What works beside a chat, by its state; while it works it has the ring. */
export const BESIDE: Record<string, string> = { completed: "check", done: "check", failed: "warning", interrupted: "warning", stopped: "circle-slash", waiting: "question" };

/** The three screens of the bar. */
export const TAB = { work: "checklist", history: "history", new: "add" };

/** Whom the status bar names, and where a chat is reached. */
export const WITH = { computer: "remote", away: "debug-disconnect", arena: "cloud", kept: "history" };
