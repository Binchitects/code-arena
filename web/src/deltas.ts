/**
 * Words that arrive faster than the page draws, joined into one store update per frame.
 *
 * A model streams a word or two at a time, tens of times a second; each store update makes the answer's text split
 * and lay out again. Joined per frame, the page does that once for the many words that came since the last frame. The
 * order of what is shown never changes: anything that is not a word first writes out the words held (`flush`), and a
 * word of another kind than the one held writes it out too.
 */
export type Kind = "text" | "reasoning";

export class Deltas {
  private held: { kind: Kind; text: string } | undefined;
  private frame: number | undefined;
  private write: (kind: Kind, text: string) => void;
  private later: (f: () => void) => number;
  private cancel: (id: number) => void;

  /**
   * @param write puts the held words where they are shown
   * @param later runs `f` at the next frame (`requestAnimationFrame` in a page); returns what `cancel` takes
   * @param cancel stops a `later`
   */
  constructor(
    write: (kind: Kind, text: string) => void,
    later: (f: () => void) => number,
    cancel: (id: number) => void,
  ) {
    this.write = write;
    this.later = later;
    this.cancel = cancel;
  }

  push(kind: Kind, text: string): void {
    if (this.held && this.held.kind !== kind) this.flush();
    if (this.held) this.held.text += text;
    else this.held = { kind, text };
    if (this.frame === undefined) this.frame = this.later(() => this.flush());
  }

  /** Write out what is held, now. Safe to call with nothing held. */
  flush(): void {
    if (this.frame !== undefined) {
      this.cancel(this.frame);
      this.frame = undefined;
    }
    const h = this.held;
    this.held = undefined;
    if (h && h.text) this.write(h.kind, h.text);
  }
}
