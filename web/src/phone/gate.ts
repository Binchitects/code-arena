// The one way out of the page: every line it says goes through here. A line that is not the protocol's is left out (a
// view shared with the page in a browser may say one), one about the open row is given its name, and the queue is
// emptied of what waits for the work's end alone: never of what the running turn is about to read.
import { type Line, SAYS } from "./lines.ts";

/** What is said of one row: the one on the screen where the line names none. */
const OF_A_ROW: ReadonlySet<string> = new Set([
  "phone_thread", "phone_follow", "phone_send", "phone_stop", "question_answer", "phone_changes", "phone_change", "page_seen",
  "jobs", "job_stop", "agent_tasks", "agent_task", "agent_task_stop", "agent_task_new", "goal_pause", "goal_cancel", "loops", "loop_stop",
  "queue_edit", "queue_cancel", "queue_clear", "queue_move", "queue_now", "queue_hold", "queue_continue", "state",
  "arena_model", "arena_again", "arena_keep",
]);

/** The line as it goes out; null: it does not. */
export function out(m: Record<string, unknown>, open: string | undefined): Line | null {
  const type = m.type;
  if (typeof type !== "string" || !(SAYS as readonly string[]).includes(type)) return null;
  const line: Line = { ...m, type };
  if (type === "queue_clear") line.only = "after";
  if (OF_A_ROW.has(type) && typeof line.row !== "string") {
    if (!open) return null;
    line.row = open;
  }
  return line;
}
