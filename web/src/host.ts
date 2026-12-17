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
  /** Text the host toHost to put in the message box (`codeArena.addSelection`, `codeArena.addFile`). */
  insert?(text: string): void;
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

  /** A request to the host itself (not a line to the driver): it is not held back while the driver is not ready. */
  post(m: Record<string, unknown>): void {
    this.#api.postMessage(m);
  }

  #in(d: unknown): void {
    if (typeof d !== "object" || d === null) return;
    const m = d as { t?: unknown; line?: unknown; state?: unknown; text?: unknown };
    if (m.t === "status" && typeof m.state === "string") {
      this.state = m.state;
      this.#hooks.status({ state: m.state, text: typeof m.text === "string" ? m.text : "" });
    } else if (m.t === "insert" && typeof m.text === "string") {
      this.#hooks.insert?.(m.text);
    } else if (m.t === "in" && typeof m.line === "string") {
      try {
        this.#hooks.message(JSON.parse(m.line));
      } catch {
        // A line the page does not know: left out.
      }
    }
  }
}

/** The diff a `tool_end` carries (`diff{path, added, removed, created, ...}`), as the page keeps it; none when it has none. */
export type Change = { path: string; added: number; removed: number; created: boolean };

export function changeOf(m: unknown): Change | undefined {
  const d = (m as { diff?: unknown } | null)?.diff;
  if (typeof d !== "object" || d === null) return undefined;
  const x = d as { path?: unknown; added?: unknown; removed?: unknown; created?: unknown };
  if (typeof x.path !== "string" || !x.path) return undefined;
  const n = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
  return { path: x.path, added: n(x.added), removed: n(x.removed), created: x.created === true };
}

/** What the page tells the host about a change and a file: the host does the rest (it writes the driver's lines itself). */
export const toHost = {
  diff: (call: string, path: string) => ({ t: "diff", call, path }),
  revert: (call: string, path: string) => ({ t: "revert", call, path }),
  changed: (path: string) => ({ t: "changed", path }),
  open: (path: string, line?: number) => (line === undefined ? { t: "open", path } : { t: "open", path, line }),
};

/** The words under a change block for a `diff_reverted` message; none when the message is not one or has no call. */
export function revertedNote(m: unknown): { call: string; text: string } | undefined {
  const x = m as { type?: unknown; call?: unknown; ok?: unknown; reason?: unknown } | null;
  if (x?.type !== "diff_reverted" || typeof x.call !== "string") return undefined;
  if (x.ok === true) return { call: x.call, text: "Reverted." };
  const why: Record<string, string> = {
    changed: "Not reverted: the file changed since.",
    dirty: "Not reverted: the file has unsaved changes in the editor.",
    outside: "Not reverted: the file is outside the folder.",
    gone: "Not reverted: the earlier text is gone.",
  };
  const r = typeof x.reason === "string" ? x.reason : "";
  return { call: x.call, text: why[r] ?? "Not reverted." };
}

/** The box's text with `add` put at its end, on a line of its own when the box holds words. */
export function inserted(box: string, add: string): string {
  if (!add) return box;
  if (!box) return add;
  return box.endsWith("\n") ? box + add : `${box}\n${add}`;
}
