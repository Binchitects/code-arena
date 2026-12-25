// What the empty pages say, as the window says it (`agent/composer.rs`, `editor/watermark.rs`; a test compares the
// words). No page in it, so a test can read it.

/** The question over the box while nothing was said yet. */
export const ASKS = "What should we work on?";

/** What each mode lets run without asking. */
const LETS: Record<string, string> = {
  ask: "edits and commands ask first",
  "auto-edit": "file edits run without asking; commands ask",
  plan: "read-only: no edits, no commands",
  yolo: "nothing asks: edits and commands run at once",
};

/** The line under the question: the project and the mode in force. */
export function welcomeLine(folder: string, mode: string): string {
  const place = folder.replace(/[/\\]+$/, "").split(/[/\\]/).pop() || "this folder";
  const what = `Code Arena reads and changes the code in ${place}, and runs commands.`;
  const lets = LETS[mode];
  return lets ? `${what} Mode ${mode[0]!.toUpperCase()}${mode.slice(1)}: ${lets}.` : what;
}

/** What the cards under the box send, each with its codicon. */
export const FIRST_MESSAGES: { icon: string; text: string }[] = [
  { icon: "beaker", text: "How is this project built and tested? Run the tests and tell me what fails." },
  { icon: "checklist", text: "Find the TODOs and FIXMEs in the code and sum them up by area." },
  { icon: "diff", text: "Review the uncommitted changes (git diff) and point out problems." },
];

/** What the empty editor names with its keys: the window's rows whose keys this page has. */
export const KEY_ROWS: { what: string; keys: string }[] = [
  { what: "Show All Commands", keys: "Ctrl+Shift+P" },
  { what: "Go to File", keys: "Ctrl+P" },
  { what: "Find in Files", keys: "Ctrl+Shift+F" },
  { what: "Toggle Terminal", keys: "Ctrl+`" },
  { what: "Open Chat", keys: "Ctrl+Alt+I" },
];
