// The page inside VS Code's webview: lines go to the extension host with postMessage, and come back as `message`
// events. No imports, so a test can run it against a fake `acquireVsCodeApi` and a fake window.

export type VsCodeApi = { postMessage(m: unknown): void };
export type Win = { addEventListener(type: "message", f: (e: { data: unknown }) => void): void };

/** What the host says of the driver: the page is connected while it is `ready`. */
export type Status = { state: string; text: string };

export type Hooks = {
  /** One line from the driver, parsed. */
  message(m: unknown): void;
  status(s: Status): void;
};

/** Whether this page runs in a VS Code webview. */
export function inVsCode(g: { acquireVsCodeApi?: unknown } = globalThis): boolean {
  return typeof g.acquireVsCodeApi === "function";
}

/**
 * What the page does when the host's status changes: whether it counts as connected, and which lines it sends.
 * The driver sends no `state` until it is told `hello` (over the WebSocket the server does that), so the page says
 * it whenever the status turns ready from not ready, a restart included.
 */
export function onStatus(was: string, now: string): { connected: boolean; send: ("hello" | "settings")[] } {
  return { connected: now === "ready", send: now === "ready" && was !== "ready" ? ["hello", "settings"] : [] };
}

/** The "Connecting" loader is not shown where the banner alone says why there is no session. */
export function loaderShown(state: string): boolean {
  return state !== "nofolder" && state !== "nocli" && state !== "refused";
}

export class VsCodeTransport {
  state = "starting";
  #api: VsCodeApi;
  #hooks: Hooks;

  constructor(api: VsCodeApi, win: Win, hooks: Hooks) {
    this.#api = api;
    this.#hooks = hooks;
    win.addEventListener("message", (e) => this.#in(e.data));
  }

  /** Tells the host the page has loaded (it replays the last status and the driver's `state`). */
  ready(): void {
    this.#api.postMessage({ t: "ready" });
  }

  /** Whether it was sent: not while the driver is not ready. */
  send(v: Record<string, unknown>): boolean {
    if (this.state !== "ready") return false;
    this.#api.postMessage({ t: "out", line: JSON.stringify(v) });
    return true;
  }

  #in(d: unknown): void {
    if (typeof d !== "object" || d === null) return;
    const m = d as { t?: unknown; line?: unknown; state?: unknown; text?: unknown };
    if (m.t === "status" && typeof m.state === "string") {
      this.state = m.state;
      this.#hooks.status({ state: m.state, text: typeof m.text === "string" ? m.text : "" });
    } else if (m.t === "in" && typeof m.line === "string") {
      try {
        this.#hooks.message(JSON.parse(m.line));
      } catch {
        // A line the page does not know: left out.
      }
    }
  }
}
