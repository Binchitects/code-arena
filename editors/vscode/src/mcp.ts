// Farzan's tool servers for an editor's own agent. No VS Code in here: the request/reply correlation with timeouts,
// the cache per ready, and the rule that a key (the `editor_mcp_resolve` reply) lives in memory only, never in a log.
import { Clock } from "./host";
import { isErrorLine, redact } from "./protocol";

export interface McpItem {
  id: string;
  label: string;
  url: string;
  scope: string | null;
}

export const MCP_LIST_MS = 5000;
export const MCP_RESOLVE_MS = 10000;

interface Pending {
  type: "editor_mcp" | "editor_mcp_resolve";
  id: string | null;
  ok(m: Record<string, unknown>): void;
  fail(e: Error): void;
  timer: unknown;
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

export class McpBroker {
  private ready = false;
  private pending: Pending[] = [];
  private waiting: Array<() => void> = [];
  private cache: Promise<McpItem[]> | null = null;

  constructor(
    /** Writes one JSON line to the driver; false when it could not be. */
    private readonly send: (o: Record<string, unknown>) => boolean,
    private readonly clock: Clock,
    private readonly log: (t: string) => void = () => {},
    private readonly listMs = MCP_LIST_MS,
    private readonly resolveMs = MCP_RESOLVE_MS,
  ) {}

  setReady(r: boolean): void {
    if (r === this.ready) return;
    this.ready = r;
    // An ask made before ready is still waiting for this ready, so its cache stays; a list from a ready that ended goes.
    if (!r) this.cache = null;
    if (r) {
      for (const w of this.waiting.splice(0)) w();
    } else {
      for (const p of this.pending.splice(0)) this.settle(p, () => p.fail(new Error("Code Arena is not connected")));
    }
  }

  /** Forget the cached list (the next ask goes to the driver). */
  invalidate(): void {
    this.cache = null;
  }

  /** What is enabled and reachable (no key in it). Cached until the next ready or invalidate. */
  items(): Promise<McpItem[]> {
    if (this.cache) return this.cache;
    const p = this.ask("editor_mcp", null, {}, this.listMs).then((m) => {
      const reason = typeof m.reason === "string" && m.reason !== "" ? m.reason : null;
      const out: McpItem[] = [];
      if (Array.isArray(m.items)) {
        for (const it of m.items.slice(0, 8)) {
          if (!isRecord(it) || typeof it.id !== "string" || typeof it.url !== "string") continue;
          out.push({
            id: it.id,
            label: typeof it.label === "string" && it.label !== "" ? it.label : it.id,
            url: it.url,
            scope: typeof it.scope === "string" ? it.scope : null,
          });
        }
      }
      if (out.length === 0 && reason) this.log(`Farzan tools not offered: ${redact(reason)}`);
      return out;
    });
    this.cache = p;
    p.catch(() => {
      if (this.cache === p) this.cache = null;
    });
    return p;
  }

  /** The headers (they carry the key) for one item; the caller passes them on and keeps nothing. */
  async resolve(id: string): Promise<Record<string, string>> {
    const m = await this.ask("editor_mcp_resolve", id, { id }, this.resolveMs);
    if (!isRecord(m.headers)) {
      throw new Error(typeof m.error === "string" && m.error !== "" ? redact(m.error).slice(0, 200) : "Code Arena gave no access");
    }
    const h: Record<string, string> = {};
    for (const [k, v] of Object.entries(m.headers)) if (typeof v === "string") h[k] = v;
    return h;
  }

  /**
   * Takes a reply line from the driver (`editor_mcp` or `editor_mcp_resolve`). Never logs it and never forwards it.
   * An `error` the driver sends for a resolve is a reply naming the id; one without it is left to the timeout.
   */
  onLine(line: string): void {
    let m: unknown;
    try {
      m = JSON.parse(line);
    } catch {
      return;
    }
    if (!isRecord(m) || typeof m.type !== "string") return;
    const id = typeof m.id === "string" ? m.id : null;
    const i = this.pending.findIndex((p) => p.type === m.type && (p.type === "editor_mcp" || p.id === id));
    if (i < 0) return;
    const p = this.pending.splice(i, 1)[0];
    this.settle(p, () => p.ok(m as Record<string, unknown>));
  }

  /**
   * A driver `error` line that is of `editor_mcp_resolve` fails the resolve of its `id` (the oldest one when the line
   * has no `id`) with its short text. Returns true when it was taken (the caller does not relay it). Any other error is ignored.
   */
  onError(line: string): boolean {
    if (!isErrorLine(line) || !this.pending.some((p) => p.type === "editor_mcp_resolve")) return false;
    let m: Record<string, unknown>;
    try {
      const v: unknown = JSON.parse(line);
      if (!isRecord(v)) return false;
      m = v;
    } catch {
      return false;
    }
    if (m.of !== "editor_mcp_resolve") return false;
    const id = typeof m.id === "string" ? m.id : null;
    const i = this.pending.findIndex((p) => p.type === "editor_mcp_resolve" && (id === null || p.id === id));
    if (i < 0) return false;
    let text = "Code Arena refused";
    for (const k of ["text", "error", "message"]) if (typeof m[k] === "string" && m[k] !== "") { text = m[k] as string; break; }
    const p = this.pending.splice(i, 1)[0];
    this.settle(p, () => p.fail(new Error(redact(text).slice(0, 200))));
    return true;
  }

  private settle(p: Pending, f: () => void): void {
    this.clock.clearTimeout(p.timer);
    f();
  }

  private ask(type: Pending["type"], id: string | null, body: Record<string, unknown>, ms: number): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
      const p: Pending = { type, id, ok: resolve, fail: reject, timer: null };
      const go = (): void => {
        if (!this.ready) return p.fail(new Error("Code Arena is not connected"));
        this.pending.push(p);
        if (!this.send({ type, ...body })) {
          this.pending.splice(this.pending.indexOf(p), 1);
          this.clock.clearTimeout(p.timer);
          p.fail(new Error("Code Arena is not connected"));
        }
      };
      p.timer = this.clock.setTimeout(() => {
        const w = this.waiting.indexOf(go);
        if (w >= 0) this.waiting.splice(w, 1);
        const i = this.pending.indexOf(p);
        if (i >= 0) this.pending.splice(i, 1);
        p.fail(new Error("Code Arena did not answer in time"));
      }, ms);
      if (this.ready) go();
      else this.waiting.push(go);
    });
  }
}
