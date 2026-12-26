// Times in words a person says: "14:02", "12 min", "Yesterday". By the phone's own clock.

const two = (n: number) => String(n).padStart(2, "0");
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** The day a time is in, as a number that grows by one a day. */
export function dayOf(ms: number): number {
  const d = new Date(ms);
  return Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86_400_000);
}

export function clock(ms: number): string {
  const d = new Date(ms);
  return `${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** "Today", "Yesterday", "Monday" in the last days, "12 Dec", "12 Dec 2025" in another year. */
export function dayWords(ms: number, now: number): string {
  const ago = dayOf(now) - dayOf(ms);
  if (ago === 0) return "Today";
  if (ago === 1) return "Yesterday";
  if (ago === -1) return "Tomorrow";
  const d = new Date(ms);
  if (ago > 1 && ago < 7) return DAYS[d.getDay()]!;
  const year = d.getFullYear() === new Date(now).getFullYear() ? "" : ` ${d.getFullYear()}`;
  return `${d.getDate()} ${MONTHS[d.getMonth()]}${year}`;
}

/** A moment: its time today, else its day with the time. */
export const moment = (ms: number, now: number): string => (dayOf(ms) === dayOf(now) ? clock(ms) : `${dayWords(ms, now)}, ${clock(ms)}`);

/** How long something lasts, short: "now" under a minute, "12 min", "3 h", "2 days". */
export function lasts(since: number, now: number): string {
  const min = Math.floor(Math.max(0, now - since) / 60_000);
  if (min < 1) return "now";
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  if (h < 24) return `${h} h`;
  const days = Math.floor(h / 24);
  return days === 1 ? "1 day" : `${days} days`;
}

/** The same as it is read out: "12 minutes". */
export function lastsLong(since: number, now: number): string {
  const [n, unit, ...none] = lasts(since, now).split(" ");
  const whole = unit === "min" ? "minute" : unit === "h" ? "hour" : undefined;
  return none.length || !whole ? lasts(since, now) : `${n} ${whole}${n === "1" ? "" : "s"}`;
}
