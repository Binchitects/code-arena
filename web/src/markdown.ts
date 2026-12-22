// Markdown as an answer is written in it, read into the blocks `markdown-view.tsx` draws, as the native window reads
// it (crates/ca-native/src/markdown.rs): paragraphs, headings, list items (task boxes too), quotes and callouts, fenced
// and indented code, tables, rules, notes and link definitions, and in their words bold, italic, struck, code, links
// and pictures (a link with the picture's words: nothing is fetched). Raw HTML is words. An answer comes a piece at a
// time, so every beginning of a text reads well: a fence not closed yet is code to the end, and a mark not closed yet is
// the mark itself. No imports and no page: a test reads it.

/** A piece of a text: words, or a run of them with a mark. */
export type Inline =
  | string
  | { k: "bold" | "italic" | "strike"; of: Inline[] }
  | { k: "code"; text: string }
  /** A link, or a picture as one: where it leads, as written. */
  | { k: "link"; to: string; of: Inline[] }
  /** `[words][label]` or `[label]`: a link once the text defines its label, as written (`open`, words, `close`) until then. */
  | { k: "ref"; label: string; open: string; of: Inline[]; close: string }
  /** `[^label]`: its note's number once the note is written. */
  | { k: "note"; label: string };

export type Align = "left" | "center" | "right" | undefined;
export type Callout = "note" | "tip" | "important" | "warning" | "caution";

export type Block =
  | { k: "paragraph"; text: Inline[] }
  | { k: "heading"; level: number; text: Inline[] }
  /** A list's item: how deep it is nested, its bullet or number (none: a further paragraph of the item before it), its
   * task box (whether it is ticked). */
  | { k: "item"; depth: number; marker: string; task?: boolean; text: Inline[] }
  /** Code: the language and the file its fence names, and the depth of the list item it is under and one (0: none). */
  | { k: "code"; lang: string; file: string; text: string; under: number }
  | { k: "table"; head: Inline[][]; align: Align[]; rows: Inline[][][]; under: number }
  /** A quote: its lines with their marks taken off, a text of its own (read by a stream of its own as it grows). */
  | { k: "quote"; callout?: Callout; title: Inline[]; body: string }
  | { k: "definition"; label: string; to: string }
  | { k: "note"; label: string; text: Inline[] }
  | { k: "rule" };

/** How much was read (characters of lines, characters of words, characters looked through for a mark's end), for the
 * tests that count. */
export const read = { lines: 0, words: 0, looked: 0 };

/** How deep marks inside marks are read; deeper, they are words. */
const DEEPEST = 16;
/** How deep quotes are read into their blocks; deeper, a quote is its words. */
export const DEEPEST_QUOTE = 8;
/** The longest address and label looked for. */
const MOST_ADDRESS = 4000;
const MOST_LABEL = 400;
/** The most columns a table has; what has more is words. */
const MOST_COLUMNS = 128;

// ---- the words of a block ----

const PUNCTUATION = /[!-/:-@[-`{-~]/;
const space = (c: string | undefined) => c === " " || c === "\n" || c === "\t" || c === "\r";
/** A letter or a digit (a letter beyond ASCII too): what `_` inside a word stands next to. */
const word = (c: string | undefined) => c !== undefined && (c >= "\u0080" || /[0-9A-Za-z]/.test(c));

/** A label as references match it: in small letters, its spaces run together. */
export function labelOf(raw: string): string {
  return raw.trim().split(/\s+/).join(" ").toLowerCase();
}

/** Where a link's address ends when it is written bare: at a space, less the punctuation of the sentence around it. */
function addressEnd(s: string, at: number, to: number): number {
  let end = at;
  while (end < to && !space(s[end]) && s[end] !== "<" && s[end] !== "`") end++;
  while (end > at && ".,;:!?)]'\"*_".includes(s[end - 1]!)) end--;
  return end;
}

/** One block's words being read. What a mark's end was looked for is remembered, so words full of open marks are read
 * in time that grows as they do. */
class Words {
  private s: string;
  /** Where the runs of backticks begin, by their length. */
  private ticks = new Map<number, number[]>();
  /** Where the `]` of each `[` is. */
  private pairs = new Map<number, number>();
  /** Where the `)` of each `(` on the same line is, for the links' addresses. */
  private parens = new Map<number, number>();
  /** By mark: from where its end was last looked for, and where it was found (Infinity: nowhere). */
  private ends = new Map<string, { from: number; at: number }>();
  private noAngle = Infinity;

  constructor(s: string) {
    this.s = s;
    read.words += s.length;
    if (s.includes("`"))
      for (let i = 0; i < s.length; i++) {
        if (s[i] !== "`") continue;
        const n = this.run(i);
        const at = this.ticks.get(n);
        if (at) at.push(i);
        else this.ticks.set(n, [i]);
        i += n - 1;
      }
    if (s.includes("[")) {
      const open: number[] = [];
      for (let i = 0; i < s.length; i++) {
        const c = s[i];
        if (c === "\\") i++;
        else if (c === "`") i = this.pastCode(i) - 1;
        else if (c === "[") open.push(i);
        else if (c === "]" && open.length) this.pairs.set(open.pop()!, i);
      }
    }
    if (s.includes("](")) {
      let open: number[] = [];
      for (let i = 0; i < s.length; i++) {
        const c = s[i];
        if (c === "(") open.push(i);
        else if (c === ")" && open.length) this.parens.set(open.pop()!, i);
        else if (c === "\n") open = [];
      }
    }
  }

  all(): Inline[] {
    return this.walk(0, this.s.length, 0, false);
  }

  private run(at: number): number {
    const c = this.s[at];
    let n = at + 1;
    while (n < this.s.length && this.s[n] === c) n++;
    return n - at;
  }

  /** Where the run of `n` backticks that closes a code span is, from `from` on; -1 for none. */
  private closingTicks(from: number, n: number): number {
    const at = this.ticks.get(n) ?? [];
    let [lo, hi] = [0, at.length];
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (at[mid]! < from) lo = mid + 1;
      else hi = mid;
    }
    return at[lo] ?? -1;
  }

  /** Past the code span at `at`, or past its backticks when nothing closes them. */
  private pastCode(at: number): number {
    const n = this.run(at);
    const end = this.closingTicks(at + n, n);
    return end < 0 ? at + n : end + n;
  }

  /** Where the `n` of `c` that close a run opened before `from` are (code spans and escapes passed over). */
  private closer(from: number, c: string, n: number): number {
    const key = c + n;
    const known = this.ends.get(key);
    if (known && known.from <= from && from < known.at) return known.at;
    const at = this.look(from, c, n);
    read.looked += Math.min(at, this.s.length) - from;
    this.ends.set(key, { from, at });
    return at;
  }

  private look(from: number, c: string, n: number): number {
    const s = this.s;
    for (let j = from; j < s.length; ) {
      if (s[j] === "\\") j += 2;
      else if (s[j] === "`") j = this.pastCode(j);
      else if (s[j] === c) {
        const m = this.run(j);
        const ends = j > from && !space(s[j - 1]);
        // `**` met while a single `*` is open is a bold inside it.
        if (ends && (c === "~" ? m === n : m >= n && !(n === 1 && m === 2) && (c === "*" || !word(s[j + m])))) return j + (m - n);
        j += m;
      } else j++;
    }
    return Infinity;
  }

  /** The words from `from` to `to`, `deep` marks in. A link holds no other link. */
  private walk(from: number, to: number, deep: number, linked: boolean): Inline[] {
    const s = this.s;
    const out: Inline[] = [];
    const push = (x: Inline) => {
      const last = out.length - 1;
      if (typeof x === "string" && typeof out[last] === "string") out[last] += x;
      else if (x !== "") out.push(x);
    };
    if (deep >= DEEPEST) return from < to ? [s.slice(from, to)] : out;
    let plain = from;
    const take = (at: number, x: Inline, next: number): number => {
      if (plain < at) push(s.slice(plain, at));
      push(x);
      return (plain = next);
    };
    for (let i = from; i < to; ) {
      const c = s[i]!;
      if (c === "\\" && i + 1 < to && PUNCTUATION.test(s[i + 1]!)) {
        i = take(i, s[i + 1]!, i + 2);
      } else if (c === "`") {
        const n = this.run(i);
        const end = this.closingTicks(i + n, n);
        if (end < 0 || end + n > to) {
          i += n;
          continue;
        }
        let text = s.slice(i + n, end);
        if (text.length >= 2 && text.startsWith(" ") && text.endsWith(" ") && text.trim()) text = text.slice(1, -1);
        i = take(i, { k: "code", text }, end + n);
      } else if (c === "*" || c === "_" || c === "~") {
        const n = this.run(i);
        const opens = n <= (c === "~" ? 2 : 3) && i + n < to && !space(s[i + n]) && (c !== "_" || !word(s[i - 1]));
        const end = opens ? this.closer(i + n, c, n) : Infinity;
        if (end + n > to) {
          i += n;
          continue;
        }
        const of = this.walk(i + n, end, deep + 1, linked);
        const run: Inline =
          c === "~" ? { k: "strike", of } : n === 1 ? { k: "italic", of } : n === 2 ? { k: "bold", of } : { k: "bold", of: [{ k: "italic", of }] };
        i = take(i, run, end + n);
      } else if (c === "[" || (c === "!" && s[i + 1] === "[")) {
        const found = this.bracket(i, c === "!" ? i + 1 : i, to, deep, linked);
        if (found) i = take(i, found[0], found[1]);
        else i++;
      } else if (c === "<" && i < this.noAngle) {
        const end = s.indexOf(">", i);
        if (end < 0) this.noAngle = i;
        const address = end > 0 && end < to && end - i < MOST_ADDRESS ? s.slice(i + 1, end) : "";
        if (!linked && /^(?:https?:\/\/|mailto:)\S+$/i.test(address)) i = take(i, { k: "link", to: address, of: [address] }, end + 1);
        else i++;
      } else if (c === "h" && !linked && (s.startsWith("http://", i) || s.startsWith("https://", i)) && !word(s[i - 1])) {
        const end = addressEnd(s, i, to);
        const address = s.slice(i, end);
        if (/^https?:\/\/./.test(address)) i = take(i, { k: "link", to: address, of: [address] }, end);
        else i++;
      } else i++;
    }
    if (plain < to) push(s.slice(plain, to));
    return out;
  }

  /** A link, a picture, a reference or a note's mark at `i`, its `[` at `at`, and where it ends. */
  private bracket(i: number, at: number, to: number, deep: number, linked: boolean): [Inline, number] | undefined {
    const s = this.s;
    const end = this.pairs.get(at);
    if (end === undefined || end >= to) return undefined;
    if (s[end + 1] === "(") {
      const j = this.parens.get(end + 1);
      if (j !== undefined && j < Math.min(to, end + MOST_ADDRESS)) {
        const inner = s.slice(end + 2, j).trim();
        const address = inner.startsWith("<") ? inner.slice(1).split(">")[0]! : (inner.split(/\s/)[0] ?? "");
        const of = this.walk(at + 1, end, deep + 1, true);
        if (linked) return [{ k: "link", to: "", of }, j + 1];
        return [{ k: "link", to: address, of: of.length ? of : [address] }, j + 1];
      }
    }
    const words = s.slice(at + 1, Math.min(end, at + 1 + MOST_LABEL + 1));
    if (!words.trim() || words.length > MOST_LABEL || words.includes("\n")) return undefined;
    if (words.startsWith("^")) return /^\^[^\s[\]]+$/.test(words) && i === at ? [{ k: "note", label: labelOf(words) }, end + 1] : undefined;
    // A link's words name no other link.
    if (linked) return undefined;
    let [close, named] = [end + 1, words];
    if (s[end + 1] === "[") {
      const until = this.pairs.get(end + 1);
      if (until !== undefined && until < to && until - end <= MOST_LABEL) {
        const name = s.slice(end + 2, until);
        if (name.trim()) named = name;
        close = until + 1;
      }
    }
    return [{ k: "ref", label: labelOf(named), open: s.slice(i, at + 1), of: this.walk(at + 1, end, deep + 1, true), close: s.slice(end, close) }, close];
  }
}

/** A block's words read: their marks taken out, the runs they made kept. */
export function inline(s: string): Inline[] {
  return s ? new Words(s).all() : [];
}

/** The words of a text without its marks (a name for a link's title, a test's reading). */
export function plainText(of: Inline[]): string {
  return of
    .map((x) => {
      if (typeof x === "string") return x;
      if (x.k === "code") return x.text;
      if (x.k === "note") return `[${x.label}]`;
      return x.k === "ref" ? x.open + plainText(x.of) + x.close : plainText(x.of);
    })
    .join("");
}

// ---- the lines of a text ----

/** A fence's opening: its mark, the language it names, the file it names. */
function fence(rest: string): { mark: string; lang: string; file: string } | undefined {
  const mark = /^(?:`{3,}|~{3,})/.exec(rest)?.[0];
  if (!mark) return undefined;
  const info = rest.slice(mark.length).trim();
  if (mark[0] === "`" && info.includes("`")) return undefined;
  const name = info.split(/[\s,{]/)[0] ?? "";
  const colon = name.indexOf(":");
  return colon < 0 ? { mark, lang: name.toLowerCase(), file: "" } : { mark, lang: name.slice(0, colon).toLowerCase(), file: name.slice(colon + 1) };
}

/** Whether a line closes the fence `mark` opened. */
function closes(line: string, mark: string): boolean {
  const t = line.trim();
  if (t.length < mark.length || !t.startsWith(mark)) return false;
  for (const c of t) if (c !== mark[0]) return false;
  return true;
}

/** A table row's cells: the outer pipes taken off, split at each pipe not escaped (`\|` is a pipe in a cell). */
function cells(row: string): string[] {
  let line = row.trim();
  if (line.startsWith("|")) line = line.slice(1);
  if (line.endsWith("|") && !line.endsWith("\\|")) line = line.slice(0, -1);
  const out = [""];
  for (let i = 0; i < line.length; i++) {
    if (line[i] === "\\" && line[i + 1] === "|") {
      out[out.length - 1] += "|";
      i++;
    } else if (line[i] === "|") out.push("");
    else out[out.length - 1] += line[i];
  }
  return out.map((c) => c.trim());
}

/** A table's delimiter row (`| --- | :-: |`): its columns' alignments. */
function delimiter(line: string | undefined): Align[] | undefined {
  if (!line || !line.includes("-") || !line.includes("|") || /[^\s|:-]/.test(line)) return undefined;
  const all = cells(line);
  // Every row is filled up to its columns, so their number is bounded.
  if (all.length > MOST_COLUMNS || !all.every((c) => /^:?-+:?$/.test(c))) return undefined;
  return all.map((c) => (c.startsWith(":") ? (c.endsWith(":") && c.length > 1 ? "center" : "left") : c.endsWith(":") ? "right" : undefined));
}

/** A line of three or more of one of `-`, `*`, `_`, with nothing but spaces between. */
function isRule(rest: string): boolean {
  const c = rest[0];
  if (c !== "-" && c !== "*" && c !== "_") return false;
  let n = 0;
  for (const x of rest) {
    if (x === c) n++;
    else if (!space(x)) return false;
  }
  return n >= 3;
}

/** A definition line's label as written, and what follows it (`[label]: address "title"`, `[^label]: text`). */
function definition(rest: string): [string, string] | undefined {
  const m = /^\[([^[\]]{1,200})\]:(.*)$/.exec(rest);
  return m && m[1]!.trim() ? [m[1]!, m[2]!.trim()] : undefined;
}

/** A definition's address: a word or one in angle brackets, and after it nothing or a title. Anything else is no
 * definition: a line of a log (`[INFO]: server started`) is words. */
function destination(after: string): string | undefined {
  const m = /^(?:<([^>]+)>|(\S+))/.exec(after);
  if (!m) return undefined;
  // By its ends, not by a pattern over it: a line of thousands of quotes would be tried from each of them.
  const title = after.slice(m[0].length).trim();
  const titled = !title || (title.length >= 2 && ['""', "''", "()"].includes(title[0]! + title[title.length - 1]!));
  return titled ? (m[1] ?? m[2])!.trim() || undefined : undefined;
}

const CALLOUT = /^\[!(note|tip|important|warning|caution)\](.*)$/i;

/** What is being gathered; its lines are joined once, when it ends. */
type Open =
  | { k: "paragraph"; raw: string[] }
  | { k: "item"; raw: string[]; depth: number; marker: string; task?: boolean }
  | { k: "note"; raw: string[]; label: string }
  | { k: "quote"; lines: string[] };

/** A place in a text the reading can go on from with no word to come changing the blocks before it: where a line begins,
 * how many blocks are before it, and the indents of the lists open there. */
type Settled = { at: number; blocks: number; levels: number[] };

type Reader = { words: (raw: string) => Inline[]; row: (raw: string, columns: number) => Inline[][] };

/** The text from `start` on read into its blocks, put after `out`; and the last place the reading can go on from. */
function readOn(src: string, start: number, levels: number[], out: Block[], r: Reader): Settled | undefined {
  read.lines += src.length - start;
  let settled: Settled | undefined;
  let open: Open | undefined;
  // The last block looked at the line after it (a table's row, indented code): the place after it is settled only once
  // that line is whole.
  let looked = false;
  const line = (at: number) => {
    const end = src.indexOf("\n", at);
    const stop = end < 0 ? src.length : end;
    return { text: src.slice(at, stop > at && src[stop - 1] === "\r" ? stop - 1 : stop), next: end < 0 ? src.length + 1 : end + 1, whole: end >= 0 };
  };
  const close = () => {
    const o = open;
    open = undefined;
    if (!o) return;
    if (o.k === "quote") {
      const m = CALLOUT.exec(o.lines[0]!.trim());
      if (m) out.push({ k: "quote", callout: m[1]!.toLowerCase() as Callout, title: r.words(m[2]!.trim()), body: o.lines.slice(1).join("\n") });
      else out.push({ k: "quote", title: [], body: o.lines.join("\n") });
      return;
    }
    const text = r.words(o.raw.join("").trimEnd());
    if (o.k === "paragraph") out.push({ k: "paragraph", text });
    else if (o.k === "note") out.push({ k: "note", label: o.label, text });
    else out.push({ k: "item", depth: o.depth, marker: o.marker, task: o.task, text });
  };

  for (let at = start; at < src.length; ) {
    const l = line(at);
    const rest = l.text.trimStart();
    let indent = 0;
    for (let i = 0; i < l.text.length - rest.length; i++) indent += l.text[i] === "\t" ? 4 : 1;
    if (!rest) {
      // A blank line in indented code is the code's once a further line of it comes.
      if (!open && !looked) settled = { at, blocks: out.length, levels: [...levels] };
      if (open) looked = false;
      close();
      at = l.next;
      continue;
    }
    if (!open && (!looked || l.whole)) settled = { at, blocks: out.length, levels: [...levels] };
    looked = false;
    const under = indent < 2 ? 0 : Math.min(9, levels.filter((x) => x < indent).length);

    if (!open && !levels.length && indent >= 4) {
      // Indented code: to the last line indented as much, the blank ones between them its own.
      const lines: string[] = [];
      let blank: string[] = [];
      let to = at;
      while (to < src.length) {
        const next = line(to);
        const text = next.text.replace(/^(?: {4}| {0,3}\t)/, "");
        if (!next.text.trim()) blank.push("");
        else if (text === next.text) break;
        else {
          // One by one: a call takes only so many arguments.
          for (const b of blank) lines.push(b);
          lines.push(text);
          blank = [];
          at = next.next;
        }
        to = next.next;
      }
      out.push({ k: "code", lang: "", file: "", text: lines.join("\n"), under: 0 });
      looked = true;
      continue;
    }

    // A table: a row of cells and, under it, its delimiter row with as many. Under a list's item too, indented.
    if (rest.includes("|") && open?.k !== "quote" && (open?.k !== "item" || under > 0)) {
      looked = true;
      const second = l.whole ? line(l.next) : undefined;
      const align = delimiter(second?.text);
      if (second && align && cells(rest).length === align.length) {
        close();
        if (!under) levels = [];
        const rows: Inline[][][] = [];
        at = second.next;
        while (at < src.length) {
          const next = line(at);
          if (!next.text.trim() || !next.text.includes("|")) break;
          rows.push(r.row(next.text, align.length));
          at = next.next;
        }
        out.push({ k: "table", head: r.row(rest, align.length), align, rows, under });
        continue;
      }
    }

    at = l.next;
    const f = fence(rest);
    if (f) {
      close();
      if (!indent) levels = [];
      const lines: string[] = [];
      while (at < src.length) {
        const next = line(at);
        at = next.next;
        if (closes(next.text, f.mark)) break;
        // The fence's own indent is not the code's.
        lines.push(indent ? next.text.slice(Math.min(indent, next.text.length - next.text.trimStart().length)) : next.text);
      }
      out.push({ k: "code", lang: f.lang, file: f.file, text: lines.join("\n"), under });
      continue;
    }
    const h = /^(#{1,6})(?:[ \t]+(.*))?$/.exec(rest);
    if (h) {
      close();
      levels = [];
      let text = (h[2] ?? "").trim();
      // Closing #s, when they stand apart.
      let cut = text.length;
      while (cut && text[cut - 1] === "#") cut--;
      if (!cut || space(text[cut - 1])) text = text.slice(0, cut).trimEnd();
      out.push({ k: "heading", level: h[1]!.length, text: r.words(text) });
      continue;
    }
    // A paragraph underlined is a heading.
    if (open?.k === "paragraph" && /^(?:=+|-{2,})\s*$/.test(rest)) {
      const text = r.words(open.raw.join("").trimEnd());
      open = undefined;
      out.push({ k: "heading", level: rest[0] === "=" ? 1 : 2, text });
      continue;
    }
    if (isRule(rest)) {
      close();
      levels = [];
      out.push({ k: "rule" });
      continue;
    }
    if (rest[0] === ">") {
      const text = rest.slice(rest[1] === " " ? 2 : 1);
      if (open?.k === "quote") open.lines.push(text);
      else {
        close();
        levels = [];
        open = { k: "quote", lines: [text] };
      }
      continue;
    }
    // A link's definition or a note, where no paragraph goes on.
    const d = !open || open.k === "note" ? definition(rest) : undefined;
    if (d) {
      if (d[0].startsWith("^")) {
        close();
        levels = [];
        open = { k: "note", label: labelOf(d[0]), raw: [d[1]] };
        continue;
      }
      const to = destination(d[1]);
      if (to) {
        close();
        levels = [];
        out.push({ k: "definition", label: labelOf(d[0]), to });
        continue;
      }
    }
    const m = /^(?:([-*+])|(\d{1,9})[.)])(?:[ \t]+(.*))?$/.exec(rest);
    // Only a list that begins at 1 breaks into a paragraph ("... in\n1984. Then").
    if (m && !(open?.k === "paragraph" && m[2] !== undefined && Number(m[2]) !== 1)) {
      close();
      while (levels.length && levels[levels.length - 1]! > indent) levels.pop();
      if (levels[levels.length - 1] !== indent) levels.push(indent);
      const box = /^\[([ xX])\](?:[ \t]+(.*))?$/.exec(m[3] ?? "");
      open = {
        k: "item",
        depth: Math.min(8, levels.length - 1),
        marker: m[1] ? "•" : `${m[2]}.`,
        task: box ? box[1] !== " " : undefined,
        raw: [box ? (box[2] ?? "") : (m[3] ?? "")],
      };
      continue;
    }
    // A quote whose last line was marked empty ends at a line with no mark.
    if (open?.k === "quote" && !open.lines[open.lines.length - 1]!.trim()) close();
    if (open?.k === "quote") open.lines.push(rest);
    else if (open) {
      // Two spaces or a backslash at a line's end break the line; a table's rows stay rows.
      const last = open.raw[open.raw.length - 1]!;
      const hard = last.endsWith("  ") || last.endsWith("\\") || (open.k === "paragraph" && rest[0] === "|");
      const kept = (last.endsWith("\\") ? last.slice(0, -1) : last).trimEnd();
      open.raw[open.raw.length - 1] = kept;
      open.raw.push(hard ? "\n" : " ", rest);
    } else if (levels.length && indent >= 2) open = { k: "item", depth: Math.min(8, levels.length - 1), marker: "", raw: [rest] };
    else {
      levels = [];
      open = { k: "paragraph", raw: [rest] };
    }
  }
  close();
  return settled;
}

/** Whether two blocks are the same: their words are kept between readings, so they are compared by what they are. */
function same(a: Block | undefined, b: Block): boolean {
  if (!a || a.k !== b.k) return false;
  return (Object.keys(b) as (keyof Block)[]).every((k) => {
    const [x, y] = [a[k], b[k]] as unknown[];
    return x === y || (Array.isArray(x) && Array.isArray(y) && x.length === y.length && x.every((v, i) => v === y[i]));
  });
}

/**
 * A text written a piece at a time (an answer as it streams), read into its blocks each time it grows. The blocks no
 * word to come can change are kept as they were read and never looked at again. Of the ones after them (a list or a
 * table still going on), the lines are read again but the words of those that did not change are not, and a block that
 * reads as before is the same object, so what draws them passes over it. A text that is not the one before grown is read
 * whole.
 */
export class Stream {
  private text = "";
  private from: Settled = { at: 0, blocks: 0, levels: [] };
  private blocks: Block[] = [];
  /** The words read last after `from`, by how they are written. */
  private known = new Map<string, unknown>();

  read(src: string): Block[] {
    if (src === this.text) return this.blocks;
    if (!src.startsWith(this.text)) {
      this.from = { at: 0, blocks: 0, levels: [] };
      this.known = new Map();
    }
    this.text = src;
    const before = this.known;
    const known = (this.known = new Map<string, unknown>());
    const once = <T>(key: string, make: () => T): T => {
      const v = (known.get(key) ?? before.get(key) ?? make()) as T;
      known.set(key, v);
      return v;
    };
    // A row's key is told from words' by its first letter: words may hold a number, a line break and a row.
    const words = (raw: string) => once(`w${raw}`, () => inline(raw));
    const row = (raw: string, columns: number) =>
      once(`r${columns}\n${raw}`, () => {
        const all = cells(raw).slice(0, columns);
        return Array.from({ length: columns }, (_, i) => inline(all[i] ?? ""));
      });
    const out = this.blocks.slice(0, this.from.blocks);
    const settled = readOn(src, this.from.at, [...this.from.levels], out, { words, row });
    for (let i = this.from.blocks; i < out.length; i++) if (same(this.blocks[i], out[i]!)) out[i] = this.blocks[i]!;
    if (settled) this.from = settled;
    return (this.blocks = out);
  }
}

/** The text read into its blocks. */
export function parse(src: string): Block[] {
  return new Stream().read(src);
}

// ---- what the view asks of the blocks ----

/** Which way a text reads, by its first letter: for a box around blocks that each have a way of their own (a quote's
 * line, a table's columns), which `dir="auto"` does not look into. */
export function wayOf(s: string): "rtl" | "ltr" {
  return /[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc]/.test(/\p{L}/u.exec(s)?.[0] ?? "") ? "rtl" : "ltr";
}

/** Blocks drawn together: a list's items and what is under them, or one block on its own. */
export type Group = { list: boolean; blocks: Block[] };

/** The blocks in their groups; a group that is as it was is the same object. */
export function grouped(blocks: Block[], was: Group[] = []): Group[] {
  const out: Group[] = [];
  for (const b of blocks) {
    if (b.k === "definition") continue;
    const last = out[out.length - 1];
    if (b.k === "item" && !last?.list) out.push({ list: true, blocks: [b] });
    else if (last?.list && (b.k === "item" || ((b.k === "code" || b.k === "table") && b.under))) last.blocks.push(b);
    else out.push({ list: false, blocks: [b] });
  }
  return out.map((g, i) => {
    const w = was[i];
    return w && w.list === g.list && w.blocks.length === g.blocks.length && w.blocks.every((b, n) => b === g.blocks[n]) ? w : g;
  });
}

/** What a text's references lead to: its definitions' addresses by label, and its notes' numbers as they are written. */
export type Definitions = { links: Map<string, string>; notes: Map<string, number> };

export function definitions(blocks: Block[]): Definitions {
  const d: Definitions = { links: new Map(), notes: new Map() };
  for (const b of blocks) {
    if (b.k === "definition" && !d.links.has(b.label)) d.links.set(b.label, b.to);
    if (b.k === "note" && !d.notes.has(b.label)) d.notes.set(b.label, d.notes.size + 1);
  }
  return d;
}

/** Whether two texts define the same: a reference is drawn again only when they do not. */
export function sameDefinitions(a: Definitions, b: Definitions): boolean {
  const eq = <V>(x: Map<string, V>, y: Map<string, V>) => x.size === y.size && [...x].every(([k, v]) => y.get(k) === v);
  return eq(a.links, b.links) && eq(a.notes, b.notes);
}

/** Where a link may lead: a page (http, https, mailto), or a file of the folder with its line. */
export type Target = { web: string } | { file: string; line?: number };

/** A link's target from its address as written; none for anything else (another scheme, a place outside the folder, a
 * place in the text itself), whose words are then only words. `root` is the folder's own path. */
export function targetOf(to: string, root = ""): Target | undefined {
  const address = to.trim();
  // A control character or a space in an address hides what it is.
  if (!address || /[\u0000-\u0020\u007f]/.test(address)) return undefined;
  if (/^(?:https?:\/\/[^/]|mailto:.)/i.test(address)) {
    try {
      const url = new URL(address);
      return ["http:", "https:", "mailto:"].includes(url.protocol) ? { web: url.href } : undefined;
    } catch {
      return undefined;
    }
  }
  const at = /^(.*?)(?:#L?(\d{1,9})(?:[-C:].*)?|:(\d{1,9})(?:[:-]\d{1,9})?)?$/.exec(address);
  let path = at?.[1] ?? "";
  try {
    path = decodeURIComponent(path);
  } catch {
    // A `%` of the name's own.
  }
  path = path.replace(/\\/g, "/");
  const base = root.replace(/\\/g, "/").replace(/\/+$/, "");
  // On Windows a path is the same in any case, and an editor often says the drive's letter small.
  const plain = (p: string) => (/^[A-Za-z]:/.test(base) ? p.toLowerCase() : p);
  if (base && plain(path.slice(0, base.length + 1)) === plain(`${base}/`)) path = path.slice(base.length + 1);
  path = path.replace(/^(?:\.\/)+/, "");
  if (!path || /^[/#?]|^[A-Za-z][A-Za-z0-9+.-]*:|[\u0000-\u001f#?]/.test(path) || path.split("/").some((p) => p === ".." || p === "." || p === "")) return undefined;
  const n = Number(at?.[2] ?? at?.[3] ?? 0);
  return n ? { file: path, line: n } : { file: path };
}
