// Framing and small checks for the one-JSON-line-each-way protocol. No Node, no VS Code.

export const PROTOCOL = 2;
export const MAX_OUT_LINE = 1024 * 1024;
export const MAX_IN_LINE = 64 * 1024 * 1024;

export const CAN = ["context", "diff", "open"];
export const MAX_SELECTION_BYTES = 8 * 1024;
export const MAX_LIST = 50;
export const MAX_DIAGNOSTICS = 50;
export const MAX_DIAG_MESSAGE = 300;
export const MAX_DOC_BYTES = 2 * 1024 * 1024;

/**
 * What the extension says of the program. `dropped` is transient (it will be started again by itself); `silent` and
 * `crashed` are final until the user restarts; `nocli` and `refused` are never retried.
 */
export type HostState = "starting" | "ready" | "dropped" | "refused" | "nofolder" | "nocli" | "silent" | "crashed";

export function helloLine(version: string, mcp = false): string {
  return JSON.stringify({ type: "remote_hello", protocol: PROTOCOL, version, client: "vscode", can: mcp ? [...CAN, "mcp"] : CAN });
}

/**
 * The version `<cli> --version` says: the last word of its `code-arena VERSION` line (a program from 2.1.0 on says
 * on a second line how it was installed, which must not be taken for it), else of the last non-empty line; null when it
 * does not look like a version.
 */
export function parseVersion(out: string): string | null {
  const lines = out.split(/\r?\n/).map((l) => l.trim()).filter((l) => l !== "");
  const of = (line: string | undefined): string | null => {
    if (!line) return null;
    const words = line.split(/\s+/);
    const w = words[words.length - 1];
    return /^v?\d[0-9A-Za-z.+_-]*$/.test(w) ? w.replace(/^v/, "") : null;
  };
  const named = lines.find((l) => /^code-arena\s+v?\d/i.test(l));
  return of(named) ?? of(lines[lines.length - 1]);
}

// The driver prefixes lines addressed to a face: {"to_face":N,"type":...}. So the type is looked for in the first
// 64 characters only (like the driver's own begins_as), after an optional to_face member; never in a payload.
const HEAD = 64;
const typeRe = (t: string): RegExp => new RegExp(`^\\{\\s*(?:"to_face"\\s*:\\s*\\d{1,9}\\s*,\\s*)?"type"\\s*:\\s*"${t}"`);
const STATE_RE = typeRe("state");
const ALIVE_RE = typeRe("alive");
const REFUSED_RE = typeRe("remote_refused");
const DIFF_CONTENT_RE = typeRe("diff_content");
const MCP_RE = new RegExp(`^\\{\\s*(?:"to_face"\\s*:\\s*\\d{1,9}\\s*,\\s*)?"type"\\s*:\\s*"editor_mcp(?:_resolve)?"`);
/** A line of the two `editor_mcp*` kinds (the one for `editor_mcp_resolve` carries the key, so it never goes to the page). */
export const isMcpType = (t: string): boolean => t === "editor_mcp" || t === "editor_mcp_resolve";
export const isMcpLine = (l: string): boolean => {
  if (MCP_RE.test(l.slice(0, HEAD))) return true;
  // Any order of members: a line that names one of the two kinds by `type` is one, whatever comes first.
  if (!/"editor_mcp/.test(l)) return false;
  try {
    const m: unknown = JSON.parse(l);
    return typeof m === "object" && m !== null && typeof (m as { type?: unknown }).type === "string" && /^editor_mcp(_resolve)?$/.test((m as { type: string }).type);
  } catch {
    return false;
  }
};
const ERROR_RE = typeRe("error");
export const isErrorLine = (l: string): boolean => ERROR_RE.test(l.slice(0, HEAD));
export const isStateLine = (l: string): boolean => STATE_RE.test(l.slice(0, HEAD));
export const isAliveLine = (l: string): boolean => ALIVE_RE.test(l.slice(0, HEAD));
export const isDiffContentLine = (l: string): boolean => DIFF_CONTENT_RE.test(l.slice(0, HEAD));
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

/** `s` cut to at most `max` bytes of UTF-8 at a character boundary. */
export function capUtf8(s: string, max: number): { text: string; truncated: boolean } {
  if (s.length * 3 <= max || Buffer.byteLength(s, "utf8") <= max) return { text: s, truncated: false };
  let bytes = 0;
  let end = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0) as number;
    const n = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    if (bytes + n > max) break;
    bytes += n;
    end += ch.length;
  }
  return { text: s.slice(0, end), truncated: true };
}

const isAbs = (p: string): boolean => p.startsWith("/") || /^[A-Za-z]:\//.test(p);

/**
 * `file` relative to `folder`, with `/` separators; null when it is not inside the folder. Both may use `\\` (Windows);
 * a drive letter compares without case.
 */
export function relPath(folder: string, file: string): string | null {
  const f = folder.replace(/\\/g, "/").replace(/\/+$/, "");
  const p = file.replace(/\\/g, "/");
  const win = /^[A-Za-z]:(\/|$)/.test(f);
  const head = f + "/";
  if (p.length <= head.length) return null;
  const same = win ? p.slice(0, head.length).toLowerCase() === head.toLowerCase() : p.startsWith(head);
  if (!same) return null;
  const rest = p.slice(head.length);
  return safeRel(rest);
}

/** A relative path with `/` separators and no `.`/`..`/empty parts; null when `p` is not one (absolute and `..` refused). */
export function safeRel(p: unknown): string | null {
  if (typeof p !== "string" || p === "" || p.length > 1024 || p.includes("\0")) return null;
  const q = p.replace(/\\/g, "/");
  if (isAbs(q)) return null;
  const parts = q.split("/");
  if (parts.some((x) => x === "" || x === "." || x === "..")) return null;
  return parts.join("/");
}

/** A page's path: relative as it is, or absolute and inside `folder` (made relative); null otherwise. */
export function pagePath(folder: string, p: unknown): string | null {
  if (typeof p !== "string") return null;
  const q = p.replace(/\\/g, "/");
  return isAbs(q) ? relPath(folder, q) : safeRel(q);
}

/** Lines this large are not parsed here (a `state` with a very long thread is the page's to read). */
export const MAX_PARSE = 16 * 1024 * 1024;
let read: { line: string; m: Record<string, unknown> | null } | null = null;

/** A driver line's message, parsed once for all who read the same line one after another; null when it is none, or too large. */
export function parsedLine(line: string): Record<string, unknown> | null {
  if (read?.line === line) return read.m;
  let m: Record<string, unknown> | null = null;
  if (line.length <= MAX_PARSE) {
    try {
      const v: unknown = JSON.parse(line);
      if (typeof v === "object" && v !== null && !Array.isArray(v)) m = v as Record<string, unknown>;
    } catch {
      /* not JSON */
    }
  }
  read = { line, m };
  return m;
}

/** All have read the line: it is kept no longer. */
export function lineRead(): void {
  read = null;
}

/** A changed file: its path as the driver says it (from the repository's top), and from the open folder (null: outside it). */
export interface ChangePath {
  sent: string;
  file: string | null;
}

/**
 * A change's path. The driver names it from the repository's top; `prefix` is the way from there to the folder that is
 * open (`pkg/`, or empty when they are the same). An absolute path is taken when it is inside the folder.
 */
export function changePath(folder: string, prefix: string, p: unknown): ChangePath | null {
  if (typeof p !== "string") return null;
  const q = p.replace(/\\/g, "/");
  if (isAbs(q)) {
    const file = relPath(folder, q);
    return file === null ? null : { sent: prefix + file, file };
  }
  const sent = safeRel(q);
  if (sent === null) return null;
  return { sent, file: sent.startsWith(prefix) ? safeRel(sent.slice(prefix.length)) : null };
}

/** The driver's `change_prefix`: empty, or a relative path with a slash at its end; null when it is neither. */
export function changePrefix(v: unknown): string | null {
  if (v === "") return "";
  if (typeof v !== "string" || !v.endsWith("/")) return null;
  const p = safeRel(v.slice(0, -1));
  return p === null ? null : `${p}/`;
}

/** The same by the driver's own rule, for a program that does not say it: the top is the nearest folder upward with `.git`. */
export function prefixByGit(folder: string, exists: (path: string) => boolean): string {
  const parts = folder.replace(/\\/g, "/").replace(/\/+$/, "").split("/");
  for (let n = parts.length; n >= 1; n--) {
    if (exists(`${parts.slice(0, n).join("/")}/.git`)) return parts.slice(n).map((x) => `${x}/`).join("");
  }
  return "";
}

/** The whole path of a change's file, one outside the open folder too; null when the folder is not where the prefix says (it was opened by a link). */
export function changeFile(folder: string, prefix: string, c: ChangePath): string | null {
  const f = folder.replace(/\\/g, "/").replace(/\/+$/, "");
  if (c.file !== null) return `${f}/${c.file}`;
  const below = `/${prefix.replace(/\/$/, "")}`;
  const same = /^[A-Za-z]:/.test(f) ? f.toLowerCase().endsWith(below.toLowerCase()) : f.endsWith(below);
  return prefix !== "" && same ? `${f.slice(0, -below.length)}/${c.sent}` : null;
}

/** Text of a file, a tool or a model as one line of ours: no control characters, at most `max` characters. */
export function plainLine(s: string, max: number): string {
  const t = s.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, " ").replace(/ {2,}/g, " ").trim();
  return t.length > max ? `${t.slice(0, max - 1)}…` : t;
}

/** Whether a line from the page is its `{"type":"hello"}` (short lines only are parsed). */
export function isHelloLine(line: unknown): boolean {
  if (typeof line !== "string" || line.length > 200) return false;
  try {
    return (JSON.parse(line) as { type?: unknown } | null)?.type === "hello";
  } catch {
    return false;
  }
}
