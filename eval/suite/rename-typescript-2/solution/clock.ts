// Time that a test can set.

export interface Clock {
  millisNow(): number;
}

export function fixedClock(at: number): Clock {
  return { millisNow: () => at };
}

/** How many whole minutes `at` is behind the clock. */
export function minutesAgo(clock: Clock, at: number): number {
  return Math.floor((clock.millisNow() - at) / 60000);
}
