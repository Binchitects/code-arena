// Tasks and their order.

export interface Task {
  name: string;
  due: number;
}

/** Puts the tasks in the order they are due. */
export function byDate(tasks: Task[]): Task[] {
  return tasks.sort((a, b) => a.due - b.due);
}
