// Whether the person is at this window, said to the driver as `in_front{front}` for its notices to them elsewhere
// (notify.push): the editor's own word for it, that the window is in front and was used lately. Only that is sent.
import type * as VS from "vscode";

export class InFront {
  private ready = false;
  private last: boolean | null = null;

  constructor(
    private readonly vs: typeof VS,
    private readonly send: (o: Record<string, unknown>) => void,
  ) {}

  start(): VS.Disposable[] {
    const w = this.vs.window;
    return w.onDidChangeWindowState ? [w.onDidChangeWindowState(() => this.say())] : [];
  }

  /** The driver is ready for it: one just started is told at once. */
  setReady(r: boolean): void {
    if (r && !this.ready) this.last = null;
    this.ready = r;
    this.say();
  }

  private say(): void {
    const s = this.vs.window.state;
    if (!this.ready || !s) return;
    const front = s.focused && s.active !== false;
    if (front === this.last) return;
    this.last = front;
    this.send({ type: "in_front", front });
  }
}
