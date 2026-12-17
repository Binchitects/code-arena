// Framing and small checks for the one-JSON-line-each-way protocol. No Node, no VS Code.

export const PROTOCOL = 2;
export const MAX_OUT_LINE = 1024 * 1024;
export const MAX_IN_LINE = 64 * 1024 * 1024;

export type HostState = "starting" | "ready" | "dropped" | "refused" | "nofolder" | "nocli";

export function helloLine(version: string): string {
  return JSON.stringify({ type: "remote_hello", protocol: PROTOCOL, version, client: "vscode", can: [] });
}

/** Last word of the last non-empty line of `<cli> --version`; null when it does not look like a version. */
export function parseVersion(out: string): string | null {
  const lines = out.split(/\r?\n/).map((l) => l.trim()).filter((l) => l !== "");
  const last = lines[lines.length - 1];
  if (!last) return null;
  const words = last.split(/\s+/);
  const w = words[words.length - 1];
  return /^v?\d[0-9A-Za-z.+_-]*$/.test(w) ? w.replace(/^v/, "") : null;
}

// The driver prefixes lines addressed to a face: {"to_face":N,"type":...}. So the type is looked for in the first
// 64 characters only (like the driver's own begins_as), after an optional to_face member; never in a payload.
const HEAD = 64;
const typeRe = (t: string): RegExp => new RegExp(`^\\{\\s*(?:"to_face"\\s*:\\s*\\d{1,9}\\s*,\\s*)?"type"\\s*:\\s*"${t}"`);
const STATE_RE = typeRe("state");
const ALIVE_RE = typeRe("alive");
const REFUSED_RE = typeRe("remote_refused");
export const isStateLine = (l: string): boolean => STATE_RE.test(l.slice(0, HEAD));
export const isAliveLine = (l: string): boolean => ALIVE_RE.test(l.slice(0, HEAD));
export const isRefusedLine = (l: string): boolean => REFUSED_RE.test(l.slice(0, HEAD));

/**
 * Splits a stream of text into lines. A partial line waits for its newline as an array of pieces (joined once, when
 * the line ends); only the new chunk is scanned. The cap is in bytes of UTF-8 and counts the line without its newline.
 */
export class LineSplitter {
  private pieces: string[] = [];
  private bytes = 0;
  overflow = false;
  constructor(private readonly max = MAX_IN_LINE) {}
  push(chunk: string): string[] {
    const out: string[] = [];
    let start = 0;
    for (;;) {
      const i = chunk.indexOf("\n", start);
      const part = i < 0 ? chunk.slice(start) : chunk.slice(start, i);
      this.bytes += Buffer.byteLength(part, "utf8");
      if (this.bytes > this.max) {
        this.overflow = true;
        this.pieces = [];
        this.bytes = 0;
        return out;
      }
      if (i < 0) {
        if (part !== "") this.pieces.push(part);
        return out;
      }
      this.pieces.push(part);
      let line = this.pieces.length === 1 ? this.pieces[0] : this.pieces.join("");
      this.pieces = [];
      this.bytes = 0;
      if (line.endsWith("\r")) line = line.slice(0, -1);
      if (line !== "") out.push(line);
      start = i + 1;
    }
  }
}

/** Why a line from the page may not be written to the driver; null when it may. */
export function checkOutgoing(line: unknown): string | null {
  if (typeof line !== "string") return "not text";
  if (line.length > MAX_OUT_LINE) return "line over 1 MiB";
  if (line.includes("\n") || line.includes("\r")) return "line has a line break";
  let v: unknown;
  try {
    v = JSON.parse(line);
  } catch {
    return "not JSON";
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return "not an object";
  if (typeof (v as { type?: unknown }).type !== "string") return "type is not text";
  return null;
}

/** Masks values of key-like fields so a log line never carries a secret. */
export function redact(s: string): string {
  return s
    .replace(/("(?:[A-Za-z_]*(?:key|token|secret|password|authorization)[A-Za-z_]*)"\s*:\s*")[^"]*/gi, "$1***")
    .replace(/\b(sk|pk|key|tok)-[A-Za-z0-9_-]{8,}/g, "$1-***")
    .replace(/(Bearer\s+)[A-Za-z0-9._~+/=-]{8,}/gi, "$1***");
}
