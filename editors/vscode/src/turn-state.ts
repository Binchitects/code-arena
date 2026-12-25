// Whether an answer is being written and what waits for the person, read from the driver's lines. Pure: no Node, no
// VS Code. Whatever ends a turn, or the program, ends what waited in it: a sign that is never taken down is worse than none.
import { parsedLine, plainLine } from "./protocol";

const TYPE_RE = /^\{\s*(?:"to_face"\s*:\s*\d{1,9}\s*,\s*)?"type"\s*:\s*"([a-z_]+)"/;
const WATCHED = new Set(["state", "status", "turn_start", "turn_end", "ask", "answered", "question", "question_closed", "jobs"]);
const MOST_SUBJECT = 80;

const obj = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

export class TurnState {
  running = false;
  /** Whether a message sent while the agent works is queued for after the work (`chat.whileWorking`), not read by it. */
  queues = false;
  /** What waits, by the question it is: its words in short. */
  private readonly waits = new Map<string, string>();
  /** What was asked and told of already, so that one said again is not told again. */
  private readonly told = new Set<string>();

  get waiting(): number {
    return this.waits.size;
  }

  /** The program ended, or another began: nothing is known. */
  reset(): void {
    this.running = false;
    this.waits.clear();
    this.told.clear();
  }

  /** Reads a line; null when it changes nothing, else the words of what was asked just now (none: only the state changed). */
  apply(line: string): { asked: string[] } | null {
    const type = TYPE_RE.exec(line.slice(0, 64))?.[1];
    if (!type || !WATCHED.has(type)) return null;
    const m = parsedLine(line);
    if (m === null) return null;
    const before = this.mark();
    const asked: string[] = [];
    const wait = (key: string, subject: string): void => {
      const s = plainLine(subject, MOST_SUBJECT) || "a question";
      this.waits.set(key, s);
      if (this.told.has(key)) return;
      this.told.add(key);
      asked.push(s);
    };
    switch (type) {
      case "state":
      case "status":
        if (typeof m.while_working === "string") this.queues = m.while_working === "queue";
        if (typeof m.running !== "boolean") break;
        this.running = m.running;
        if (!m.running) this.endTurn();
        break;
      case "turn_start":
        // One said again (to a page that joined) is followed by what still waits in it.
        this.running = true;
        break;
      case "turn_end":
        this.running = false;
        this.endTurn();
        break;
      case "ask":
        wait(`turn:${String(m.id)}`, str(m.subject) || str(m.title) || str(m.tool));
        break;
      case "question": {
        const q = obj(list(m.questions)[0]);
        wait(`turn:${String(m.id)}`, str(q.header) || str(q.question));
        break;
      }
      case "answered":
      case "question_closed":
        this.waits.delete(`turn:${String(m.id)}`);
        break;
      case "jobs": {
        // The whole list: a job whose question is gone from it waits no more. A schedule's run is not this session's.
        const now = new Set<string>();
        for (const x of list(m.items)) {
          const j = obj(x);
          const id = str(j.id);
          if (j.state !== "waiting" || typeof j.ask !== "number" || id === "" || id.startsWith("schedule:")) continue;
          const key = `job:${id}:${j.ask}`;
          now.add(key);
          wait(key, str(j.question) || str(j.title));
        }
        for (const k of [...this.waits.keys()]) if (k.startsWith("job:") && !now.has(k)) this.waits.delete(k);
        break;
      }
    }
    return asked.length > 0 || this.mark() !== before ? { asked } : null;
  }

  private mark(): string {
    return `${this.running} ${[...this.waits.keys()].join(" ")}`;
  }

  private endTurn(): void {
    for (const k of [...this.waits.keys()]) if (k.startsWith("turn:")) this.waits.delete(k);
  }
}
