// Whether the person is at the page, for the session's notices to them elsewhere: the window has the keyboard's focus,
// the page is seen, and something was typed, pressed or moved in the last two minutes. Said to the session as
// `in_front{front}` when it changes, and again once it is connected again. No imports, so a test can run it with a
// clock of its own.

/** How long nothing is typed or moved before the person seems away. */
export const IDLE_MS = 120_000;

export type Times = {
  now(): number;
  setTimeout(f: () => void, ms: number): unknown;
  clearTimeout(h: unknown): void;
};

export class InFront {
  #say: (front: boolean) => boolean;
  #times: Times;
  /** What the session was last told; none: nothing yet, or it was not connected. */
  #said: boolean | undefined;
  #front: boolean;
  #used: number;
  #timer: unknown;

  /** `say` tells the session, and gives whether it went out. */
  constructor(say: (front: boolean) => boolean, front: boolean, times: Times) {
    this.#say = say;
    this.#front = front;
    this.#times = times;
    this.#used = times.now();
  }

  /** The person typed, pressed or moved something in the page. Called often: past the first it only keeps the time. */
  used(): void {
    this.#used = this.#times.now();
    if (!this.#front || this.#said !== true) this.window(true);
  }

  /** The window came to the front, or went behind. */
  window(front: boolean): void {
    this.#front = front;
    if (front) this.#used = this.#times.now();
    this.#tell();
  }

  /** The session is connected (again): it is told where the person is. */
  connected(): void {
    this.#said = undefined;
    this.#tell();
  }

  stop(): void {
    this.#times.clearTimeout(this.#timer);
    this.#timer = undefined;
  }

  #tell(): void {
    this.stop();
    const left = this.#used + IDLE_MS - this.#times.now();
    const at = this.#front && left > 0;
    if (at) this.#timer = this.#times.setTimeout(() => this.#tell(), left);
    if (at !== this.#said && this.#say(at)) this.#said = at;
  }
}
