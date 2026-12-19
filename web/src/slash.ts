// The box's `/` menu, with no page in it: the driver's `library` reply as a list of entries, where in the box a name is
// being typed, which entries match, how the keys move through them and what choosing one writes. `slash-view.tsx`
// draws it.

/** What the menu offers: one of the chat's own commands, a command of the person's or the project's, or a skill. */
export type Entry = { name: string; description: string; hint: string; kind: "builtin" | "command" | "skill"; source: string };

const text = (v: unknown): string => (typeof v === "string" ? v : "");

/**
 * The entries of a `library{commands, skills, builtins}` reply, the chat's own commands first, then the commands, then
 * the skills; a name once (the first of it: the chat answers its own command before a command of that name).
 */
export function entriesOf(m: unknown): Entry[] {
  const x = (m ?? {}) as { commands?: unknown; skills?: unknown; builtins?: unknown };
  const out: Entry[] = [];
  const seen = new Set<string>();
  const take = (list: unknown, kind: Entry["kind"]) => {
    if (!Array.isArray(list)) return;
    for (const e of list) {
      const r = (e ?? {}) as Record<string, unknown>;
      const name = text(r.name).replace(/^\//, "");
      if (!name || /\s/.test(name) || seen.has(name)) continue;
      seen.add(name);
      out.push({ name, description: text(r.description), hint: text(r.hint), kind, source: text(r.source) });
    }
  };
  take(x.builtins, "builtin");
  take(x.commands, "command");
  take(x.skills, "skill");
  return out;
}

/** Where a name is being typed: the text from `start` (the `/`) to the caret is `/query`; `chosen` are the names typed before it. */
export type Context = { start: number; query: string; chosen: string[] };

/**
 * Whether the caret is at a `/name` being typed at the start of the box: the text before it is that alone, or after
 * names already chosen (`/one /two words` runs each). Not in the middle of words, a path (`/usr/bin`) or a later line.
 */
export function slashContext(value: string, caret: number): Context | null {
  const before = value.slice(0, Math.max(0, Math.min(caret, value.length)));
  if (before.includes("\n")) return null;
  const m = /^((?:\s*\/[^\s/]+\s+)*)(\s*)\/([^\s/]*)$/.exec(before);
  if (!m) return null;
  const chosen = [...m[1].matchAll(/\/([^\s/]+)/g)].map((x) => x[1]);
  return { start: before.length - m[3].length - 1, query: m[3], chosen };
}

/** The entries that match, the best first: a name that begins with the query, then one that holds it, then a description that does. */
export function filterEntries(all: Entry[], query: string, chosen: string[] = [], most = 60): Entry[] {
  const q = query.toLowerCase();
  const rank = (e: Entry): number => {
    if (!q) return 0;
    const n = e.name.toLowerCase();
    if (n.startsWith(q)) return 0;
    if (n.includes(q)) return 1;
    if (e.description.toLowerCase().includes(q)) return 2;
    return -1;
  };
  return all
    .filter((e) => !chosen.includes(e.name))
    .map((e, i) => ({ e, i, r: rank(e) }))
    .filter((x) => x.r >= 0)
    .sort((a, b) => a.r - b.r || a.i - b.i)
    .slice(0, most)
    .map((x) => x.e);
}

export type Move = "up" | "down" | "home" | "end" | "pageup" | "pagedown";

/** The row after a move, going round at the ends (a menu of `n` rows). */
export function moved(i: number, n: number, how: Move): number {
  if (n <= 0) return 0;
  switch (how) {
    case "down":
      return (i + 1) % n;
    case "up":
      return (i - 1 + n) % n;
    case "home":
      return 0;
    case "end":
      return n - 1;
    case "pagedown":
      return Math.min(n - 1, i + 8);
    case "pageup":
      return Math.max(0, i - 8);
  }
}

/** What a key does while the menu is open: a move, choosing the row, closing the menu, or nothing (it is the box's). */
export type Do = { act: "move"; how: Move } | { act: "choose" } | { act: "close" } | null;

/**
 * The keys of the menu. Enter chooses unless the name is typed out whole (then it sends, as it would without a menu);
 * Tab always chooses. Nothing is done while an input method composes, and nothing with Ctrl, Alt or Meta held.
 */
export function slashKey(e: { key: string; shiftKey?: boolean; ctrlKey?: boolean; altKey?: boolean; metaKey?: boolean; isComposing?: boolean }, typedWhole: boolean): Do {
  if (e.isComposing || e.ctrlKey || e.altKey || e.metaKey) return null;
  switch (e.key) {
    case "ArrowDown":
      return { act: "move", how: "down" };
    case "ArrowUp":
      return { act: "move", how: "up" };
    case "PageDown":
      return { act: "move", how: "pagedown" };
    case "PageUp":
      return { act: "move", how: "pageup" };
    case "Tab":
      return e.shiftKey ? null : { act: "choose" };
    case "Enter":
      return e.shiftKey || typedWhole ? null : { act: "choose" };
    case "Escape":
      return { act: "close" };
    default:
      return null;
  }
}

/** The box after choosing `name`: its `/query` replaced by `/name ` (one space after it), the caret behind it. */
export function chosen(value: string, caret: number, c: Context, name: string): { value: string; caret: number } {
  const end = Math.max(c.start + 1 + c.query.length, Math.min(caret, value.length));
  const after = value.slice(end).replace(/^[ \t]+/, "");
  const head = `${value.slice(0, c.start)}/${name} `;
  return { value: head + after, caret: head.length };
}

/** "argument-hint" or the entry's source, as the small words after a name. */
export function aside(e: Entry): string {
  return [e.hint, e.kind === "builtin" ? "" : e.source].filter(Boolean).join(" · ");
}
