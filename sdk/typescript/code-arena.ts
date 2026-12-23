/**
 * Runs Code Arena from a TypeScript (or JavaScript) program and reads what it does as typed events.
 *
 * One file, Node alone, Node 22.18 or later as it is (or any Node from 20 on, compiled): copy it into your project. It
 * starts the `code-arena` program that is installed on this machine (`-p` with `--output stream-json`); the lines it
 * reads are described in docs/stream-json.md, and how to use it in sdk/README.md.
 *
 *     import { start } from "./code-arena.ts";
 *
 *     const run = start("Say what this project is", { folder: "/work/shop" });
 *     for await (const event of run) {
 *       if (event.type === "text") process.stdout.write(event.text);
 *     }
 *     const end = await run.end();
 *     console.log(end.exitReason, end.session);
 */
import { spawn, type ChildProcess } from "node:child_process";
import { accessSync, constants, statSync } from "node:fs";
import { delimiter, isAbsolute, join, resolve } from "node:path";

/** The number of the format this file reads. A program that writes a higher one is not read by guesswork. */
export const FORMAT = 1;

/** The environment variable that names the program, where no path is given. */
export const PROGRAM_VARIABLE = "CODE_ARENA_PROGRAM";

/** How much of the standard error is kept, for the words of an error. */
const MOST_STDERR = 64 * 1024;

/** The signals that ask a program to stop or end it, by number: HUP, INT, KILL and TERM. Another one is a crash. */
const STOPS: Record<string, number> = { SIGHUP: 1, SIGINT: 2, SIGKILL: 9, SIGTERM: 15 };

/** How Windows ends a program at Ctrl+C or Ctrl+Break before it listens for them. */
const WINDOWS_STOPPED = 0xc000013a;

/** The longest a timer waits: one that is given more fires at once. */
const LONGEST = 2 ** 31 - 1;

/** How long, in milliseconds, the last lines are waited for once the program itself has ended. */
const AFTER_END = 2000;

/** What this file throws: `code` is `not_found`, `unknown_format`, `not_started` or `busy`. */
export class CodeArenaError extends Error {
  readonly code: "not_found" | "unknown_format" | "not_started" | "busy";
  constructor(code: CodeArenaError["code"], message: string) {
    super(message);
    this.name = "CodeArenaError";
    this.code = code;
  }
}

/** The session began. A program from before the format had a number gives none. */
export interface Start {
  type: "start";
  format?: number;
  session: string;
  model: string;
  edition: string;
}
/** A piece of the model's words. */
export interface Text {
  type: "text";
  text: string;
}
/** A piece of the model's thinking. */
export interface Thinking {
  type: "thinking";
  text: string;
}
/** Something Code Arena says of the run, for a person. */
export interface Notice {
  type: "notice";
  text: string;
}
/** A tool call begins. */
export interface ToolStart {
  type: "tool_start";
  id: string;
  name: string;
  subject: string;
}
/** A tool call ended. `output` is the first 2,000 characters of what it gave, `ms` how long it ran. */
export interface ToolEnd {
  type: "tool_end";
  id: string;
  name: string;
  subject: string;
  isError: boolean;
  output: string;
  ms: number;
}
/** The model's answer to one request is complete. */
export interface StepEnd {
  type: "step_end";
}
export type Event = Start | Text | Thinking | Notice | ToolStart | ToolEnd | StepEnd;

/** A call that was not run because a person must allow it. Give it to `allowOnce` to let it run, once. */
export interface Waiting {
  tool: string;
  subject: string;
  title: string;
}

/** The program's reasons, and `stopped` where it was stopped before it said one. A later version may have others. */
export type ExitReason =
  | "completed" | "error" | "needs_decision" | "max_turns" | "max_seconds" | "max_cost" | "unfinished" | "blocked"
  | "unsaved" | "stopped" | (string & {});

/** How a run ended. */
export interface End {
  exitReason: ExitReason;
  /** The answer, or the words of the error. */
  result: string;
  /** The exit code; null where a signal ended it before it could say so. */
  code: number | null;
  session: string | null;
  model: string | null;
  needsDecision: Waiting[];
  unfinished: string | null;
  usage: { input_tokens?: number; cached_tokens?: number; output_tokens?: number };
  durationMs: number | null;
  steps: number | null;
  toolCalls: number | null;
  cost: number | null;
  currency: string | null;
  /** The result line as it came, with what this file does not know (null: there was none). */
  raw: Record<string, unknown> | null;
}

export interface Options {
  /** The program's path; else the one CODE_ARENA_PROGRAM names, else `code-arena` on PATH. */
  program?: string;
  /** Added to this process's environment. */
  env?: Record<string, string>;
  /** Where it works. */
  folder?: string;
  addDirs?: string[];
  /** `ask` when it is not said: what would ask is then not run, and `End.needsDecision` lists it. */
  mode?: "plan" | "ask" | "auto-edit" | "yolo";
  model?: string;
  thinking?: string;
  /** A session's id: the run goes on in it, or with `fork` in a copy of it. */
  resume?: string;
  fork?: boolean;
  goal?: string;
  allowOnce?: Waiting | string;
  onlyTools?: string[];
  /** Limits that end the run; there is none when none is given. */
  maxTurns?: number;
  maxSeconds?: number;
  maxCost?: number | string;
  /** Aborted, it stops the run. */
  signal?: AbortSignal;
}

function isFile(path: string): boolean {
  try {
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

function runs(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return isFile(path);
  } catch {
    return false;
  }
}

/**
 * The program's path: the one given, else the one CODE_ARENA_PROGRAM names, else `code-arena` on PATH.
 *
 * It is a path to a file and never a command line. A folder of PATH that is not absolute is passed over, so that a
 * file in the folder you happen to be in is not started.
 */
export function findProgram(program?: string, env: Record<string, string | undefined> = process.env): string {
  const windows = process.platform === "win32";
  const named = program ?? (env[PROGRAM_VARIABLE] || undefined);
  if (named !== undefined) {
    if (windows && /\.(bat|cmd)[ .]*$/i.test(named)) {
      throw new CodeArenaError("not_found", `${named} is a batch file, which a shell would run: name code-arena.exe itself`);
    }
    if (!isFile(named)) throw new CodeArenaError("not_found", `there is no program at ${named}`);
    return resolve(named);
  }
  // Windows writes the name as it likes (Path), and a copy of the environment is no longer blind to that.
  const key = windows ? Object.keys(env).find((k) => k.toUpperCase() === "PATH") : "PATH";
  for (const folder of ((key && env[key]) || "").split(delimiter)) {
    const path = join(folder, windows ? "code-arena.exe" : "code-arena");
    if (isAbsolute(folder) && runs(path)) return path;
  }
  throw new CodeArenaError(
    "not_found",
    `code-arena is not on PATH: install it, or name it in ${PROGRAM_VARIABLE} or with the option program`,
  );
}

/** The program's arguments. A value stands in one argument with its name, so that none is read as another option. */
function argumentsOf(o: Options): string[] {
  const args = ["-p", "-", "--output=stream-json"];
  const add = (name: string, value: string | number | undefined) => {
    if (value !== undefined) args.push(`--${name}=${value}`);
  };
  add("cd", o.folder);
  // One folder given alone is that folder, and not one for each of its letters.
  for (const d of [o.addDirs ?? []].flat()) add("add-dir", d);
  add("mode", o.mode);
  add("model", o.model);
  add("thinking", o.thinking);
  add("resume", o.resume);
  if (o.fork) args.push("--fork-session");
  add("goal", o.goal);
  const once = o.allowOnce;
  add("allow-once", once === undefined || typeof once === "string" ? once : `${once.tool} ${once.subject}`);
  add("only-tools", o.onlyTools?.join(","));
  add("max-turns", o.maxTurns);
  add("max-seconds", o.maxSeconds);
  add("max-cost", o.maxCost);
  return args;
}

type Line = Record<string, unknown>;

const words = (v: unknown): string => (typeof v === "string" ? v : "");
const wordsOrNull = (v: unknown): string | null => (typeof v === "string" ? v : null);
const numberOrNull = (v: unknown): number | null => (typeof v === "number" ? v : null);
const isObject = (v: unknown): v is Line => typeof v === "object" && v !== null && !Array.isArray(v);

/** A line as its event, or null for one this file does not know. */
function eventOf(v: Line): Event | null {
  switch (v.type) {
    case "start": {
      const at = { type: "start" as const, session: words(v.session), model: words(v.model), edition: words(v.edition) };
      return typeof v.format === "number" ? { ...at, format: v.format } : at;
    }
    case "text":
    case "thinking":
    case "notice":
      return { type: v.type, text: words(v.text) };
    case "tool_start":
      return { type: "tool_start", id: words(v.id), name: words(v.name), subject: words(v.subject) };
    case "tool_end":
      return {
        type: "tool_end",
        id: words(v.id),
        name: words(v.name),
        subject: words(v.subject),
        isError: v.is_error === true,
        output: words(v.output),
        ms: numberOrNull(v.ms) ?? 0,
      };
    case "step_end":
      return { type: "step_end" };
    default:
      return null;
  }
}

/**
 * A run that was started: go over it with `for await` for its events, then ask for its `end()`.
 *
 * The events are given once. Leaving the loop early does not stop the run: `end()` reads what is left, and `stop()`
 * ends it.
 */
export class Run implements AsyncIterable<Event> {
  readonly #child: ChildProcess;
  /** What was read and not given yet, without a bound: a program that waited for its lines to be read could not hear
   * that it is to stop. */
  readonly #waiting: Event[] = [];
  /** Where the next event is in it. */
  #at = 0;
  #part: string[] = [];
  #wake: Array<() => void> = [];
  #over = false;
  #failed: CodeArenaError | null = null;
  #result: Line | null = null;
  #stderr = "";
  #session: string | null = null;
  #model: string | null = null;
  #asked = false;
  #exit: { code: number | null; signal: string | null } | null = null;
  readonly #ended: Promise<void>;

  /** @internal */
  constructor(child: ChildProcess, prompt: string, signal?: AbortSignal) {
    this.#child = child;
    child.stdout!.setEncoding("utf8").on("data", (part: string) => this.#read(part));
    child.stderr!.setEncoding("utf8").on("data", (part: string) => {
      this.#stderr = (this.#stderr + part).slice(-MOST_STDERR);
    });
    // It ended before it read its prompt: its exit code and its words say why.
    child.stdin!.on("error", () => {});
    child.stdin!.end(prompt, "utf8");
    const stop = () => void this.stop();
    this.#ended = new Promise((done) => {
      let late: ReturnType<typeof setTimeout> | undefined;
      const over = () => {
        clearTimeout(late);
        signal?.removeEventListener("abort", stop);
        this.#over = true;
        this.#tell();
        done();
      };
      child.on("error", (e: Error) => {
        // Also said where a signal could not be sent, which ends nothing.
        if (child.pid !== undefined) return;
        this.#failed ??= new CodeArenaError("not_started", `${child.spawnfile} did not start: ${e.message}`);
        over();
      });
      child.once("exit", (code, signal) => {
        this.#exit = { code, signal };
        // A program of the run's that outlives it may hold its output open: that is not waited for.
        late = setTimeout(() => {
          child.stdout!.destroy();
          child.stderr!.destroy();
          over();
        }, AFTER_END);
      });
      child.once("close", over);
    });
    if (signal?.aborted) stop();
    else signal?.addEventListener("abort", stop, { once: true });
  }

  get pid(): number | undefined {
    return this.#child.pid;
  }

  /** The session's id, once the run said it. */
  get session(): string | null {
    return this.#session;
  }

  /** The end of what the program wrote to its standard error, for a person. */
  get stderr(): string {
    return this.#stderr;
  }

  /** Whether the program has ended. */
  get over(): boolean {
    return this.#exit !== null || this.#over;
  }

  #tell(): void {
    for (const wake of this.#wake.splice(0)) wake();
  }

  /** A piece of the output: its whole lines are read, and what is left waits for the rest of it. */
  #read(piece: string): void {
    // At line feeds alone: the other characters that end a line somewhere may stand in a line's words.
    const lines = piece.split("\n");
    this.#part.push(lines[0]!);
    if (lines.length === 1) return;
    lines[0] = this.#part.join("");
    this.#part = [lines.pop()!];
    for (const line of lines) this.#take(line);
    this.#tell();
  }

  #take(line: string): void {
    // The result is the last line, always.
    if (this.#result) return;
    let v: unknown;
    try {
      v = JSON.parse(line);
    } catch {
      return;
    }
    if (!isObject(v)) return;
    if (v.type === "result") {
      this.#result = v;
      return;
    }
    const event = eventOf(v);
    if (!event) return;
    if (event.type === "start") {
      this.#session = event.session || null;
      this.#model = event.model || null;
      if (event.format !== undefined && event.format > FORMAT) {
        this.#failed ??= new CodeArenaError(
          "unknown_format",
          `this Code Arena writes format ${event.format} and this file reads ${FORMAT}: take the code-arena.ts of its version. The run was stopped`,
        );
        void this.stop();
        return;
      }
    }
    if (!this.#failed) this.#waiting.push(event);
  }

  async #next(): Promise<IteratorResult<Event, undefined>> {
    for (;;) {
      if (this.#failed) throw this.#failed;
      if (this.#at < this.#waiting.length) {
        const value = this.#waiting[this.#at++]!;
        // What was given is let go of now and then, and not at each step: that would move all the rest each time.
        if (this.#at > 1000 || this.#at === this.#waiting.length) {
          this.#waiting.splice(0, this.#at);
          this.#at = 0;
        }
        return { done: false, value };
      }
      if (this.#over || this.#result) return { done: true, value: undefined };
      await new Promise<void>((wake) => this.#wake.push(wake));
    }
  }

  [Symbol.asyncIterator](): AsyncIterator<Event, undefined> {
    // No `return`: leaving a loop ends nothing.
    return { next: () => this.#next() };
  }

  /** Waits for the end of the run and gives how it ended. It may be asked for again. */
  async end(): Promise<End> {
    await this.#ended;
    if (this.#failed) throw this.#failed;
    // A last line without its line feed.
    if (!this.#result) this.#take(this.#part.join(""));
    const r = this.#result;
    const code = this.#exit?.code ?? null;
    if (!r) {
      const { signal = null } = this.#exit ?? {};
      const by = signal === null ? (code ?? 0) - 128 : STOPS[signal];
      const stopped = this.#asked || Object.values(STOPS).includes(by ?? 0) || code === WINDOWS_STOPPED;
      return {
        exitReason: stopped ? "stopped" : "error",
        result: stopped ? "The run was stopped." : this.#stderr.trim() || `code-arena ended with ${code ?? signal}`,
        code,
        session: this.#session,
        model: this.#model,
        needsDecision: [],
        unfinished: null,
        usage: {},
        durationMs: null,
        steps: null,
        toolCalls: null,
        cost: null,
        currency: null,
        raw: null,
      };
    }
    const waiting = Array.isArray(r.needs_decision) ? r.needs_decision.filter(isObject) : [];
    return {
      exitReason: words(r.exit_reason) || (r.is_error === true ? "error" : "completed"),
      result: words(r.result),
      code,
      // A run that a time limit ended says neither in its last line.
      session: wordsOrNull(r.session) ?? this.#session,
      model: wordsOrNull(r.model) ?? this.#model,
      needsDecision: waiting.map((w) => ({ tool: words(w.tool), subject: words(w.subject), title: words(w.title) })),
      unfinished: wordsOrNull(r.unfinished),
      usage: isObject(r.usage) ? (r.usage as End["usage"]) : {},
      durationMs: numberOrNull(r.duration_ms),
      steps: numberOrNull(r.steps),
      toolCalls: numberOrNull(r.tool_calls),
      cost: numberOrNull(r.cost),
      currency: wordsOrNull(r.currency),
      raw: r,
    };
  }

  /**
   * Asks the run to stop, waits until it has, and ends it if it has not after `grace` milliseconds.
   *
   * Asked, it ends the command it runs too. Node has no way to ask on Windows: there the run is ended at once, and a
   * command it was running may go on.
   */
  async stop(grace = 10_000): Promise<void> {
    if (this.over) return;
    this.#asked = true;
    this.#child.kill("SIGTERM");
    const force = setTimeout(() => this.#child.kill("SIGKILL"), Math.min(grace, LONGEST));
    await this.#ended;
    clearTimeout(force);
  }
}

/**
 * Starts a run and gives it at once.
 *
 * The prompt goes through the standard input and every option as an argument of its own: no shell reads either.
 */
export function start(prompt: string, options: Options = {}): Run {
  const env = { ...process.env, ...options.env };
  const child = spawn(findProgram(options.program, env), argumentsOf(options), {
    env,
    shell: false,
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  });
  return new Run(child, prompt, options.signal);
}

/**
 * Runs that follow each other in one session: each goes on where the one before ended. One run at a time: wait for the
 * `end()` of one before the next.
 */
export class Session {
  #id: string | null;
  readonly #options: Options;
  #last: Run | null = null;

  /** `options` hold for each of its runs; `id` is a session to go on with. */
  constructor(options: Options = {}, id: string | null = null) {
    this.#options = options;
    this.#id = id;
  }

  /** The session's id, once its first run said it. Keep it to go on another day. */
  get id(): string | null {
    this.#id = this.#last?.session ?? this.#id;
    return this.#id;
  }

  /** The next run. Options given here hold for it alone. */
  start(prompt: string, options: Options = {}): Run {
    if (this.#last && !this.#last.over) {
      throw new CodeArenaError("busy", "the session's last run has not ended: wait for its end, or stop it");
    }
    const resume = this.id ?? undefined;
    this.#last = start(prompt, { ...this.#options, resume, ...options });
    return this.#last;
  }
}
