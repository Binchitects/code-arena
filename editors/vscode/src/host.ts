// The host core: starts the CLI, does the hello exchange, relays lines, watches for silence, restarts with
// back-off, quits. Everything outside the process is passed in, so it runs without VS Code.
import { HostState, LineSplitter, checkOutgoing, helloLine, isAliveLine, isDiffContentLine, isMcpLine, isMcpType, isRefusedLine, isStateLine, redact } from "./protocol";

export interface Child {
  write(s: string): void;
  end(): void;
  onStdout(cb: (s: string) => void): void;
  onStderr(cb: (s: string) => void): void;
  onExit(cb: (code: number | null) => void): void;
  onError(cb: (e: Error) => void): void;
  kill(): void;
}

export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(h: unknown): void;
}

export interface Status {
  state: HostState;
  text: string;
}

export interface HostOptions {
  cli: string;
  cwd: string;
  spawn(cli: string, args: string[], cwd: string): Child;
  /** Asks the CLI its version (`<cli> --version`); rejects when it cannot run. */
  getVersion(cli: string): Promise<string>;
  onLine(line: string): void;
  /** A parsed `diff_content` message (the line is also passed to onLine). */
  onDiffContent?(m: Record<string, unknown>): void;
  /** Takes an `editor_mcp*` reply line (it may carry a key): such a line is never passed to onLine nor logged. */
  onMcpLine?(line: string): void;
  /** Whether the hello says `mcp` in `can`; read at each start. Default: no. */
  mcp?: () => boolean;
  onStatus(s: Status): void;
  log(text: string): void;
  /** Whether the driver's stderr is written to the log; read on each line. Default: no. */
  logDriverOutput?: () => boolean;
  clock?: Clock;
  checkMs?: number;
  silenceMs?: number;
  quitMs?: number;
}

export const realClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (h) => clearTimeout(h),
};

export const backoffMs = (attempt: number): number => Math.min(30000, 1000 * 2 ** Math.min(attempt, 10));

type Phase = "idle" | "hello" | "ready" | "refused" | "stopped";

export class HostCore {
  private readonly clock: Clock;
  private readonly checkMs: number;
  private readonly silenceMs: number;
  private readonly quitMs: number;
  private gen = 0;
  private phase: Phase = "idle";
  private child: Child | null = null;
  private attempt = 0;
  private lastSeen = 0;
  private watch: unknown = null;
  private retry: unknown = null;
  private last: Status = { state: "starting", text: "" };
  private lastState: string | null = null;

  constructor(private readonly o: HostOptions) {
    this.clock = o.clock ?? realClock;
    this.checkMs = o.checkMs ?? 5000;
    this.silenceMs = o.silenceMs ?? 15000;
    this.quitMs = o.quitMs ?? 3000;
  }

  get status(): Status {
    return this.last;
  }

  start(): void {
    if (this.phase !== "idle") return;
    this.begin();
  }

  /** Kill what runs, forget the back-off, start again. */
  restart(): void {
    this.teardown();
    this.attempt = 0;
    this.begin();
  }

  /** The page asked for its state again: the last status, then the driver's last `state` line. */
  replay(): void {
    this.o.onStatus(this.last);
    if (this.lastState !== null) this.o.onLine(this.lastState);
  }

  /** A line from the page. Returns why it was not written, or null when it was. */
  fromPage(line: unknown, own = false): string | null {
    const why = checkOutgoing(line);
    if (why !== null) return why;
    if (!own && isMcpType((JSON.parse(line as string) as { type: string }).type)) return "editor_mcp lines are the host's own";
    if (this.phase !== "ready" || !this.child) return "not connected";
    this.child.write((line as string) + "\n");
    return null;
  }

  /** Polite quit, then a kill by the child handle after quitMs. Resolves once the process is gone. */
  quit(): Promise<void> {
    this.phase = "stopped";
    this.gen++;
    this.clearTimers();
    const c = this.child;
    this.child = null;
    if (!c) return Promise.resolve();
    return new Promise<void>((resolve) => {
      let done = false;
      let timer: unknown = null;
      const finish = (): void => {
        if (done) return;
        done = true;
        if (timer !== null) this.clock.clearTimeout(timer);
        resolve();
      };
      c.onExit(finish);
      c.onError(finish);
      try {
        c.write(JSON.stringify({ type: "quit" }) + "\n");
        c.end();
      } catch {
        /* already gone */
      }
      timer = this.clock.setTimeout(() => {
        try {
          c.kill();
        } catch {
          /* already gone */
        }
        finish();
      }, this.quitMs);
    });
  }

  // ---- inside ----

  private setStatus(state: HostState, text: string): void {
    this.last = { state, text };
    this.o.onStatus(this.last);
  }

  private clearTimers(): void {
    if (this.watch !== null) this.clock.clearTimeout(this.watch);
    if (this.retry !== null) this.clock.clearTimeout(this.retry);
    this.watch = null;
    this.retry = null;
  }

  private teardown(): void {
    this.gen++;
    this.clearTimers();
    const c = this.child;
    this.child = null;
    this.lastState = null;
    if (c) {
      try {
        c.kill();
      } catch {
        /* already gone */
      }
    }
  }

  private begin(): void {
    const gen = ++this.gen;
    this.phase = "hello";
    this.setStatus("starting", "Starting Code Arena");
    this.o.getVersion(this.o.cli).then(
      (version) => {
        if (gen === this.gen) this.launch(gen, version);
      },
      (e: unknown) => {
        if (gen !== this.gen) return;
        this.phase = "idle";
        this.setStatus("nocli", `Cannot run ${this.o.cli}: ${redact(String((e as Error)?.message ?? e))}`);
      },
    );
  }

  private launch(gen: number, version: string): void {
    const alive = (): boolean => gen === this.gen;
    let c: Child;
    try {
      c = this.o.spawn(this.o.cli, ["ide", "--stdio", "--client", "vscode"], this.o.cwd);
    } catch (e) {
      this.drop(`could not start: ${String((e as Error)?.message ?? e)}`);
      return;
    }
    this.child = c;
    this.lastSeen = this.clock.now();
    const split = new LineSplitter();
    c.onStdout((s) => {
      if (!alive()) return;
      this.lastSeen = this.clock.now();
      for (const line of split.push(s)) {
        if (!alive()) return;
        this.onDriverLine(line);
      }
      if (split.overflow && alive()) this.drop("a line from Code Arena was too long");
    });
    const errSplit = new LineSplitter(64 * 1024);
    c.onStderr((s) => {
      if (!alive() || !this.o.logDriverOutput?.()) return;
      for (const l of errSplit.push(s)) this.o.log(redact(l));
      if (errSplit.overflow) {
        errSplit.overflow = false;
        this.o.log("(a line of driver output was too long and was skipped)");
      }
    });
    c.onExit((code) => {
      if (alive()) this.drop(`the process ended (exit ${code})`);
    });
    c.onError((e) => {
      if (alive()) this.drop(`the process failed: ${e.message}`);
    });
    try {
      c.write(helloLine(version, this.o.mcp?.() === true) + "\n");
    } catch (e) {
      this.drop(`could not write to the process: ${String((e as Error)?.message ?? e)}`);
      return;
    }
    this.armWatch(gen);
  }

  private armWatch(gen: number): void {
    this.watch = this.clock.setTimeout(() => {
      if (gen !== this.gen) return;
      if (this.clock.now() - this.lastSeen >= this.silenceMs) this.drop("no sign of life for 15 seconds");
      else this.armWatch(gen);
    }, this.checkMs);
  }

  private onDriverLine(line: string): void {
    // A refusal counts in any phase: the driver writes its own hello first, then refuses and exits.
    if (this.phase !== "refused" && isRefusedLine(line)) {
      let text = "Code Arena refused this connection.";
      try {
        const e = (JSON.parse(line) as { error?: unknown }).error;
        if (typeof e === "string" && e !== "") text = e;
      } catch {
        /* keep the plain words */
      }
      this.teardown();
      this.phase = "refused";
      this.setStatus("refused", text);
      return;
    }
    if (this.phase === "hello") {
      let v: { type?: unknown } | null = null;
      try {
        v = JSON.parse(line);
      } catch {
        /* handled below */
      }
      if (v && v.type === "remote_hello") {
        this.phase = "ready";
        this.attempt = 0;
        this.setStatus("ready", "");
      } else {
        this.drop("unexpected first line from the process");
      }
      return;
    }
    if (this.phase !== "ready") return;
    if (isAliveLine(line)) return;
    if (isMcpLine(line)) {
      this.o.onMcpLine?.(line);
      return;
    }
    if (isStateLine(line)) this.lastState = line;
    else if (this.o.onDiffContent && isDiffContentLine(line)) {
      try {
        const m = JSON.parse(line) as unknown;
        if (typeof m === "object" && m !== null && !Array.isArray(m)) this.o.onDiffContent(m as Record<string, unknown>);
      } catch {
        /* the page still gets the line */
      }
    }
    this.o.onLine(line);
  }

  private drop(why: string): void {
    this.teardown();
    const wait = backoffMs(this.attempt++);
    this.phase = "idle";
    this.o.log(`connection lost: ${why}; restarting in ${wait / 1000} s`);
    this.setStatus("dropped", `Connection to Code Arena lost (${why}). Restarting in ${wait / 1000} s.`);
    const gen = this.gen;
    this.retry = this.clock.setTimeout(() => {
      this.retry = null;
      if (gen === this.gen && this.phase === "idle") this.begin();
    }, wait);
  }
}
