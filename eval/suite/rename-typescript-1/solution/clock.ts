// Time that a test can set.

export interface Clock {
  readNow(): number;
}

export function fixedClock(at: number): Clock {
  return { readNow: () => at };
}

/** How many whole minutes `at` is behind the clock. */
export function ageInMinutes(clock: Clock, at: number): number {
  return Math.floor((clock.readNow() - at) / 60000);
}
