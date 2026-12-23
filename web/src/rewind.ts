// Going back to a question, as the page asks for it: what the driver says it would do (`rewind_preview`), in words, and
// the request itself. No page in it.

/** What goes back: the conversation and the files, or one of them. */
export type Back = "both" | "chat" | "code";

export type Preview = {
  key: string;
  /** Whether anything is kept of the question's files. */
  checkpoint: boolean;
  /** The files that would be put back or taken away, and those of them changed since the agent wrote them. */
  files: { path: string; removed: boolean }[];
  changed: string[];
  /** Files whose content is not kept. */
  lost: string[];
};

let next = 0;
/** A key for one preview, so that another page's is not taken for it. */
export function previewKey(): string {
  next += 1;
  return `rewind-${Math.random().toString(36).slice(2)}-${next}`;
}

/** The driver's line, read as far as it can be: an odd field is as if it were not there. */
export function previewOf(m: unknown): Preview {
  const x = (m ?? {}) as Record<string, unknown>;
  const files = (Array.isArray(x.files) ? x.files : []).filter((f) => typeof f?.path === "string");
  return {
    key: typeof x.key === "string" ? x.key : "",
    checkpoint: x.checkpoint === true,
    files: files.map((f) => ({ path: f.path, removed: f.removed === true })),
    changed: files.filter((f) => f.changed === true).map((f) => f.path),
    lost: (Array.isArray(x.lost) ? x.lost : []).filter((p) => typeof p === "string"),
  };
}

/** At most eight names, and how many more there are. */
function names(list: string[]): string {
  return list.slice(0, 8).join(", ") + (list.length > 8 ? ` and ${list.length - 8} more` : "");
}

/** What the card says under its question, a paragraph each; nothing until the driver has answered. */
export function previewLines(p: Preview | undefined): string[] {
  if (!p) return [];
  const lines: string[] = [];
  if (!p.checkpoint) lines.push("The code cannot be put back: its files are not kept.");
  else if (!p.files.length && !p.lost.length) lines.push("No file would change.");
  // One changed since stays as it is, and is said below only: named here too, it would seem to be put back.
  const reached = p.files.filter((f) => !p.changed.includes(f.path));
  const back = reached.filter((f) => !f.removed).map((f) => f.path);
  const removed = reached.filter((f) => f.removed).map((f) => f.path);
  if (back.length) lines.push(`Put back: ${names(back)}.`);
  if (removed.length) lines.push(`Removed (a turn made them): ${names(removed)}.`);
  if (p.lost.length) lines.push(`Not kept (it may hold secrets, or is too big), so not put back: ${names(p.lost)}.`);
  lines.push("What commands changed is not put back.");
  if (p.changed.length) lines.push(`Changed since the agent wrote them, by you or a command, and left as they are: ${names(p.changed)}.`);
  return lines;
}

/** The request. Files changed since are left as they are unless the person said to put them back too. */
export function rewindMessage(q: number | undefined, what: Back, overwrite: boolean): Record<string, unknown> {
  return { type: "rewind", q, what, ...(overwrite && what !== "chat" ? { changed: "overwrite" } : {}) };
}
