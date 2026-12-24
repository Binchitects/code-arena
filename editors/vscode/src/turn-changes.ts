// What the last answer changed, read from the driver's lines: each file once, with the call that changed it first (its
// text before that call is the text before the answer). Edits only: what a command wrote has no diff. A change of several
// files says a diff of each (`diffs`), and how many files more it changed. Pure.
import { parsedLine } from "./protocol";

const TYPE_RE = /^\{\s*(?:"to_face"\s*:\s*\d{1,9}\s*,\s*)?"type"\s*:\s*"(turn_start|tool_end|state|diff_reverted)"/;

/** The driver keeps the text before of this many calls, and of this many files of one. */
export const MOST_FILES = 40;

const obj = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});

export interface Changed {
  call: string;
  path: string;
}

export class TurnChanges {
  private readonly files = new Map<string, string>();
  private untold = 0;
  private session: string | null = null;

  /** The files changed, in the order they were. */
  list(): Changed[] {
    return [...this.files].map(([path, call]) => ({ call, path }));
  }

  /** How many files more were changed, whose text before is not to be had. */
  unlisted(): number {
    return this.untold;
  }

  reset(): void {
    this.clear();
    this.session = null;
  }

  private clear(): void {
    this.files.clear();
    this.untold = 0;
  }

  /** The files of a change of several. */
  private several(call: string, diffs: unknown[], more: unknown): void {
    if (typeof more === "number" && more > 0) this.untold += more;
    for (const d of diffs.map(obj)) {
      if (typeof d.path !== "string" || d.path === "") continue;
      // Moved, the file is not where an earlier call of the answer left it, so that call's text before is no use.
      const known = typeof d.from === "string" ? this.files.delete(d.from) : false;
      const lines = Array.isArray(d.lines) && (d.lines.length > 0 || Number(d.more) > 0) && d.named !== true;
      if (lines && !known && !this.files.has(d.path)) this.files.set(d.path, call);
      else if (known || d.named === true) this.untold += 1;
    }
  }

  /** Reads a line; whether there is something to show may be another after it (then true). */
  apply(line: string): boolean {
    const type = TYPE_RE.exec(line.slice(0, 64))?.[1];
    if (!type || (type === "tool_end" && !/"diffs?"/.test(line))) return false;
    const had = this.files.size > 0;
    if (type === "turn_start") {
      // Said again to a page that loads meanwhile, it begins no new answer: what is known of this one stays, as the
      // driver may have dropped the first edits from what it says again.
      if (parsedLine(line)?.replay !== true) this.clear();
    } else {
      const m = parsedLine(line);
      if (m === null) return false;
      if (type === "state") {
        const session = typeof m.session === "string" ? m.session : null;
        if (this.session !== null && session !== this.session) this.clear();
        this.session = session;
      } else if (type === "tool_end") {
        const path = obj(m.diff).path;
        if (typeof m.id !== "string" || m.id === "") return false;
        if (Array.isArray(m.diffs)) this.several(m.id, m.diffs, m.more_files);
        else if (typeof path === "string" && path !== "" && !this.files.has(path)) this.files.set(path, m.id);
      } else if (m.ok === true && typeof m.path === "string" && this.files.get(m.path) === m.call) {
        // Its first change was taken back, which is done only while the file is as that call left it.
        this.files.delete(m.path);
      }
    }
    return had !== this.files.size > 0;
  }
}
