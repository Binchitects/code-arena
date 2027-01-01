// What the page opens when the driver says `ui_action{open}` (`/tasks`, `/context`, `/projects`, `/loop`, `/goal TEXT`,
// `/resume`), and the forms of those views, with no page in it. `panels-view.tsx` draws them.

/** The views the page draws itself over the box. */
export type PanelId = "tasks" | "goal" | "loops" | "sessions" | "projects" | "account" | "trust" | "backlog" | "job";

/** What a `ui_action` makes the page do. */
export type Action =
  | { go: "panel"; id: PanelId; text?: string }
  | { go: "context" }
  /** The editor's own view of it (the extension reveals it): the name is one the host knows. */
  | { go: "host"; command: "showSessions" | "showProjects" }
  | { go: "notice"; text: string }
  | { go: "ignore" };

/**
 * The view `ui_action{open, text?, key?}` asks for. The face that sent the command opens it: a line with a `key` of
 * another face is that face's, and the others leave it (a line with none is for every face). In the editor the native
 * Sessions and Projects views are the ones to show.
 */
export function actionOf(m: unknown, ours: string, inEditor: boolean): Action {
  const x = (m ?? {}) as { open?: unknown; text?: unknown; key?: unknown };
  if ((typeof x.key === "string" || typeof x.key === "number") && String(x.key) !== ours) return { go: "ignore" };
  const name = typeof x.open === "string" ? x.open : "";
  switch (name) {
    case "tasks":
    case "loops":
    case "backlog":
    case "job":
      return { go: "panel", id: name };
    case "context":
      return { go: "context" };
    case "goal":
      return { go: "panel", id: "goal", text: typeof x.text === "string" ? x.text : "" };
    case "sessions":
      return inEditor ? { go: "host", command: "showSessions" } : { go: "panel", id: "sessions" };
    case "projects":
      return inEditor ? { go: "host", command: "showProjects" } : { go: "panel", id: "projects" };
    default:
      return { go: "notice", text: `This Code Arena page cannot open “${name || "?"}”. The driver is newer than the page: update the page or the program.` };
  }
}

// ---- Goal ---------------------------------------------------------------------------------------------------------

export type GoalForm = {
  text: string;
  check: "none" | "command" | "condition";
  checkText: string;
  steps: string;
  minutes: string;
  untilMet: boolean;
};

export const blankGoal = (text = ""): GoalForm => ({ text, check: "none", checkText: "", steps: "", minutes: "", untilMet: false });

/** The longest goal, check, loop prompt: the driver's own bound (`ide_goal.rs`). */
export const MOST_TEXT = 4000;
const MOST_STEPS = 100_000;
const MOST_MINUTES = 43_200;

function bound(label: string, v: string, most: number): { ok: true; n: number | null } | { ok: false; error: string } {
  const t = v.trim();
  if (!t) return { ok: true, n: null };
  if (!/^\d+$/.test(t) || Number(t) < 1 || Number(t) > most) return { ok: false, error: `${label} is a whole number from 1 to ${most.toLocaleString("en-US")}.` };
  return { ok: true, n: Number(t) };
}

/** The `goal_set` the form makes, or what is wrong with it (the driver checks again). */
export function goalMessage(f: GoalForm, id: number): { ok: true; msg: Record<string, unknown> } | { ok: false; error: string } {
  const text = f.text.trim();
  if (!text) return { ok: false, error: "Say what the goal is." };
  if ([...text].length > MOST_TEXT) return { ok: false, error: `A goal is at most ${MOST_TEXT.toLocaleString("en-US")} characters.` };
  let check: { kind: string; text: string } | null = null;
  if (f.check !== "none") {
    const words = f.checkText.trim();
    if (!words) return { ok: false, error: f.check === "command" ? "Say the command the goal is checked by." : "Say the condition the goal is checked by." };
    if ([...words].length > MOST_TEXT) return { ok: false, error: `A check is at most ${MOST_TEXT.toLocaleString("en-US")} characters.` };
    check = { kind: f.check, text: words };
  }
  const steps = bound("Steps", f.steps, MOST_STEPS);
  if (!steps.ok) return steps;
  const minutes = bound("Minutes", f.minutes, MOST_MINUTES);
  if (!minutes.ok) return minutes;
  const budget = f.untilMet ? { steps: null, minutes: null, tokens: null, until_met: true } : { steps: steps.n, minutes: minutes.n, tokens: null, until_met: false };
  return { ok: true, msg: { type: "goal_set", text, check, budget, id } };
}

/** The page's messages that start model work: none is sent while an Arena project is held (the editor host keeps the same list). */
export const MODEL_REQUESTS = ["send", "again", "goal_set", "goal_resume", "goal_next", "plan_review", "loop_add", "review_start"] as const;

/** The words that hold a request back (the project rule), or null when it may go. */
export function heldRequest(type: string, gate: { held: boolean; text: string }): string | null {
  return gate.held && (MODEL_REQUESTS as readonly string[]).includes(type) ? gate.text || "Choose an Arena project first." : null;
}

/** The buttons the goal on show has, by its status: what each sends. */
export function goalButtons(status: string): { label: string; type: "goal_pause" | "goal_resume" | "goal_cancel" }[] {
  if (status === "working") return [{ label: "Pause", type: "goal_pause" }, { label: "Cancel", type: "goal_cancel" }];
  if (status === "paused") return [{ label: "Resume", type: "goal_resume" }, { label: "Cancel", type: "goal_cancel" }];
  return [];
}

// ---- Loops --------------------------------------------------------------------------------------------------------

export const EVERY: { value: string; label: string }[] = [
  { value: "15m", label: "every 15 minutes" },
  { value: "30m", label: "every 30 minutes" },
  { value: "1h", label: "every hour" },
  { value: "4h", label: "every 4 hours" },
  { value: "1d", label: "every day" },
];

/** The `loop_add` the form makes, or what is wrong with it. */
export function loopMessage(every: string, prompt: string, edits: boolean): { ok: true; msg: Record<string, unknown> } | { ok: false; error: string } {
  const text = prompt.trim();
  if (!EVERY.some((e) => e.value === every)) return { ok: false, error: "Say how often: 15m, 30m, 1h, 4h or 1d." };
  if (!text) return { ok: false, error: "Say what each run does." };
  if ([...text].length > MOST_TEXT) return { ok: false, error: `A loop's prompt is at most ${MOST_TEXT.toLocaleString("en-US")} characters.` };
  return { ok: true, msg: { type: "loop_add", every, prompt: text, edits } };
}

/** "3 runs, 1 skipped, last failed". */
export function loopLine(l: { runs?: number; skipped?: number; last?: string | null }): string {
  const parts = [`${l.runs ?? 0} run${l.runs === 1 ? "" : "s"}`];
  if (l.skipped) parts.push(`${l.skipped} skipped`);
  if (l.last) parts.push(`last ${l.last}`);
  return parts.join(", ");
}

// ---- Sessions -----------------------------------------------------------------------------------------------------

/** Where a session sits in the list, by the days since it was worked in (as the editor's Sessions view groups them). */
export function dayGroup(days: number): { id: string; label: string } {
  if (days <= 0) return { id: "0", label: "Today" };
  if (days === 1) return { id: "1", label: "Yesterday" };
  if (days < 7) return { id: "2", label: "Earlier this week" };
  if (days < 31) return { id: "3", label: "Earlier this month" };
  return { id: "4", label: "Older" };
}

export type SessionRow = { id: string; title: string; days: number; messages: number; chat?: boolean; unsent?: boolean; current?: boolean; state?: string };

/** The sessions as the driver listed them, in groups of days (the driver's order inside each). */
export function sessionGroups(items: SessionRow[]): { id: string; label: string; items: SessionRow[] }[] {
  const out: { id: string; label: string; items: SessionRow[] }[] = [];
  for (const s of items) {
    const g = dayGroup(Number.isFinite(s.days) ? s.days : 0);
    let into = out.find((x) => x.id === g.id);
    if (!into) out.push((into = { ...g, items: [] }));
    into.items.push(s);
  }
  return out.sort((a, b) => Number(a.id) - Number(b.id));
}

/** What a session does where that is worth saying: idle, or a driver that does not say, is nothing. */
export function sessionState(s: { state?: string }): string {
  if (s.state === "working") return "working";
  if (s.state === "waiting") return "waiting for you";
  return s.state === "interrupted" ? "interrupted" : "";
}

/** A session's title, or its short name when it has none. */
export function sessionTitle(s: { id: string; title?: string }): string {
  return s.title?.trim() || `Session ${s.id.slice(0, 8)}`;
}
