// A time in words, by minutesAgo.
import { type Clock, minutesAgo } from "./clock.ts";

export function label(clock: Clock, at: number): string {
  const n = minutesAgo(clock, at);
  if (n < 1) return "just now";
  return n === 1 ? "a minute ago" : `${n} minutes ago`;
}
