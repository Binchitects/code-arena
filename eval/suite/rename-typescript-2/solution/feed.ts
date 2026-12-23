// The newest things first.
import { type Clock, minutesAgo } from "./clock.ts";

export function recent(clock: Clock, times: number[], within: number): number[] {
  return times.filter((t) => minutesAgo(clock, t) <= within && t <= clock.millisNow()).sort((a, b) => b - a);
}
