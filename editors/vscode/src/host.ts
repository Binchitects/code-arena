// The host core: starts the CLI, does the hello exchange, relays lines, watches for silence, restarts with
// back-off, quits. Everything outside the process is passed in, so it runs without VS Code.
import { describeFailure, oneLine } from "./errors";
import { HostState, LineSplitter, PROTOCOL, checkOutgoing, helloLine, isAliveLine, isDiffContentLine, isMcpLine, isMcpType, isRefusedLine, isStateLine, redact } from "./protocol";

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
  /** With `refused`: the refusal is a version or protocol mismatch, which updating Code Arena on this machine fixes. */
  update?: boolean;
}

export interface HostOptions {
  cli: string;
  /** The program is the one inside the extension's package: what is said when it cannot start names another way out. */
  inside?: boolean;
  cwd: string;
  spawn(cli: string, args: string[], cwd: string): Child;
  /** Asks the CLI its version (`<cli> --version`); rejects when it cannot run. */
  getVersion(cli: string): Promise<string>;
  /** Words when the program's `--version` is older than the extension works with (the program is then not started); else null. */
  checkVersion?(version: string): string | null;
  /** Words for a driver that says another protocol in its hello; the driver's version, when it says one. */
  protocolProblem?(found: { version?: string; protocol: number }): { text: string; update: boolean };
  /** Whether a refusal the program wrote is a mismatch (so it is shown as one that an update fixes). */
  isMismatch?(text: string): boolean;
  /** What to add to a mismatch refusal the program wrote: how to update. */
  updateHint?(): string;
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
  /** Sign of life (any output, the alive line every 5 s) needed while ready. Default 30 s. */
  silenceMs?: number;
  /** Time the program has to say its hello after it starts. Default 15 s. */
  helloMs?: number;
  /** How many times a crash is answered with an automatic restart. Default 3. */
  maxRestarts?: number;
  /** How long a ready connection must last before earlier crashes are forgotten. Default 60 s. */
  stableMs?: number;
  /** Wait before restart number n (0-based). Default: 1 s doubling to 30 s. */
  backoff?: (n: number) => number;
  quitMs?: number;
}

export const realClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (h) => clearTimeout(h),
};

export const backoffMs = (attempt: number): number => Math.min(30000, 1000 * 2 ** Math.min(attempt, 10));

type Phase = "idle" | "hello" | "ready" | "refused" | "failed" | "stopped";

export class HostCore {
  private readonly clock: Clock;
  private readonly checkMs: number;
  private readonly silenceMs: number;
  private readonly quitMs: number;
  private readonly helloMs: number;
  private readonly maxRestarts: number;
  private readonly stableMs: number;
  private silents = 0;
  private startedAt = 0;
  private stable: unknown = null;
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
    this.silenceMs = o.silenceMs ?? 30000;
    this.helloMs = o.helloMs ?? (o.silenceMs ?? 15000);
    this.maxRestarts = o.maxRestarts ?? 3;
    this.stableMs = o.stableMs ?? 60000;
    this.quitMs = o.quitMs ?? 3000;
  }

  /** For tests: how many crashes count against the restart budget. */
  get attemptsForTest(): number {
    return this.attempt;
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
    this.silents = 0;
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

  private setStatus(state: HostState, text: string, update = false): void {
    this.last = update ? { state, text, update: true } : { state, text };
    this.o.onStatus(this.last);
  }

  private clearTimers(): void {
    if (this.watch !== null) this.clock.clearTimeout(this.watch);
    if (this.retry !== null) this.clock.clearTimeout(this.retry);
    if (this.stable !== null) this.clock.clearTimeout(this.stable);
    this.watch = null;
    this.retry = null;
    this.stable = null;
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
        if (gen !== this.gen) return;
        const old = this.o.checkVersion?.(version) ?? null;
        if (old !== null) {
          this.o.log(`refusing to start: ${old}`);
          this.phase = "refused";
          this.setStatus("refused", old, true);
          return;
        }
        this.launch(gen, version);
      },
      (e: unknown) => {
        if (gen !== this.gen) return;
        const f = describeFailure(e, this.o.cli, this.o.inside === true);
        this.o.log(`cannot run ${this.o.cli}: ${redact(String((e as Error)?.message ?? e))}`);
        this.phase = "failed";
        this.setStatus("nocli", f.text);
      },
    );
  }

  private launch(gen: number, version: string): void {
    const alive = (): boolean => gen === this.gen;
    let c: Child;
    try {
      c = this.o.spawn(this.o.cli, ["ide", "--stdio", "--client", "vscode"], this.o.cwd);
    } catch (e) {
      this.spawnFailed(e);
      return;
    }
    this.child = c;
    this.startedAt = this.lastSeen = this.clock.now();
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
      if (alive()) this.spawnFailed(e);
    });
    try {
      c.write(helloLine(version, this.o.mcp?.() === true) + "\n");
    } catch (e) {
      this.drop(`could not write to the process: ${oneLine(String((e as Error)?.message ?? e))}`);
      return;
    }
    this.armWatch(gen);
  }

  private armWatch(gen: number): void {
    this.watch = this.clock.setTimeout(() => {
      if (gen !== this.gen) return;
      const now = this.clock.now();
      if (this.phase === "hello" && now - this.startedAt >= this.helloMs) this.drop(`no hello within ${Math.round(this.helloMs / 1000)} seconds`, "silent");
      else if (this.phase === "ready" && now - this.lastSeen >= this.silenceMs) this.drop(`no sign of life for ${Math.round(this.silenceMs / 1000)} seconds`, "silent");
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
      let update = false;
      if (this.o.isMismatch?.(text) === true) {
        update = true;
        const hint = this.o.updateHint?.();
        if (hint) text = `${text}${/[.!?]$/.test(text) ? "" : "."} ${hint}`;
      }
      this.teardown();
      this.phase = "refused";
      this.setStatus("refused", text, update);
      return;
    }
    if (this.phase === "hello") {
      let v: { type?: unknown } | null = null;
      try {
        v = JSON.parse(line);
      } catch {
        /* handled below */
      }
      const said = v as { type?: unknown; protocol?: unknown; version?: unknown } | null;
      if (said && said.type === "remote_hello" && typeof said.protocol === "number" && said.protocol !== PROTOCOL) {
        // The driver's own hello names its protocol: another one is refused here, in words, before anything is relayed.
        const found = { protocol: said.protocol, version: typeof said.version === "string" ? oneLine(said.version) : undefined };
        const p = this.o.protocolProblem?.(found) ?? { text: `Code Arena speaks editor protocol ${found.protocol}, but this extension speaks ${PROTOCOL}.`, update: false };
        this.teardown();
        this.phase = "refused";
        this.setStatus("refused", p.text, p.update);
        return;
      }
      if (v && v.type === "remote_hello") {
        this.phase = "ready";
        // Earlier crashes are forgotten only after a stable stretch, so a program that says hello and dies cannot loop.
        const gen = this.gen;
        this.stable = this.clock.setTimeout(() => {
          this.stable = null;
          if (gen === this.gen) {
            this.attempt = 0;
            this.silents = 0;
          }
        }, this.stableMs);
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

  /** The process could not be started or failed to run: not found, not allowed, wrong platform end it for good. */
  private spawnFailed(e: unknown): void {
    const f = describeFailure(e, this.o.cli, this.o.inside === true);
    this.o.log(`the process failed: ${redact(String((e as Error)?.message ?? e))}`);
    if (f.kind === "missing") {
      this.teardown();
      this.phase = "failed";
      this.setStatus("nocli", f.text);
    } else this.drop(oneLine(String((e as Error)?.message ?? e)) || "the process failed");
  }

  /**
   * The connection ended. A crash is answered with up to maxRestarts automatic restarts (1 s, 2 s, 4 s); a silent
   * program is killed and started once more. After that the state is final (`crashed` or `silent`) until Restart.
   */
  private drop(why: string, kind: "crash" | "silent" = "crash"): void {
    this.teardown();
    const give = kind === "silent" ? this.silents >= 1 : this.attempt >= this.maxRestarts;
    if (give) {
      this.phase = "failed";
      this.o.log(`giving up: ${why}`);
      this.setStatus(
        kind === "silent" ? "silent" : "crashed",
        kind === "silent"
          ? `Code Arena started but does not answer (${why}).`
          : `Code Arena stopped (${why}) and did not come back after ${this.maxRestarts} restarts.`,
      );
      return;
    }
    if (kind === "silent") this.silents++;
    const wait = (this.o.backoff ?? backoffMs)(kind === "silent" ? 0 : this.attempt++);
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
