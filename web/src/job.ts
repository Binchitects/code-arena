// A job's board: what the driver says of the jobs of the folder (`job_list`, `job_get`, `job_step`, `job_cancel`, and
// `tasks{job}`; crates/ca-cli/src/ide_job_board.rs) and the messages a change makes. No page in it: `job-view.tsx`
// draws it. The steps are the plan's file: an edit here is written into it by the driver.

export type JobStatus = "planned" | "running" | "blocked" | "done" | "failed" | "cancelled";
export type StepStatus = "todo" | "doing" | "blocked" | "done";
export type Step = { number: number; title: string; status: StepStatus };
export type Job = {
  id: string;
  goal: string;
  status: JobStatus;
  plan: string | null;
  skills: string[];
  session: string | null;
  note: string | null;
  updated: string;
  steps: Step[];
};

export const STEP_STATES: { status: StepStatus; title: string }[] = [
  { status: "todo", title: "To do" },
  { status: "doing", title: "Doing" },
  { status: "blocked", title: "Blocked" },
  { status: "done", title: "Done" },
];

const STATUSES: JobStatus[] = ["planned", "running", "blocked", "done", "failed", "cancelled"];
const text = (v: unknown) => (typeof v === "string" ? v : "");
const stepStatus = (v: unknown): StepStatus => (v === "doing" || v === "blocked" || v === "done" ? v : "todo");

/** A job as the page holds it, whatever an older or a newer driver leaves out; none for what is no job. */
export function jobOf(m: unknown): Job | null {
  const x = (m ?? {}) as Record<string, unknown>;
  if (typeof x.id !== "string" || !x.id) return null;
  return {
    id: x.id,
    goal: text(x.goal),
    status: STATUSES.includes(x.status as JobStatus) ? (x.status as JobStatus) : "planned",
    plan: text(x.plan) || null,
    skills: Array.isArray(x.skills) ? x.skills.filter((s): s is string => typeof s === "string") : [],
    session: text(x.session) || null,
    note: text(x.note) || null,
    updated: text(x.updatedAt),
    steps: (Array.isArray(x.steps) ? x.steps : [])
      .filter((s) => s && typeof s.number === "number")
      .map((s) => ({ number: s.number, title: text(s.title), status: stepStatus(s.status) })),
  };
}

/** The jobs of a `job_list` line, in the order said (the last changed first). */
export function jobsOf(m: unknown): Job[] {
  const list = (m as { jobs?: unknown } | null)?.jobs;
  return (Array.isArray(list) ? list : []).map(jobOf).filter((j): j is Job => j !== null);
}

/** The job this session works on, from a `tasks` line; none when it works on none. */
export function currentOf(m: unknown): Job | null {
  return jobOf((m as { job?: unknown } | null)?.job);
}

export function doneCount(j: Job): number {
  return j.steps.filter((s) => s.status === "done").length;
}

/** "2 of 5 steps done", or that there is no plan yet. */
export function progressLine(j: Job): string {
  return j.steps.length ? `${doneCount(j)} of ${j.steps.length} steps done` : "No steps yet: the agent makes them with its plan.";
}

/** A job that is over is taken up again only by Resume, which the page offers for every status but a finished one. */
export function canResume(j: Job): boolean {
  return j.status !== "done" || j.steps.some((s) => s.status !== "done");
}

export function canCancel(j: Job): boolean {
  return j.status !== "done" && j.status !== "failed" && j.status !== "cancelled";
}

type Message = Record<string, unknown> & { type: string };

export const listMessage = (): Message => ({ type: "job_list" });
export const resumeMessage = (j: Job): Message => ({ type: "job_resume", id: j.id });
export const cancelMessage = (j: Job, why = ""): Message => (why.trim() ? { type: "job_cancel", id: j.id, why: why.trim() } : { type: "job_cancel", id: j.id });
export const newMessage = (goal: string): Message | null => (goal.trim() ? { type: "job_new", goal: goal.trim() } : null);

/** A change of one step's words and/or status; none when nothing changed or the words were emptied. */
export function stepMessage(j: Job, n: number, change: { title?: string; status?: StepStatus }): Message | null {
  const s = j.steps.find((x) => x.number === n);
  if (!s) return null;
  const m: Message = { type: "job_step", id: j.id, number: n };
  if (change.title !== undefined) {
    const t = change.title.split(/\s+/).filter(Boolean).join(" ");
    if (!t) return null;
    if (t !== s.title) m.title = t;
  }
  if (change.status !== undefined && change.status !== s.status) m.status = change.status;
  return m.title === undefined && m.status === undefined ? null : m;
}

/** Whether a reply is about job `id` (a `job_step` or `job_cancel` of another job leaves this one as it is). */
export function isAbout(m: unknown, id: string): boolean {
  return (m as { id?: unknown } | null)?.id === id;
}

/** The mark of a step, as the plan's file writes it. */
export function markOf(s: StepStatus): string {
  return s === "done" ? "[x]" : s === "doing" ? "[/]" : s === "blocked" ? "[!]" : "[ ]";
}
