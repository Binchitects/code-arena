// When the chat's quieter parts show, as the native window decides it: the plan bar while its plan runs, and the
// context ring's number once the window fills. Plain functions, so the page and its tests share them.

/** A plan as the session says it (`tasks`). */
type Plan = { steps: { status: string }[]; review?: string };

/** Whether the plan bar shows: while a step is not done, or while the plan waits for the person's review. Done, the
 * bar goes; the thread keeps the plan's record. */
export function planShown(plan: Plan | null | undefined): boolean {
  if (!plan) return false;
  return plan.review === "proposed" || plan.steps.some((s) => s.status !== "done");
}

/** Whether the ring says its percent beside it: above 70 (rounded), or once it warns (`high`, the compaction share
 * reached); else the percent is in its tooltip. */
export function percentShown(share: number, high: boolean): boolean {
  return high || Math.round(share * 100) > 70;
}
