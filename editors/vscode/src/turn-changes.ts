// What the last answer changed, read from the driver's lines: each file once, with the call that changed it first (its
// text before that call is the text before the answer). Edits only: what a command wrote has no diff. Pure.
import { parsedLine } from "./protocol";

const TYPE_RE = /^\{\s*(?:"to_face"\s*:\s*\d{1,9}\s*,\s*)?"type"\s*:\s*"(turn_start|tool_end|state|diff_reverted)"/;

/** The driver keeps the text before of this many edits. */
export const MOST_FILES = 40;

const obj = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});

export interface Changed {
  call: string;
  path: string;
}

export class TurnChanges {
  private readonly files = new Map<string, string>();
  private session: string | null = null;

  /** The files changed, in the order they were. */
  list(): Changed[] {
    return [...this.files].map(([path, call]) => ({ call, path }));
  }

  reset(): void {
    this.files.clear();
    this.session = null;
  }

  /** Reads a line; whether there is something to show may be another after it (then true). */
  apply(line: string): boolean {
    const type = TYPE_RE.exec(line.slice(0, 64))?.[1];
    if (!type || (type === "tool_end" && !line.includes('"diff"'))) return false;
    const had = this.files.size > 0;
    if (type === "turn_start") {
      // Said again to a page that loads meanwhile, it begins no new answer: what is known of this one stays, as the
      // driver may have dropped the first edits from what it says again.
      if (parsedLine(line)?.replay !== true) this.files.clear();
    } else {
      const m = parsedLine(line);
      if (m === null) return false;
      if (type === "state") {
        const session = typeof m.session === "string" ? m.session : null;
        if (this.session !== null && session !== this.session) this.files.clear();
        this.session = session;
      } else if (type === "tool_end") {
        const path = obj(m.diff).path;
        if (typeof path === "string" && path !== "" && typeof m.id === "string" && m.id !== "" && !this.files.has(path)) this.files.set(path, m.id);
      } else if (m.ok === true && typeof m.path === "string" && this.files.get(m.path) === m.call) {
        // Its first change was taken back, which is done only while the file is as that call left it.
        this.files.delete(m.path);
      }
    }
    return had !== this.files.size > 0;
  }
}
