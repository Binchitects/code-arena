// A time in words, by ageInMinutes.
import { type Clock, ageInMinutes } from "./clock.ts";

export function label(clock: Clock, at: number): string {
  const n = ageInMinutes(clock, at);
  if (n < 1) return "just now";
  return n === 1 ? "a minute ago" : `${n} minutes ago`;
}
