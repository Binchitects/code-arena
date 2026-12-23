// What is typed in the box and not sent is kept by the program for the session (`keep_draft`), a moment after the
// last key, so that it is there again after a reload or a power cut.

export type Timers = { set(f: () => void, ms: number): unknown; clear(t: unknown): void };

const AFTER = 1000;

export function draftKeeper(
  send: (text: string) => void,
  timers: Timers = { set: (f, ms) => setTimeout(f, ms), clear: (t) => clearTimeout(t as number) },
) {
  // What the program has: nothing is said until the box differs from it.
  let kept = "";
  let waiting: unknown;
  return {
    /** The box holds `text` now. An emptied box (the message was sent) is said at once. */
    changed(text: string): void {
      if (waiting !== undefined) timers.clear(waiting);
      waiting = undefined;
      if (text === kept) return;
      const say = () => {
        waiting = undefined;
        kept = text;
        send(text);
      };
      if (text === "") say();
      else waiting = timers.set(say, AFTER);
    },
    /** The program said what it has for the session now open. */
    restored(text: string): void {
      kept = text;
    },
  };
}
