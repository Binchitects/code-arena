// The schedule form's logic, with no page in it: the driver's schedule as the form shows it, the form as the driver's
// `schedule_save` takes it, the triggers and the actions as rows (and as the words the driver keeps), and the checks
// a form makes before it asks. `schedules-view.tsx` draws it.

export type Said = { text: string; words: string };
export type Time = { at: number; words: string };

/** One schedule, as the driver's `automation` lists it (the fields the form uses). */
export type Schedule = {
  name: string;
  prompt: string;
  folder: string;
  every: number;
  every_words: string;
  timing: string;
  at: string | null;
  cron: string | null;
  cron_words: string | null;
  mode: string;
  model: string | null;
  on: boolean;
  running: boolean;
  next: number;
  next_words: string;
  last_words: string | null;
  last_status: string | null;
  last_question: string | null;
  last_summary: string | null;
  next_times: Time[];
  triggers: Said[];
  actions: Said[];
  guard: string | null;
  only_if_changes: boolean;
  hours: string | null;
  retries: number;
  retry_delay: number;
  timeout: number;
  overlap: "skip" | "queue";
  catch_up: "once" | "skip";
  dry_first: boolean;
  /** What 2.1 added; a driver of 2.0 sends none of them. */
  tools?: string[];
  idle?: number;
  power?: "" | "ac" | "battery";
  windows?: string[];
  holidays?: string[];
  if_unmet?: "skip" | "wait";
  confirmed: boolean;
  held: boolean;
  notes: string[];
  not_run: string | null;
  /** Why a due run waits for the computer (2.1). */
  waiting?: string | null;
};

export const MODES = ["plan", "ask", "auto-edit", "yolo"] as const;

export type TriggerKind = "files" | "commit" | "tag" | "after" | "signal" | "ci" | "issue";
export type TriggerRow = { kind: TriggerKind; arg: string };

export const TRIGGER_KINDS: { kind: TriggerKind; label: string; needs: string | null; hint: string }[] = [
  { kind: "files", label: "a file changes", needs: "glob", hint: "src/**/*.rs" },
  { kind: "commit", label: "a new commit", needs: null, hint: "" },
  { kind: "tag", label: "a new tag", needs: null, hint: "" },
  { kind: "after", label: "another schedule ends", needs: "schedule", hint: "nightly" },
  { kind: "signal", label: "I signal it", needs: null, hint: "" },
  { kind: "ci", label: "my CI result file changes", needs: "file", hint: ".ci/result" },
  { kind: "issue", label: "an open issue gets a label (your gh or glab)", needs: "label", hint: "agent" },
];

export type ActionKind = "run" | "prompt" | "write" | "notify" | "webhook" | "pr" | "chat";
export type ActionRow = { on: "success" | "failure" | "always"; kind: ActionKind; arg: string };

export const ACTION_KINDS: { kind: ActionKind; label: string; needs: string | null; hint: string }[] = [
  { kind: "run", label: "run another schedule", needs: "schedule", hint: "report" },
  { kind: "prompt", label: "ask something", needs: "prompt", hint: "Say what broke" },
  { kind: "write", label: "write the answer to a file", needs: "file", hint: "notes/answer.md" },
  { kind: "notify", label: "tell me on the desktop", needs: null, hint: "" },
  { kind: "webhook", label: "post to a web address", needs: "address", hint: "https://hooks.example.com/x" },
  { kind: "pr", label: "open a draft pull request (your gh or glab)", needs: null, hint: "" },
  { kind: "chat", label: "post to a chat in Arena", needs: null, hint: "" },
];

export const WHEN_LABEL = { success: "when it succeeds", failure: "when it fails", always: "when it ends" } as const;

/** What the form is for: how the schedule's timing is said. */
export type TimingKind = "words" | "every" | "cron" | "triggers";

export type Form = {
  /** Editing one that is there (its name stays). */
  editing: boolean;
  name: string;
  prompt: string;
  folder: string;
  mode: string;
  model: string;
  timing: TimingKind;
  words: string;
  every: string;
  at: string;
  cron: string;
  guard: string;
  onlyIfChanges: boolean;
  hours: string;
  retries: string;
  retryDelay: string;
  timeout: string;
  overlap: "skip" | "queue";
  catchUp: "once" | "skip";
  dryFirst: boolean;
  /** Names or patterns, commas or lines: the tools its runs may use ("" for no limit). */
  tools: string;
  /** How long the keyboard and mouse were idle ("10m", "" for no condition). */
  idle: string;
  power: "any" | "ac" | "battery";
  /** One calendar window a line: "mon-fri 09:00-17:30". */
  windows: string;
  /** Dates, commas or lines: "2026-12-25", "03-21", "2027-03-20..2027-03-24". */
  holidays: string;
  ifUnmet: "skip" | "wait";
  triggers: TriggerRow[];
  actions: ActionRow[];
};

export function blank(folder: string): Form {
  return {
    editing: false,
    name: "",
    prompt: "",
    folder,
    mode: "plan",
    model: "",
    timing: "words",
    words: "every weekday at 9",
    every: "1d",
    at: "09:00",
    cron: "",
    guard: "",
    onlyIfChanges: false,
    hours: "",
    retries: "0",
    retryDelay: "",
    timeout: "",
    overlap: "skip",
    catchUp: "once",
    dryFirst: false,
    tools: "",
    idle: "",
    power: "any",
    windows: "",
    holidays: "",
    ifUnmet: "skip",
    triggers: [],
    actions: [],
  };
}

export function parseTrigger(text: string): TriggerRow | null {
  const t = text.trim();
  if (t === "signal") return { kind: "signal", arg: "" };
  if (t === "git:commit") return { kind: "commit", arg: "" };
  if (t === "git:tag") return { kind: "tag", arg: "" };
  if (t.startsWith("files:")) return { kind: "files", arg: t.slice(6) };
  if (t.startsWith("after:")) return { kind: "after", arg: t.slice(6) };
  if (t.startsWith("ci:")) return { kind: "ci", arg: t.slice(3) };
  if (t.startsWith("issue:")) return { kind: "issue", arg: t.slice(6) };
  return null;
}

export function triggerText(r: TriggerRow): string {
  switch (r.kind) {
    case "signal": return "signal";
    case "commit": return "git:commit";
    case "tag": return "git:tag";
    case "files": return `files:${r.arg.trim()}`;
    case "after": return `after:${r.arg.trim()}`;
    case "ci": return `ci:${r.arg.trim()}`;
    case "issue": return `issue:${r.arg.trim()}`;
  }
}

export function parseAction(text: string): ActionRow | null {
  const m = /^(success|failure|always):(run|prompt|write|notify|webhook|pr|chat)(?::([\s\S]*))?$/.exec(text.trim());
  return m ? { on: m[1] as ActionRow["on"], kind: m[2] as ActionKind, arg: m[3] ?? "" } : null;
}

export function actionText(r: ActionRow): string {
  const arg = r.arg.trim();
  return arg ? `${r.on}:${r.kind}:${arg}` : `${r.on}:${r.kind}`;
}

/** Seconds as the words the form's fields take ("5m"), or "" for none. */
export function secondsWords(s: number): string {
  if (!s) return "";
  if (s % 86400 === 0) return `${s / 86400}d`;
  if (s % 3600 === 0) return `${s / 3600}h`;
  if (s % 60 === 0) return `${s / 60}m`;
  return `${s}s`;
}

/** The form of a schedule that is there, to edit it. */
export function formOf(s: Schedule): Form {
  const timing: TimingKind = s.cron ? "cron" : s.every === 0 ? "triggers" : "every";
  return {
    editing: true,
    name: s.name,
    prompt: s.prompt,
    folder: s.folder,
    mode: s.mode,
    model: s.model ?? "",
    timing,
    words: s.cron_words ?? "",
    every: s.every ? secondsWords(s.every) : "1d",
    at: s.at ?? "09:00",
    cron: s.cron ?? "",
    guard: s.guard ?? "",
    onlyIfChanges: s.only_if_changes,
    hours: s.hours ?? "",
    retries: String(s.retries),
    retryDelay: secondsWords(s.retry_delay),
    timeout: secondsWords(s.timeout),
    overlap: s.overlap,
    catchUp: s.catch_up,
    dryFirst: s.dry_first,
    tools: (s.tools ?? []).join(", "),
    idle: secondsWords(s.idle ?? 0),
    power: s.power === "ac" || s.power === "battery" ? s.power : "any",
    windows: (s.windows ?? []).join("\n"),
    holidays: (s.holidays ?? []).join(", "),
    ifUnmet: s.if_unmet === "wait" ? "wait" : "skip",
    triggers: s.triggers.flatMap((t) => parseTrigger(t.text) ?? []),
    actions: s.actions.flatMap((a) => parseAction(a.text) ?? []),
  };
}

/** Why the form cannot be saved yet, in a sentence; null when it can be asked. The driver checks the rest. */
export function problem(f: Form): string | null {
  if (!f.name.trim()) return "It needs a name.";
  if (/[/\\]/.test(f.name) || f.name.trim().startsWith(".")) return "A name has no slash and does not start with a dot.";
  if (!f.prompt.trim()) return "Say what it does: the prompt.";
  if (!f.folder.trim()) return "Say which folder it runs in.";
  if (f.timing === "words" && !f.words.trim()) return "Say when it runs, like \"every weekday at 9\".";
  if (f.timing === "every" && !/^\d+\s*[smhd]$/.test(f.every.trim())) return "How often is like 30m, 2h or 1d.";
  if (f.timing === "every" && f.at.trim() && !/^([01]?\d|2[0-3]):[0-5]\d$/.test(f.at.trim())) return "The time of day is like 09:00.";
  if (f.timing === "cron" && f.cron.trim().split(/\s+/).length !== 5) return "A cron has five fields: minute hour day month weekday.";
  if (f.timing === "triggers" && f.triggers.length === 0) return "Add a trigger, or give it a time.";
  for (const t of f.triggers) {
    const k = TRIGGER_KINDS.find((x) => x.kind === t.kind);
    if (k?.needs && !t.arg.trim()) return `A trigger on ${k.label} needs its ${k.needs}.`;
  }
  for (const a of f.actions) {
    const k = ACTION_KINDS.find((x) => x.kind === a.kind);
    if (k?.needs && !a.arg.trim()) return `An action to ${k.label} needs its ${k.needs}.`;
  }
  if (f.retries.trim() && !/^\d+$/.test(f.retries.trim())) return "Retries is a number.";
  if (f.idle.trim() && !/^\d+\s*[smhd]$/.test(f.idle.trim())) return "The idle time is like 10m or 1h.";
  return null;
}

/** The parts of a field's text between the separators, trimmed, none empty. */
export function words(text: string, sep: RegExp): string[] {
  return text.split(sep).map((x) => x.trim()).filter((x) => x.length > 0);
}

/** The `schedule_save` the form asks for. */
export function messageOf(f: Form): Record<string, unknown> {
  const m: Record<string, unknown> = {
    type: "schedule_save",
    edit: f.editing,
    name: f.name.trim(),
    prompt: f.prompt.trim(),
    folder: f.folder.trim(),
    mode: f.mode,
    guard: f.guard.trim(),
    only_if_changes: f.onlyIfChanges,
    hours: f.hours.trim(),
    retries: Number(f.retries.trim() || "0"),
    retry_delay: f.retryDelay.trim(),
    timeout: f.timeout.trim(),
    overlap: f.overlap,
    catch_up: f.catchUp,
    dry_first: f.dryFirst,
    tools: words(f.tools, /[,\n]/),
    idle: f.idle.trim(),
    power: f.power === "any" ? "" : f.power,
    windows: words(f.windows, /\n/),
    holidays: words(f.holidays, /[,\n]/),
    if_unmet: f.ifUnmet,
    triggers: f.timing === "triggers" || f.triggers.length ? f.triggers.map(triggerText) : [],
    actions: f.actions.map(actionText),
  };
  if (f.model.trim()) m.model = f.model.trim();
  switch (f.timing) {
    case "words":
      m.when = f.words.trim();
      break;
    case "every":
      m.every = f.every.trim();
      if (f.at.trim()) m.at = f.at.trim();
      break;
    case "cron":
      m.cron = f.cron.trim();
      break;
    case "triggers":
      m.every = 0;
      break;
  }
  return m;
}

/** What the timing field asks the driver to preview: plain words, a cron, or an interval. */
export function previewOf(f: Form): Record<string, unknown> | null {
  switch (f.timing) {
    case "words":
      return f.words.trim() ? { type: "schedule_words", text: f.words.trim() } : null;
    case "cron":
      return f.cron.trim() ? { type: "schedule_words", cron: f.cron.trim() } : null;
    case "every":
      return /^\d+\s*[smhd]$/.test(f.every.trim()) ? { type: "schedule_words", every: f.every.trim(), at: f.at.trim() || undefined } : null;
    default:
      return null;
  }
}

/** One line a schedule's row says of its state. */
export function stateLine(s: Schedule): string {
  if (s.running) return "running now";
  if (!s.on) return "paused";
  if (s.held) return "its dry run was made: read it, then confirm";
  if (s.waiting) return `waiting: ${s.waiting}`;
  if (s.every === 0 && !s.cron) return "waits for a trigger";
  return `next ${s.next_words}`;
}

/** A run of `-p --keep-going`, as the driver lists it. */
export type KeptRun = { id: string; prompt: string; folder: string; session: string | null; state: string; alive: boolean; log: string | null };

/** The runs in a `kept_runs` message; none in one that is not whole. */
export function keptOf(m: { runs?: unknown }): KeptRun[] {
  const all = Array.isArray(m.runs) ? (m.runs as Partial<KeptRun>[]) : [];
  return all
    .filter((r) => typeof r?.id === "string")
    .map((r) => ({
      id: r.id!,
      prompt: (r.prompt ?? "").split("\n")[0],
      folder: r.folder ?? "",
      session: r.session ?? null,
      state: r.state ?? "",
      alive: r.alive === true,
      log: r.log ?? null,
    }));
}

/** What its button does: a dead one is kept from being started again. */
export function keptStop(r: KeptRun): string {
  return r.alive ? "Stop" : "Do not start again";
}

/** The honest word about when a run starts. */
export function lateness(resident: boolean): string {
  return resident
    ? "Schedules start on the minute while Code Arena is open. With it closed, the system's timer (code-arena schedule install) looks every 5 minutes, so a run may start up to 5 minutes late."
    : "Schedules run when the system's timer looks (every 5 minutes: code-arena schedule install), so a run may start up to 5 minutes late. While Code Arena is open they start on the minute.";
}

export type Past = {
  id: string;
  started: number;
  started_words: string;
  outcome: string;
  ok: boolean;
  failed: boolean;
  took_ms: number | null;
  prompt: number;
  completion: number;
  cost: number | null;
  tok_s: number | null;
  files: number | null;
  summary: string;
  dry: boolean;
  then: string[];
};

export type Trend = { runs: number; failed: number; avg_ms: number | null; avg_cost: number | null };

/** "12 s", "2 min 5 s". */
export function tookWords(ms: number | null): string {
  if (ms === null || ms === undefined) return "";
  const s = Math.ceil(ms / 1000);
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
}

export function tokensWords(n: number): string {
  return n >= 10000 ? `${Math.round(n / 1000)}k` : String(n);
}

/** What a past run's row says besides its outcome. */
export function pastLine(p: Past): string {
  const parts: string[] = [];
  if (p.took_ms !== null) parts.push(tookWords(p.took_ms));
  if (p.prompt + p.completion > 0) parts.push(`${tokensWords(p.prompt)} in, ${tokensWords(p.completion)} out`);
  if (p.tok_s !== null) parts.push(`${Math.round(p.tok_s)} tok/s`);
  if (p.cost !== null) parts.push(`cost ${p.cost.toFixed(4)}`);
  if (p.files !== null) parts.push(`${p.files} file${p.files === 1 ? "" : "s"} changed`);
  return parts.join(" · ");
}

export function trendLine(t: Trend): string {
  if (!t.runs) return "";
  const parts = [`${t.failed} of ${t.runs} runs failed (${Math.round((100 * t.failed) / t.runs)}%)`];
  if (t.avg_ms !== null) parts.push(`${tookWords(t.avg_ms)} on average`);
  if (t.avg_cost !== null) parts.push(`cost ${t.avg_cost.toFixed(4)} on average`);
  return parts.join(" · ");
}
