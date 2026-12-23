import { type Task, byDate } from "./order.ts";

/** A board keeps its tasks in order as they come. */
export class Board {
  readonly tasks: Task[] = [];

  add(task: Task): void {
    this.tasks.push(task);
    byDate(this.tasks);
  }

  summary(): string {
    return this.tasks.map((t) => t.name).join(", ");
  }
}
