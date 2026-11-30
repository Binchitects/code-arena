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

/**
 * The switches this page told the session of and it has not answered yet. Every face is told each one, this page
 * too, so an answer while a later switch is still asked is an old one: not followed. The last answer is the
 * session's mode, and is. A `state` answers them all (a reconnect: an answer may have been lost).
 */
export class Asked {
  #n = 0;
  asked(): void {
    this.#n += 1;
  }
  /** A `workbench_mode` came: whether it is followed. */
  answered(): boolean {
    if (this.#n > 0) this.#n -= 1;
    return this.#n === 0;
  }
  state(): void {
    this.#n = 0;
  }
}
