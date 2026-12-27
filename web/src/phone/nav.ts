// The screens and the way between them. The address behind # is the one truth of which screen is shown; each screen that
// is opened is an entry of the browser's history, so that Android's Back goes one step back. Each entry holds the
// addresses below it: going to one of the bar's screens that lies below goes back to it, so the way never grows round
// in circles, and a page that was loaded again still knows where it is.

export type Screen =
  | { at: "work" }
  | { at: "history" }
  | { at: "new" }
  | { at: "search" }
  | { at: "schedules" }
  /** The folders to begin something new in. */
  | { at: "folders" }
  /** Arena's models, for the chat `of`; for New where it is `new`. */
  | { at: "models"; of: string }
  /** `before`: a hit of the search, the page of the thread that ends with it. */
  | { at: "chat"; row: string; before?: string }
  | { at: "about"; row: string }
  | { at: "task"; row: string; id: string }
  | { at: "changes"; row: string }
  | { at: "change"; row: string; path: string }
  | { at: "log"; id: string; run: string };

export type Tab = "work" | "history" | "new";
/** The three screens of one chat, its tabs. */
export type Face = "chat" | "changes" | "about";

const plain = ["work", "history", "new", "search", "schedules", "folders"] as const;

export function hashOf(s: Screen): string {
  const parts: string[] =
    s.at === "chat" ? [s.row, ...(s.before ? [s.before] : [])]
    : s.at === "about" || s.at === "changes" ? [s.row]
    : s.at === "task" ? [s.row, s.id]
    : s.at === "change" ? [s.row, s.path]
    : s.at === "models" ? [s.of]
    : s.at === "log" ? [s.id, s.run]
    : [];
  return `#${[s.at, ...parts].map(encodeURIComponent).join("/")}`;
}

/** The screen of an address; Work for one that is none. */
export function screenOf(hash: string): Screen {
  let p: string[];
  try {
    p = hash.replace(/^#/, "").split("/").map(decodeURIComponent);
  } catch {
    return { at: "work" };
  }
  const [at, a, b] = p;
  for (const name of plain) if (at === name) return { at: name };
  if (!a) return { at: "work" };
  if (at === "chat") return b ? { at, row: a, before: b } : { at, row: a };
  if (at === "about" || at === "changes") return { at, row: a };
  if (at === "models") return { at, of: a };
  if (!b) return { at: "work" };
  if (at === "task") return { at, row: a, id: b };
  if (at === "change") return { at, row: a, path: b };
  if (at === "log") return { at, id: a, run: b };
  return { at: "work" };
}

/** The row a screen is about: it is followed as long as one of its screens is there. */
export const rowOf = (s: Screen): string | undefined => ("row" in s ? s.row : s.at === "models" && s.of !== "new" ? s.of : undefined);

/** What of the window the way needs; a test has its own. */
export type Past = {
  state: unknown;
  pushState(state: unknown, title: string, url: string): void;
  replaceState(state: unknown, title: string, url: string): void;
  go(by: number): void;
};

export class Nav {
  #past: Past;
  #shown: (s: Screen) => void;
  #hash: string;

  /** `hash`: the address as the page was loaded; `shown` is told each screen, the first one too. */
  constructor(past: Past, hash: string, shown: (s: Screen) => void) {
    this.#past = past;
    this.#shown = shown;
    this.#hash = hashOf(screenOf(hash));
    if (!this.#kept()) this.#put("replaceState", [this.#hash]);
    shown(screenOf(this.#hash));
  }

  /** The addresses of the way, the shown one last. */
  way(): string[] {
    return this.#kept() ?? [this.#hash];
  }

  /** The address changed by the browser's own doing: Back, or a step of ours that has come. */
  moved(hash: string): void {
    this.#hash = hashOf(screenOf(hash));
    this.#shown(screenOf(this.#hash));
  }

  open(s: Screen): void {
    const hash = hashOf(s);
    if (hash === this.#hash) return;
    this.#put("pushState", [...this.way(), hash]);
    this.#show(hash);
  }

  /** One of the bar's screens: the one that lies below, else a new step. */
  tab(at: Tab): void {
    const way = this.way();
    const below = way.lastIndexOf(hashOf({ at }));
    if (below === way.length - 1) return;
    if (below >= 0) this.#past.go(below - (way.length - 1));
    else this.open({ at });
  }

  /** The page's own arrow: a step back, or Work where there is none. */
  back(): void {
    if (this.way().length > 1) return this.#past.go(-1);
    this.instead({ at: "work" });
  }

  /** Another screen in the place of this one: a chat that was begun stands where New stood. */
  instead(s: Screen): void {
    const hash = hashOf(s);
    this.#put("replaceState", [...this.way().slice(0, -1), hash]);
    this.#show(hash);
  }

  /** Another face of the chat that is shown: a step from the chat itself, none between the others, and from one of them
   * to the chat the step back. So Back leads from each to the chat, and from there to where it was opened. */
  face(at: Face, row: string): void {
    const now = screenOf(this.#hash);
    if (now.at === at) return;
    if (now.at === "chat") return this.open({ at, row });
    const below = this.way().at(-2);
    if (at === "chat" && below !== undefined && screenOf(below).at === "chat") return this.#past.go(-1);
    this.instead({ at, row });
  }

  /** A row has another name since: the shown address follows it. Those below are read through the list's names. */
  renamed(was: string, now: string): void {
    const s = screenOf(this.#hash);
    if (rowOf(s) === was) this.instead((s.at === "models" ? { ...s, of: now } : { ...s, row: now }) as Screen);
  }

  #show(hash: string): void {
    this.#hash = hash;
    this.#shown(screenOf(hash));
  }

  #put(how: "pushState" | "replaceState", way: string[]): void {
    this.#past[how]({ way }, "", way[way.length - 1]!);
  }

  /** What this entry holds, when it is ours and of this address. */
  #kept(): string[] | undefined {
    const way = (this.#past.state as { way?: unknown } | null)?.way;
    return Array.isArray(way) && way[way.length - 1] === this.#hash ? (way as string[]) : undefined;
  }
}
