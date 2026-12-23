import { type Task, byDate } from "./order.ts";

/** The task that is due first. */
export function firstDue(tasks: Task[]): Task | undefined {
  return byDate([...tasks])[0];
}
