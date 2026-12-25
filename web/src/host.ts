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
  /** A command of the editor that opens one of the feature panels (`{t:"panel", section}`); the name is the page's to check. */
  panel?(section: string): void;
  /** Whether the host holds requests back for want of an Arena project, and the words for it. */
  gate?(g: Gate): void;
};

/** `held`: no request is sent until a project is chosen (the box is off and says why). */
export type Gate = { held: boolean; text: string };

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

/** The states in which a message panel replaces the chat. */
const FAILED = ["nofolder", "nocli", "silent", "crashed", "refused"];

/** The "Connecting" loader is not shown where a message panel says why there is no session. */
export function loaderShown(state: string): boolean {
  return !FAILED.includes(state);
}

export type Panel = { title: string; text: string; actions: { id: string; label: string; primary?: boolean }[] };

/**
 * The small message page for a state in which the chat cannot work; null when the chat (or its loader) is shown.
 * Action ids are names the host maps to its own commands (`{t:"command", id}`); nothing else is ever asked of it.
 */
export function panelOf(s: Status): Panel | null {
  const log = { id: "showLog", label: "Show Log" };
  const restart = { id: "restart", label: "Restart", primary: true };
  switch (s.state) {
    case "nofolder":
      return { title: "No folder is open", text: "Code Arena works in a folder. Open one to start.", actions: [{ id: "openFolder", label: "Open Folder", primary: true }] };
    case "nocli":
      return {
        title: "Code Arena is not installed",
        text: s.text,
        actions: [
          { id: "copyInstall", label: "Copy install command", primary: true },
          { id: "installTerminal", label: "Open terminal" },
          { id: "installPage", label: "Open install page" },
          { id: "chooseProgram", label: "Choose program…" },
          { id: "checkAgain", label: "Check again" },
          log,
        ],
      };
    case "silent":
      return { title: "Code Arena does not answer", text: s.text, actions: [restart, log] };
    case "crashed":
      return { title: "Code Arena stopped", text: s.text, actions: [restart, log] };
    case "refused":
      return { title: "Code Arena refused the connection", text: s.text, actions: [restart, log] };
    default:
      return null;
  }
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
    } else if (m.t === "gate" && typeof (m as { held?: unknown }).held === "boolean") {
      this.#hooks.gate?.({ held: (m as { held: boolean }).held, text: typeof m.text === "string" ? m.text : "" });
    } else if (m.t === "insert" && typeof m.text === "string") {
      this.#hooks.insert?.(m.text);
    } else if (m.t === "panel" && typeof (m as { section?: unknown }).section === "string") {
      this.#hooks.panel?.((m as { section: string }).section);
    } else if (m.t === "in" && typeof m.line === "string") {
      try {
        this.#hooks.message(JSON.parse(m.line));
      } catch {
        // A line the page does not know: left out.
      }
    }
  }
}

/** The page inside the Android app: a channel the app's shell gives it once, a line of JSON each way. */
export type PhonePort = { postMessage(m: string): void; onmessage: ((e: { data: unknown }) => void) | null };
export type PhoneWin = { addEventListener(type: "message", f: (e: { data: unknown; ports: readonly unknown[] }) => void): void };

export class PhoneTransport<Line> {
  #port: PhonePort | null = null;

  /**
   * `heard` reads one line, `open` is called when the channel is there. The shell sends `port` with it once the page is
   * loaded; the first one counts, and whatever comes to the window after it is nobody's.
   */
  constructor(win: PhoneWin, hooks: { heard(line: string): Line | null; message(m: Line): void; open(): void }) {
    win.addEventListener("message", (e) => {
      const port = e.ports[0] as PhonePort | undefined;
      if (this.#port || e.data !== "port" || !port) return;
      this.#port = port;
      port.onmessage = (e) => {
        if (typeof e.data !== "string") return;
        for (const line of e.data.split("\n")) {
          const m = line ? hooks.heard(line) : null;
          if (m !== null) hooks.message(m);
        }
      };
      hooks.open();
    });
  }

  /** Whether it was sent: not before the channel is there. */
  send(v: Record<string, unknown>): boolean {
    if (!this.#port) return false;
    this.#port.postMessage(JSON.stringify(v));
    return true;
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
  /** A button of the message panel: a name the host knows, not a command id. */
  command: (id: string) => ({ t: "command", id }),
  /** A file named in an answer: from the folder that is open. */
  open: (path: string, line?: number) => (line === undefined ? { t: "open", path } : { t: "open", path, line }),
  /** A file named by its change or by the program's own lists: from the repository's top, which is another folder than
   * the open one when that is inside a repository. */
  openFromTop: (path: string) => ({ t: "open", path, top: true }),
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
    several: "Not reverted: it is one file of a change of several. Rewind to before its request to take all of it back.",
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
