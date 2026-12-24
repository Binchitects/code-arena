// The newest things first.
import { type Clock, ageInMinutes } from "./clock.ts";

export function recent(clock: Clock, times: number[], within: number): number[] {
  return times.filter((t) => ageInMinutes(clock, t) <= within && t <= clock.readNow()).sort((a, b) => b - a);
}
