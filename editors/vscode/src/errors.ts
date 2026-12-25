// Turns what the system says when a program cannot run into plain words. The UI never shows a raw message or a stack.
import { redact } from "./protocol";

export interface Failure {
  /** `missing`: the program is not there, not runnable, or not Code Arena: retrying will not help. */
  kind: "missing" | "other";
  text: string;
}

const MAX = 200;

/** First line only, keys masked, cut short. */
export function oneLine(s: string): string {
  const first = redact(s).split(/\r?\n/).find((l) => l.trim() !== "") ?? "";
  const t = first.trim();
  return t.length > MAX ? t.slice(0, MAX - 1) + "…" : t;
}

/** `inside`: the program is the one in the extension's package, which the person can neither make executable nor exchange. */
export function describeFailure(e: unknown, cli: string, inside = false): Failure {
  const err = (e ?? {}) as { code?: unknown; message?: unknown; killed?: unknown; signal?: unknown; errno?: unknown };
  const code = typeof err.code === "string" || typeof err.code === "number" ? String(err.code) : "";
  const msg = typeof err.message === "string" ? err.message : typeof e === "string" ? e : "";
  const name = cli === "" ? "The Code Arena program" : `The program at ${cli}`;
  if (code === "ENOENT") return { kind: "missing", text: `${name} was not found.` };
  if (code === "EACCES" || code === "EPERM") {
    const way = inside
      ? "It is the one inside the extension, whose folder may not let a program start (a home mounted noexec, or a rule of this computer). Install Code Arena elsewhere on this machine and choose that program."
      : "Make it executable, or choose another program.";
    return { kind: "missing", text: `${name} is not allowed to run (permission denied). ${way}` };
  }
  if (code === "ENOEXEC" || code === "EBADARCH" || code === "EFTYPE" || code === "193" || /exec format error|bad CPU type|not a valid Win32|not compatible with the version of Windows/i.test(msg)) {
    const way = inside ? " It came with this package of the extension, which is another system's: install the extension's package for this system." : "";
    return { kind: "missing", text: `${name} is not made for this system (wrong platform).${way}` };
  }
  if (code === "ETIMEDOUT" || err.killed === true || err.signal === "SIGTERM") {
    return { kind: "missing", text: `${name} did not answer \`--version\` in time.` };
  }
  if (/did not print a version/.test(msg)) return { kind: "missing", text: `${name} did not report a version, so it is probably not Code Arena.` };
  const why = oneLine(msg);
  return { kind: "other", text: why ? `${name} could not be run: ${why}` : `${name} could not be run.` };
}
