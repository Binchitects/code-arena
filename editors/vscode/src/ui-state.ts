// What each state of the program looks like in the editor: words, status bar item, context keys. Pure, no VS Code.
import { HostState } from "./protocol";

export type StatusBarSetting = "always" | "problems" | "never";

/** The value of the `codeArena.state` context key (what `viewsWelcome` and `when` clauses read). `dropped` is a start in progress. */
export type ContextState = "starting" | "ready" | "nofolder" | "nocli" | "silent" | "crashed" | "refused";

export function contextState(s: HostState): ContextState {
  return s === "dropped" ? "starting" : s;
}

/** The states in which the chat page is replaced by the native welcome view. */
export function isProblem(s: HostState): boolean {
  return s === "nofolder" || s === "nocli" || s === "silent" || s === "crashed" || s === "refused";
}

export function parseStatusBarSetting(v: unknown): StatusBarSetting {
  return v === "always" || v === "never" ? v : "problems";
}

export interface BarLook {
  visible: boolean;
  text: string;
  tooltip: string;
  command: string;
  /** Which theme colour tints the item, if any. */
  tint: "error" | "warning" | null;
}

const ICON: Record<HostState, string> = {
  starting: "$(loading~spin)",
  dropped: "$(sync~spin)",
  ready: "$(comment-discussion)",
  nofolder: "$(folder)",
  nocli: "$(warning)",
  refused: "$(warning)",
  silent: "$(error)",
  crashed: "$(error)",
};

const SHORT: Record<HostState, string> = {
  starting: "Starting",
  dropped: "Restarting",
  ready: "",
  nofolder: "No folder",
  nocli: "Not found",
  refused: "Refused",
  silent: "Not answering",
  crashed: "Stopped",
};

const COMMAND: Record<HostState, string> = {
  starting: "codeArena.openChat",
  dropped: "codeArena.openChat",
  ready: "codeArena.openChat",
  nofolder: "workbench.action.files.openFolder",
  nocli: "codeArena.problem.focus",
  refused: "codeArena.restart",
  silent: "codeArena.restart",
  crashed: "codeArena.restart",
};

const HINT: Record<HostState, string> = {
  starting: "Click to show the chat.",
  dropped: "Click to show the chat.",
  ready: "Click to show the chat.",
  nofolder: "Click to open a folder.",
  nocli: "Click to see how to fix it.",
  refused: "Click to restart.",
  silent: "Click to restart.",
  crashed: "Click to restart.",
};

export function plainWords(state: HostState, text: string): string {
  if (text) return text;
  switch (state) {
    case "ready": return "Code Arena is ready.";
    case "starting": return "Code Arena is starting.";
    case "nofolder": return "Open a folder to use Code Arena.";
    default: return "Code Arena is not running.";
  }
}

/** What the session does while the program is ready: whether it answers, and how much waits for the person. */
export interface Turn {
  running: boolean;
  waiting: number;
}

export const waitsText = (n: number): string => (n === 1 ? "Code Arena waits for your answer." : `Code Arena waits for ${n} answers of yours.`);

export function barLook(state: HostState, text: string, setting: StatusBarSetting, turn: Turn = { running: false, waiting: 0 }): BarLook {
  if (state === "ready" && turn.waiting > 0) {
    // Shown with the default setting too: a question nobody sees holds the answer up.
    return { visible: setting !== "never", text: "$(bell-dot) Code Arena: needs you", tooltip: `${waitsText(turn.waiting)}\nClick to show the chat.`, command: "codeArena.openChat", tint: "warning" };
  }
  if (state === "ready" && turn.running) {
    return { visible: setting === "always", text: "$(loading~spin) Code Arena", tooltip: "Code Arena is answering.\nClick to show the chat.", command: "codeArena.openChat", tint: null };
  }
  const visible = setting === "always" || (setting === "problems" && state !== "ready");
  const short = SHORT[state];
  return {
    visible,
    text: `${ICON[state]} Code Arena${short ? ": " + short : ""}`,
    tooltip: `${plainWords(state, text)}\n${HINT[state]}`,
    command: COMMAND[state],
    tint: state === "silent" || state === "crashed" ? "error" : state === "nocli" || state === "refused" ? "warning" : null,
  };
}

/** The button of a notification or of the page's message, by the name the page sends, to the command it runs. Nothing else is run. */
export const PAGE_COMMANDS: Record<string, string> = {
  restart: "codeArena.restart",
  showLog: "codeArena.showLog",
  chooseProgram: "codeArena.chooseProgram",
  copyInstall: "codeArena.copyInstallCommand",
  installTerminal: "codeArena.openInstallTerminal",
  installPage: "codeArena.openInstallPage",
  checkAgain: "codeArena.checkAgain",
  openFolder: "workbench.action.files.openFolder",
  chooseProject: "codeArena.chooseProject",
  // `/resume` and `/projects` typed in the chat: the editor's own views are shown (the page opens no copy of them).
  showSessions: "codeArena.sessions.focus",
  showProjects: "codeArena.projects.focus",
};
