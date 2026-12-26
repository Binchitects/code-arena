// Pictures attached to a message in the page's box: pasted, dropped or chosen. Each is sent to the session as soon as it
// is added (`attach{key, name, data, mime}`, `data` in base64), which answers `attach_progress{key, pct}` and then
// `attached_file{key, id, ...}` or `{key, error}` (crates/ca-cli/src/ide_attach.rs); the message then names them
// (`send{attachments: [id]}`). Here is what the chips hold and say; `attach-view.tsx` reads the files and draws them. No
// imports: a test reads it.

/** The most files one message carries (the session's own limit). */
export const MOST_FILES = 10;

/** What is sent when only pictures are, in the native window's words. */
export const PICTURES_ALONE = "Look at these files.";

/** The most bytes of a picture sent: a line of the page to its session is at most 1 MiB (the server's and the editor's
 * limit), and base64 makes four letters of three bytes. A larger picture is made smaller first. */
export const MOST_SENT = 740 * 1024;

/** The kinds of picture taken: those the session's own small copies are made from. */
export const ACCEPT = "image/png,image/jpeg,image/gif,image/webp,image/bmp";

/** What the session says of attaching (`state.attach`, `attach_limits`). */
export type Limits = { arena: boolean; pictures: boolean; most: number };
export const NO_LIMITS: Limits = { arena: false, pictures: false, most: 0 };

export function limitsOf(v: unknown): Limits {
  const o = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
  return { arena: o.arena === true, pictures: o.pictures === true, most: typeof o.most_bytes === "number" && o.most_bytes > 0 ? o.most_bytes : 0 };
}

/** The limits after an `attach_limits` message: what it leaves out stays as it was. */
export function limitsAfter(was: Limits, m: Record<string, unknown>): Limits {
  return { ...limitsOf(m), pictures: "pictures" in m ? m.pictures === true : was.pictures };
}

/** Whether pictures may be attached. */
export const offered = (l: Limits): boolean => l.arena || l.pictures;

/** A picture that goes, or went, with a message. */
export type Attachment = { id: string; name: string; size: number; kind: string; thumb: string };

/** A message's attachments, as the session says them. */
export function attachmentsOf(v: unknown): Attachment[] | undefined {
  if (!Array.isArray(v)) return undefined;
  const all = v.flatMap((a): Attachment[] => {
    if (!a || typeof a !== "object") return [];
    const s = (k: string) => (typeof a[k] === "string" ? (a[k] as string) : "");
    // A small copy is drawn only when it is in the message itself: nothing is fetched.
    return [{ id: s("id"), name: s("name") || "file", size: typeof a.size === "number" ? a.size : 0, kind: s("kind"), thumb: /^data:image\//.test(s("thumb")) ? s("thumb") : "" }];
  });
  return all.length ? all : undefined;
}

/** The files of a question put back in the box, for its words to be changed: the session has them still. */
export function uploadsOf(files: Attachment[], key: () => string): Upload[] {
  return files.flatMap((f) => (f.id ? [{ key: key(), name: f.name, size: f.size, thumb: f.thumb, pct: 100, id: f.id, kind: f.kind }] : []));
}

/** A picture over the box, on its way with the next message. */
export type Upload = {
  key: string;
  name: string;
  size: number;
  /** A small copy made here, as a data URL. */
  thumb: string;
  /** It was made smaller to be sent. */
  smaller?: boolean;
  pct: number;
  /** The session has it. */
  id?: string;
  /** Its kind, of one that went with a question before ("image"). */
  kind?: string;
  error?: string;
};

export const busy = (u: Upload): boolean => u.id === undefined && u.error === undefined;

/** A size as the chips say it: "512 B", "2.4 KB", "20 MB". */
export function sizeText(n: number): string {
  const short = (v: number, unit: string) => `${v.toFixed(1).replace(/\.0$/, "")} ${unit}`;
  if (n >= 1024 * 1024) return short(n / (1024 * 1024), "MB");
  return n >= 1024 ? short(n / 1024, "KB") : `${n} B`;
}

/** What a chip says under its name. */
export function lineOf(u: Upload): string {
  if (u.error !== undefined) return u.error;
  if (u.id === undefined) return `Uploading ${u.pct}%`;
  return `${sizeText(u.size)}${u.smaller ? ", made smaller" : ""}`;
}

/** The uploads after a message of the session about one of them; the same array when it is about none of these. */
export function uploadsAfter(all: Upload[], m: Record<string, unknown>): Upload[] {
  const i = all.findIndex((u) => u.key === m.key && busy(u));
  if (i < 0) return all;
  const u = all[i]!;
  let now: Upload;
  if (m.type === "attach_progress") now = { ...u, pct: Math.min(99, Math.max(0, typeof m.pct === "number" ? Math.round(m.pct) : 0)) };
  else if (m.type !== "attached_file") return all;
  else if (typeof m.error === "string") now = { ...u, error: m.error };
  else if (typeof m.id === "string" && m.id) now = { ...u, pct: 100, id: m.id };
  else now = { ...u, error: "It could not be attached." };
  return all.map((x, n) => (n === i ? now : x));
}

/** The uploads after the session was lost: what was on its way does not arrive, and a session started anew (`fresh`)
 * holds none of those it had. */
export function uploadsLost(all: Upload[], fresh: boolean): Upload[] {
  return all.map((u) => (busy(u) || (fresh && u.error === undefined) ? { ...u, id: undefined, error: "The connection was lost: add it again." } : u));
}

/** A message with the pictures the session has: named by it, and given words when it has none. */
export function withPictures(text: string, all: Upload[], key: string): Record<string, unknown> {
  const ids = all.flatMap((u) => {
    if (u.id === undefined) return [];
    // One of a question before is named whole: a session started since has not its bytes, and can say which it was.
    return [u.kind === undefined ? u.id : { id: u.id, name: u.name, size: u.size, kind: u.kind }];
  });
  return ids.length ? { type: "send", text: text || PICTURES_ALONE, attachments: ids, key } : { type: "send", text };
}

/** The sizes a picture of `w` by `h` is tried at until it is small enough: its own, no longer than 2048 pixels a side,
 * then each time by a quarter less. */
export function sizes(w: number, h: number): [number, number][] {
  const first = Math.min(1, 2048 / Math.max(w, h, 1));
  return Array.from({ length: 10 }, (_, i) => first * 0.75 ** i).map((k) => [Math.max(1, Math.round(w * k)), Math.max(1, Math.round(h * k))]);
}

/** Bytes in base64, a piece at a time (a call takes only so many arguments; a piece is of whole threes). */
export function base64(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i += 0x6000) out += btoa(String.fromCharCode(...bytes.subarray(i, i + 0x6000)));
  return out;
}

/** What is said of a model while pictures wait for it: that it takes none, or that its list says so and they are sent to
 * find out. Nothing of one that sees them, or of which nothing is said. */
export function sightOf(m: { id: string; vision?: boolean; vision_unsaid?: boolean; vision_listed?: boolean } | undefined): string {
  if (!m || m.vision !== false) return "";
  if (!m.vision_unsaid) return `${m.id} cannot see images: it gets their names only.`;
  return m.vision_listed === false ? `${m.id}'s list says it does not see images. They are sent to find out.` : "";
}
