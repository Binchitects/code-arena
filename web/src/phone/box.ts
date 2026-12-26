// The words a person writes on the phone: what stands in each row's box, and what is on its way. Words leave a box only
// when the session said that it has them (`took`, `user`, `queued`, `deferred`); a no, or a note that they were not
// sent, leaves them where they are, and brings them back where they are not. Plain functions: `phone.ts` holds the boxes.
import { givenBack } from "../queue.ts";

/** The most a message may hold, in bytes of UTF-8: a Persian letter is two of them. */
export const MOST = 64 * 1024;

export type Way = "now" | "after";
export type Box = {
  text: string;
  /** Words on their way, under the name the phone gave them. */
  sent?: { key: string; text: string };
  /** The name of words that may have reached the session though nothing said so: the same words go under it again, so
   * that they are taken once. */
  maybe?: { key: string; text: string };
  /** Why the words did not go, or what is wrong with them. */
  said?: string;
};

export const EMPTY: Box = { text: "" };

export const bytes = (text: string): number => new TextEncoder().encode(text).length;

/** What is said of words that are too long to go; none when they are not. */
export function tooLong(text: string): string | undefined {
  // Fewer letters than a third of the most cannot be too many bytes: not counted at each key.
  if (text.length * 3 <= MOST) return undefined;
  const n = bytes(text);
  if (n <= MOST) return undefined;
  const over = Math.min(99, Math.max(1, Math.ceil(((n - MOST) / n) * 100)));
  return `Too long to send in one message. Take out about ${over}% of it, or send it in parts.`;
}

/** The person wrote. */
export const wrote = (b: Box, text: string): Box => ({ ...b, text, said: tooLong(text) });

/** The box as the words go out of it: they stay in it. None: nothing goes (`said` says why). */
export function going(b: Box, fresh: () => string): { box: Box; key: string } | { box: Box } {
  if (b.sent || !b.text.trim()) return { box: b };
  const said = tooLong(b.text);
  if (said) return { box: { ...b, said } };
  const key = b.maybe?.text === b.text ? b.maybe.key : fresh();
  return { box: { text: b.text, sent: { key, text: b.text } }, key };
}

/** The session has the words of `key`: they leave the box, and what was written since stays. */
export function arrived(b: Box, key: unknown): Box {
  if (b.sent?.key === key) return { text: b.text === b.sent!.text ? "" : b.text };
  // It says so late, of words given back by then.
  if (b.maybe && b.maybe.key === key) return { ...b, text: b.text === b.maybe.text ? "" : b.text, maybe: undefined, said: undefined };
  return b;
}

/** The words of `key` did not go: they are in the box, and why is said. */
export function returned(b: Box, key: unknown, why: string): Box {
  if (b.sent?.key !== key) return b;
  const words = b.sent!.text;
  return { text: givenBack(b.text, words), said: why, maybe: { key: b.sent!.key, text: words } };
}

/** The engine began anew: whether words on their way arrived is not known. */
export const unsure = (b: Box): Box => (b.sent ? { text: givenBack(b.text, b.sent.text), maybe: b.sent } : b);

/** Words kept from the last time, or shared into the app: beside what is there. */
export const added = (b: Box, text: string): Box => {
  if (b.text.includes(text)) return b;
  return wrote(b, givenBack(b.text, text));
};
