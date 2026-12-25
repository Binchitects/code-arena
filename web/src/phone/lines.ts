// The lines between the page and the Android app's engine (docs/phone-protocol.md, "Inside the app"): the names of what
// the page may say and of what it hears. `protocol.test.ts` holds both lists against the example files, which the
// engine's own tests read too. No imports, so a test runs it as it is.

export type Line = { type: string; n?: number; row?: string } & Record<string, unknown>;

/** What the page may say. It has no word for a yes, for pairing, for a password or for forgetting. */
export const SAYS = [
  "page_ready", "page_open", "page_draft", "page_seen", "page_watch", "page_computer",
  "phone_list", "phone_thread", "phone_find", "phone_folders", "phone_flows", "phone_flow_run", "phone_flow_stop", "phone_log",
  "phone_follow", "phone_leave", "phone_new", "phone_send", "phone_stop", "question_answer", "phone_changes", "phone_change",
  "jobs", "job_stop", "agent_tasks", "agent_task", "agent_task_stop", "agent_task_new", "goal_pause", "goal_cancel",
  "loops", "loop_stop", "queue_edit", "queue_cancel", "queue_clear", "queue_move", "queue_now", "queue_hold", "queue_continue",
  "state", "arena_models", "arena_new", "arena_model", "arena_again", "arena_keep",
] as const;

/** What it hears. */
export const HEARS = [
  "app_state", "app_note", "app_draft", "app_words", "app_go",
  "phone_list", "phone_thread", "phone_find", "phone_ask", "phone_folders", "phone_flows", "phone_flow_run", "phone_flow_stop",
  "phone_log", "phone_follow", "phone_leave", "phone_new", "phone_changes", "phone_change",
  "answered", "state", "status", "tasks", "user", "turn_start", "text", "thought", "notice", "tool_waiting", "tool_start",
  "tool_progress", "tool_end", "step_end", "turn_end", "took", "queued", "took_in", "queue", "queue_error", "refused",
  "deferred", "behind", "question", "question_closed", "jobs", "job_stop", "agent", "agent_tasks", "agent_task",
  "agent_task_stop", "agent_task_new", "goal_pause", "goal_cancel", "loops", "loop_stop",
  "arena_models", "arena_new", "arena_state",
] as const;

export type Says = (typeof SAYS)[number];
export type Hears = (typeof HEARS)[number];

/** A line that came, when it is one the page knows; a newer engine's others are left out. */
export function heard(line: string): Line | null {
  let m: unknown;
  try {
    m = JSON.parse(line);
  } catch {
    return null;
  }
  if (typeof m !== "object" || m === null) return null;
  const type = (m as { type?: unknown }).type;
  return typeof type === "string" && (HEARS as readonly string[]).includes(type) ? (m as Line) : null;
}
