// Workflow and Coding mode: the page's two faces, as the session keeps the folder's mode (`workbench_mode`). Workflow
// is the chat (the agent face); Coding is the editor's workbench, with the chat in it. A switch keeps the tabs, the
// terminals and the turn: the Coding face stays mounted once shown.

export type Mode = "workflow" | "coding";

/** The mode a message names; anything else is none. */
export function modeOf(v: unknown): Mode | undefined {
  return v === "workflow" || v === "coding" ? v : undefined;
}

/** Where a mode's layout of a folder is kept in the browser. */
export function layoutKey(mode: Mode, folder: string): string {
  return `code-arena.${mode}:${folder}`;
}
