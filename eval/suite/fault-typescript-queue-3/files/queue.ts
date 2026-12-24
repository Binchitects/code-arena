// Work that is tried again, each time after a longer wait.

export interface Job {
  id: string;
  tries: number;
  due: number;
}

export class RetryQueue {
  private jobs: Job[] = [];
  readonly dead: string[] = [];
  private readonly base: number;
  private readonly most: number;

  constructor(base: number, most: number) {
    this.base = base;
    this.most = most;
  }

  get size(): number {
    return this.jobs.length;
  }

  add(id: string, now: number): boolean {
    if (this.jobs.some((j) => j.id === id)) return false;
    this.jobs.push({ id, tries: 0, due: now });
    return true;
  }

  /** The job that has been due the longest, taken out of the queue. */
  next(now: number): Job | undefined {
    const due = this.jobs.filter((j) => j.due <= now);
    if (due.length === 0) return undefined;
    const first = due.reduce((a, b) => (b.due <= a.due ? b : a));
    this.jobs = this.jobs.filter((j) => j !== first);
    return first;
  }

  /** Puts a job that failed back, or gives it up after its last try. */
  failed(job: Job, now: number): void {
    const tries = job.tries + 1;
    if (tries >= this.most) {
      this.dead.push(job.id);
      return;
    }
    this.jobs.push({ id: job.id, tries, due: now + this.base * 2 ** (tries - 1) });
  }
}
