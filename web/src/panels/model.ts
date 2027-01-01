// The feature panels' logic, with no page in it: which sections there are, the requests each one makes, how the driver's
// replies become the panels' data, and the checks a setting's input makes before it asks. `store.ts` keeps the data,
// `view.tsx` and the section files draw it. Only messages the driver already has are used (docs/editor-protocol.md).

export type SectionId = "settings" | "skills" | "memory" | "hooks" | "plugins" | "providers" | "servers" | "permissions";

/** The sections, in the order the list shows them; `icon` is a name `icons.ts` draws. */
export const SECTIONS: { id: SectionId; title: string; about: string; icon: string }[] = [
  { id: "settings", title: "Settings", about: "Every setting Code Arena has, with its words and where it comes from.", icon: "gear" },
  { id: "skills", title: "Skills", about: "The skills the model can use, by whose they are.", icon: "sparkle" },
  { id: "memory", title: "Memory", about: "What Code Arena remembers about you and this project.", icon: "book" },
  { id: "hooks", title: "Hooks", about: "Commands that run at set points of a turn, and whether the project's may.", icon: "plug" },
  { id: "plugins", title: "Plugins", about: "Plugins bring commands, skills, hooks and MCP servers.", icon: "extensions" },
  { id: "providers", title: "Providers and Accounts", about: "Your Arena account and the model providers you added.", icon: "account" },
  { id: "servers", title: "MCP Servers", about: "The servers that give the model more tools.", icon: "server" },
  { id: "permissions", title: "Permissions", about: "What may run without asking, the sandbox and the answer style.", icon: "shield" },
];

export function sectionOf(id: string): SectionId | null {
  return SECTIONS.some((s) => s.id === id) ? (id as SectionId) : null;
}

/** The key every request of the panels carries: a reply is taken as fresh state whatever key it has. */
export const KEY = "panel";

/** The driver lines a section asks for when it opens (and again to refresh it). */
export function requestsFor(id: SectionId): Record<string, unknown>[] {
  const k = (type: string, more: Record<string, unknown> = {}) => ({ type, key: `${KEY}:${id}`, ...more });
  switch (id) {
    case "settings":
      return [k("settings_schema")];
    case "skills":
      return [k("skills")];
    case "memory":
      return [k("memory")];
    case "hooks":
      return [k("hooks")];
    case "plugins":
      return [k("plugins")];
    case "providers":
      return [k("account"), k("providers")];
    case "servers":
      return [k("servers")];
    case "permissions":
      return [k("permissions"), k("output_styles"), k("sandbox")];
  }
}

// ---------------------------------------------------------------------------------------------------------------
// What the driver says, as the panels hold it.

export type Entry = {
  key: string;
  kind: string;
  enum: string[] | null;
  min: number | null;
  max: number | null;
  default: unknown;
  description: string;
  section: string;
  scope: "user" | "project" | "language";
  env: string | null;
  value: unknown;
  source: string;
  written: Record<string, unknown>;
  in: string[];
  locked: string | null;
};

export type Skill = {
  name: string;
  description: string;
  origin: string;
  path?: string;
  open: { project?: string; user?: string } | null;
  /** Turned off (`skills-off.txt`): the model does not know it. Listed all the same, to be turned on again. */
  off?: boolean;
  off_project?: boolean;
  off_yours?: boolean;
};
export type SkillGroup = { id: string; title: string; skills: Skill[] };
export type MemoryItem = { n: number; text: string; kind: string; where: string; pinned: boolean; own: boolean };
export type Hook = { event: string; command: string; from: string };
export type Plugin = {
  name: string;
  version: string;
  description: string;
  parts?: string;
  on: boolean;
  yours: boolean;
  project: boolean;
  servers: { name: string; run: string }[];
  skills: number | string[];
  commands: number | string[];
  agents: number | string[];
  hooks: number | string[];
};
export type Provider = { name: string; kind: string; url: string; key: "here" | "env" | "none"; key_env?: string; models: string[]; more: number };
export type KnownProvider = { name: string; kind: string; url: string; key_env: string; about: string };
export type Server = { name: string; title: string; url: string; state: string; tools: number; error: string | null; next_try: number | null; protocol: string | null; needs_sign_in?: boolean };
export type Rule = { rule: string; allow: boolean };
export type Account = { signed_in: boolean; name?: string; user?: string; host?: string; url?: string; admin?: boolean; problem?: string };

/** A line the panels say about the last change they asked for. */
export type Said = { of: string; text: string; error: boolean };

export type Data = {
  settings: { known: boolean; entries: Entry[]; problems: string[]; files: Record<string, string> };
  skills: { known: boolean; groups: SkillGroup[]; can_arena: boolean; builtin: boolean };
  memory: { known: boolean; online: boolean; signed_in: boolean; denied: boolean; project: string; notebook: string | null; items: MemoryItem[] };
  hooks: { known: boolean; items: Hook[]; trusted: boolean | null; waiting: Hook[]; digest: string };
  plugins: { known: boolean; items: Plugin[] };
  providers: { known: boolean; allowed: boolean; items: Provider[]; known_list: KnownProvider[] };
  account: Account | null;
  servers: { known: boolean; items: Server[] };
  permissions: { known: boolean; rules: Rule[]; styles: { name: string; description: string; from: string }[]; current: string; sandbox: { on: boolean; text: string[] } | null };
  /** The last word on a change: a notice naming the message it answers. */
  said: Said | null;
  /** The message kinds kept for the end of the turn (`deferred`), so the panel says it is waiting. */
  waiting: string[];
  /** The last `setting_kept` and `setting_refused`. */
  setting: { key: string; ok: boolean; error: string } | null;
  provider: { name: string; ok: boolean; error: string; removed: boolean } | null;
  made: { name: string; scope: string; error: string; open: Skill["open"] } | null;
  /** A file of the person's (a SKILL.md, settings.json) that an editor is open on. */
  file: { name: string; text: string; modified: number; error: string; saved: boolean; loading: boolean } | null;
};

/**
 * The `skill_off` messages that switch a skill: off, for where the skill lives (a project's own in the project, the
 * rest for every project); on, for every place that has it off.
 */
export function switchMessages(s: Skill, group: string, on: boolean): Record<string, unknown>[] {
  if (!on) return [{ type: "skill_off", name: s.name, scope: group === "project" ? "project" : "yours", off: true }];
  const scopes = [s.off_project ? "project" : "", s.off_yours ? "yours" : ""].filter(Boolean);
  return (scopes.length ? scopes : [group === "project" ? "project" : "yours"]).map((scope) => ({ type: "skill_off", name: s.name, scope, off: false }));
}

export function empty(): Data {
  return {
    settings: { known: false, entries: [], problems: [], files: {} },
    skills: { known: false, groups: [], can_arena: false, builtin: true },
    memory: { known: false, online: false, signed_in: false, denied: false, project: "", notebook: null, items: [] },
    hooks: { known: false, items: [], trusted: null, waiting: [], digest: "" },
    plugins: { known: false, items: [] },
    providers: { known: false, allowed: true, items: [], known_list: [] },
    account: null,
    servers: { known: false, items: [] },
    permissions: { known: false, rules: [], styles: [], current: "", sandbox: null },
    said: null,
    waiting: [],
    setting: null,
    provider: null,
    made: null,
    file: null,
  };
}

/** The messages a change answers with a `notice` the panels show (the others' notices belong to the thread). */
const PANEL_NOTICES = new Set([
  "memory_remember",
  "memory_forget",
  "hooks_trust",
  "plugin_set",
  "plugin_install",
  "plugin_remove",
  "permission_set",
  "output_style_set",
]);

/** The messages the panels send, whose `deferred` and `refused` answers they take. */
const PANEL_KINDS = new Set([...PANEL_NOTICES, "provider_add", "provider_remove", "set_setting", "skill_new"]);

const arr = <T>(v: unknown): T[] => (Array.isArray(v) ? (v as T[]) : []);
const str = (v: unknown, d = ""): string => (typeof v === "string" ? v : d);

/** What a driver message changes in the data: the parts it replaces, whatever `key` it carries; none for another message. */
export function patchOf(m: any, was: Data): Partial<Data> | null {
  if (typeof m !== "object" || m === null || typeof m.type !== "string") return null;
  switch (m.type) {
    case "settings_schema":
      return { settings: { known: true, entries: arr<Entry>(m.entries), problems: arr<string>(m.problems).map(String), files: m.files ?? {} } };
    case "skills":
      return { skills: { known: true, groups: arr<SkillGroup>(m.groups), can_arena: m.can_arena === true, builtin: m.builtin !== false } };
    case "skill_off":
      return m.error ? { said: { of: "skill_off", text: str(m.error), error: true } } : { said: null };
    case "skill_made":
      return { made: { name: str(m.name), scope: str(m.scope), error: str(m.error), open: m.open ?? null } };
    case "memory":
      return {
        memory: {
          known: true,
          online: m.online === true,
          signed_in: m.signed_in === true,
          denied: m.denied === true,
          project: str(m.project),
          notebook: typeof m.notebook === "string" ? m.notebook : null,
          items: arr<MemoryItem>(m.items),
        },
      };
    case "hooks":
      return {
        hooks: {
          known: true,
          items: arr<Hook>(m.items),
          trusted: typeof m.trusted === "boolean" ? m.trusted : null,
          waiting: arr<Hook>(m.waiting),
          digest: str(m.digest),
        },
      };
    case "plugins":
      return { plugins: { known: true, items: arr<Plugin>(m.items) } };
    case "providers":
      return { providers: { known: true, allowed: m.allowed !== false, items: arr<Provider>(m.items), known_list: arr<KnownProvider>(m.known) } };
    case "provider_added":
      return { provider: { name: str(m.name), ok: m.ok === true, error: str(m.error), removed: false }, waiting: was.waiting.filter((w) => w !== "provider_add") };
    case "provider_removed":
      return { provider: { name: str(m.name), ok: m.ok === true, error: str(m.error), removed: true }, waiting: was.waiting.filter((w) => w !== "provider_remove") };
    case "account":
      return { account: { signed_in: m.signed_in === true, name: str(m.name), user: str(m.user), host: str(m.host), url: str(m.url), admin: m.admin === true, problem: str(m.problem) } };
    case "servers":
      return { servers: { known: true, items: arr<Server>(m.items) } };
    case "permissions":
      return { permissions: { ...was.permissions, known: true, rules: arr<Rule>(m.rules) } };
    case "output_styles":
      return { permissions: { ...was.permissions, known: true, styles: arr(m.items), current: str(m.current) } };
    case "sandbox":
      return { permissions: { ...was.permissions, known: true, sandbox: { on: m.on === true, text: arr<string>(m.text).map(String) } } };
    case "setting_kept":
      return { setting: { key: str(m.key), ok: true, error: "" }, waiting: was.waiting.filter((w) => w !== "set_setting") };
    case "setting_refused":
      return { setting: { key: str(m.key), ok: false, error: str(m.error, "Not kept.") }, waiting: was.waiting.filter((w) => w !== "set_setting") };
    case "notice":
      return typeof m.of === "string" && PANEL_NOTICES.has(m.of) ? { said: { of: m.of, text: str(m.text), error: m.error === true }, waiting: was.waiting.filter((w) => w !== m.of) } : null;
    case "deferred":
      return typeof m.of === "string" && PANEL_KINDS.has(m.of) ? { waiting: [...was.waiting.filter((w) => w !== m.of), m.of] } : null;
    case "refused":
      return typeof m.of === "string" && PANEL_KINDS.has(m.of) ? { said: { of: m.of, text: str(m.reason, "Wait for the turn to end."), error: true } } : null;
    case "user_file":
      // Only the file an editor was opened on: the driver says settings.json again whenever it changes on disk.
      return was.file && m.name === was.file.name
        ? { file: { name: was.file.name, text: str(m.text), modified: Number(m.modified) || 0, error: str(m.error), saved: false, loading: false } }
        : null;
    case "saved_user":
      return was.file && m.name === was.file.name
        ? { file: { ...was.file, modified: Number(m.modified) || was.file.modified, error: str(m.error), saved: !m.error, loading: false } }
        : null;
    default:
      return null;
  }
}

// ---------------------------------------------------------------------------------------------------------------
// Settings: search, groups, input.

/** The entries the words match (every word, in the key, the description or the section), grouped by section. */
export function groupSettings(entries: Entry[], query: string): { section: string; entries: Entry[] }[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const by = new Map<string, Entry[]>();
  for (const e of entries) {
    const hay = `${e.key} ${e.description} ${e.section}`.toLowerCase();
    if (!words.every((w) => hay.includes(w))) continue;
    const name = e.section || "Other";
    by.set(name, [...(by.get(name) ?? []), e]);
  }
  return [...by.entries()].sort((a, b) => a[0].localeCompare(b[0])).map(([section, list]) => ({ section, entries: list }));
}

/** A setting's title as the window says it: `workbench.editor.enablePreview` is "Workbench › Editor" and "Enable Preview". */
export function titleOf(key: string): [category: string, name: string] {
  const parts = key.split(".").map((p) => (p.charAt(0).toUpperCase() + p.slice(1)).replace(/([a-z0-9])([A-Z])/g, "$1 $2"));
  return [parts.slice(0, -1).join(" › "), parts.at(-1)!];
}

export type Layer = "user" | "project";

/** Whether this setting can be changed in the form: not an object, not locked by the edition or a managed policy. */
export function editable(e: Entry): boolean {
  return e.kind !== "object" && !e.locked;
}

/** Whether a layer can hold the setting (a project's file cannot hold one that is yours alone). */
export function layerAllowed(e: Entry, layer: Layer): boolean {
  return layer === "user" || e.scope !== "user";
}

/** The value the form shows for a layer: what that file holds, else the value in force. */
export function shown(e: Entry, layer: Layer): unknown {
  return Object.prototype.hasOwnProperty.call(e.written, layer) ? e.written[layer] : e.value;
}

export function modified(e: Entry): boolean {
  return e.in.length > 0;
}

/** A value as the words under a setting say it. */
export function say(v: unknown): string {
  if (v === null || v === undefined) return "none";
  if (typeof v === "string") return v === "" ? "empty" : v;
  if (Array.isArray(v)) return v.length ? v.join(", ") : "none";
  return JSON.stringify(v);
}

/** Where the value in force comes from, in words. */
export function sourceWords(source: string): string {
  if (source === "default") return "default";
  if (source === "user") return "your settings";
  if (source === "project") return "this project";
  if (source === "workspace") return "this folder's .vscode/settings.json";
  if (source === "flag") return "the command line";
  if (source === "managed") return "your organization";
  if (source.startsWith("env:")) return `the variable ${source.slice(4)}`;
  return source;
}

export type Parsed = { ok: true; value: unknown } | { ok: false; error: string };

/** What a text field's words mean for the setting's kind, with the checks the driver makes (it refuses the rest again). */
export function parseInput(e: Entry, text: string): Parsed {
  const t = text.trim();
  switch (e.kind) {
    case "string":
      return { ok: true, value: text };
    case "integer":
    case "number": {
      if (t === "" || !Number.isFinite(Number(t))) return { ok: false, error: "A number is needed." };
      const n = Number(t);
      if (e.kind === "integer" && !Number.isInteger(n)) return { ok: false, error: "A whole number is needed." };
      if (e.min !== null && n < e.min) return { ok: false, error: `At least ${e.min}.` };
      if (e.max !== null && n > e.max) return { ok: false, error: `At most ${e.max}.` };
      return { ok: true, value: n };
    }
    case "string_list":
      return { ok: true, value: text.split("\n").map((l) => l.trim()).filter(Boolean) };
    case "number_list": {
      const parts = t.split(/[\s,]+/).filter(Boolean);
      const nums = parts.map(Number);
      if (nums.some((n) => !Number.isFinite(n))) return { ok: false, error: "Numbers, separated by commas." };
      return { ok: true, value: nums };
    }
    case "bool_or": {
      if (t === "true") return { ok: true, value: true };
      if (t === "false") return { ok: true, value: false };
      if (e.enum?.includes(t)) return { ok: true, value: t };
      return { ok: false, error: "Not one of the choices." };
    }
    case "enum":
      return e.enum?.includes(t) ? { ok: true, value: t } : { ok: false, error: "Not one of the choices." };
    default:
      return { ok: false, error: "Edit this one in settings.json." };
  }
}

/** A value as a text field holds it. */
export function inputText(e: Entry, v: unknown): string {
  if (Array.isArray(v)) return e.kind === "string_list" ? v.join("\n") : v.join(", ");
  if (v === null || v === undefined) return "";
  return String(v);
}

export type Decision = { do: "send"; value: unknown } | { do: "error"; error: string } | { do: "none" };

/**
 * What leaving or changing a field does: nothing when the words are the ones it shows already (so tabbing through a
 * form writes no file), the check's words when they do not make a value, else the value to keep.
 */
export function decide(e: Entry, current: unknown, text: string): Decision {
  if (text === inputText(e, current)) return { do: "none" };
  const p = parseInput(e, text);
  if (!p.ok) return { do: "error", error: p.error };
  return JSON.stringify(p.value) === JSON.stringify(current) ? { do: "none" } : { do: "send", value: p.value };
}

/** The request that keeps a setting (a null value forgets it in that layer's file). */
export function setRequest(key: string, value: unknown, layer: Layer): Record<string, unknown> {
  return { type: "set_setting", key, value, where: layer };
}

// ---------------------------------------------------------------------------------------------------------------
// Memory: an edit is a remember, then a forget of the old one once the list says where it now is.

export const MEMORY_MOST = 500;

export type Edit = { old: string; text: string; project: boolean; stage: "remembering" | "listing" } | null;

export function memoryCheck(text: string): string | null {
  const t = text.trim();
  if (!t) return "Nothing to remember.";
  if ([...t].length > MEMORY_MOST) return `A memory is at most ${MEMORY_MOST} characters.`;
  return null;
}

/** The next step of an edit given what the driver said: the request to send, the edit left, and whether it ended. */
export function editStep(edit: Edit, m: any): { send: Record<string, unknown> | null; edit: Edit } {
  if (!edit) return { send: null, edit };
  if (m?.type === "notice" && m.of === "memory_remember") {
    // A refusal ends it with the old one kept; anything else waits for the list that follows.
    return m.error === true ? { send: null, edit: null } : { send: null, edit: { ...edit, stage: "listing" } };
  }
  if (m?.type === "refused" && m.of === "memory_remember") return { send: null, edit: null };
  if (m?.type === "memory" && edit.stage === "listing") {
    const at = arr<MemoryItem>(m.items).find((i) => i.own && i.text === edit.old);
    if (!at || edit.old === edit.text) return { send: null, edit: null };
    return { send: { type: "memory_forget", n: at.n, text: edit.old, key: `${KEY}:memory` }, edit: null };
  }
  return { send: null, edit };
}

export function whereWords(w: string): string {
  return w === "person" ? "Yours" : w === "project" ? "This project" : w === "company" ? "Company" : w;
}

// ---------------------------------------------------------------------------------------------------------------
// The other sections' small words.

export function serverState(s: Server): string {
  switch (s.state) {
    case "connected":
      return s.tools === 1 ? "Connected, 1 tool" : `Connected, ${s.tools} tools`;
    case "connecting":
      return "Connecting";
    case "unavailable":
      return "Not reachable";
    case "failed":
      // Nothing is broken: its error says the command that signs in.
      return s.needs_sign_in ? "Needs sign-in" : "Failed";
    default:
      return s.state;
  }
}

/** The part count of a plugin ("2 skills, 1 hook"), from what the driver listed as counts or names. */
export function partsOf(p: Plugin): string {
  if (typeof p.parts === "string" && p.parts) return p.parts;
  const n = (v: number | string[]) => (Array.isArray(v) ? v.length : Number(v) || 0);
  const parts: [string, number][] = [
    ["skill", n(p.skills)],
    ["command", n(p.commands)],
    ["agent", n(p.agents)],
    ["hook", n(p.hooks)],
    ["MCP server", p.servers?.length ?? 0],
  ];
  const said = parts.filter(([, c]) => c > 0).map(([w, c]) => `${c} ${w}${c === 1 ? "" : "s"}`);
  return said.length ? said.join(", ") : "nothing to run";
}

/** Whether a plugin's MCP servers or hooks run commands on this computer, which the install confirm says. */
export function installWarning(source: string): string {
  const where = /^[a-z][a-z0-9+.-]*:\/\/|^git@/i.test(source.trim()) ? "downloaded from that address" : "read from that folder";
  return `A plugin is ${where} and may bring commands, hooks and servers that run on this computer. Install it only if you trust it.`;
}

/** The lines the hooks trust asks about, one per command, for the confirm to list. */
export function waitingLines(h: Hook[]): string[] {
  return h.map((x) => `${x.event}: ${x.command}`);
}

/** The key's words for a provider row: where it comes from, never the key. */
export function keyWords(p: Provider): string {
  if (p.key === "here") return "Key kept on this computer";
  if (p.key === "env") return `Key read from ${p.key_env ?? "a variable"}`;
  return p.key_env ? `No key (set ${p.key_env} or add one)` : "No key";
}

/** The provider add form's request; the key travels as `api_key`, the only field a reply never echoes. */
export function providerRequest(name: string, url: string, kind: string, apiKey: string): Record<string, unknown> {
  const m: Record<string, unknown> = { type: "provider_add", name: name.trim() };
  if (url.trim()) m.url = url.trim();
  if (kind) m.kind = kind;
  if (apiKey) m.api_key = apiKey;
  return m;
}

export function providerProblem(name: string, url: string, known: KnownProvider[]): string | null {
  const n = name.trim();
  if (!n) return "A name is needed.";
  if (!/^[A-Za-z0-9._-]+$/.test(n)) return "A name has letters, digits, dots, dashes and underscores only.";
  if (!known.some((k) => k.name === n) && !url.trim()) return "An address is needed for a provider that is not a known one.";
  return null;
}

/** A skill's name as `skill_new` takes it (lower-case letters, digits, dash, underscore). */
export function skillNameProblem(name: string): string | null {
  const n = name.trim();
  if (!n) return "A name is needed.";
  if (!/^[a-z0-9][a-z0-9_-]{0,63}$/.test(n)) return "Lower-case letters, digits, dashes and underscores, starting with a letter or digit.";
  return null;
}

/** The files of the person's that the panels edit in place: a skill of theirs, or their settings.json (hooks, MCP servers). */
export function editableFile(name: string): boolean {
  return name === "settings.json" || /^skills\/[a-z0-9][a-z0-9_-]*\/SKILL\.md$/.test(name);
}

/** The user-file name a skill opens as, when it is one of the person's own; none otherwise. */
export function userFileOf(s: Skill): string | null {
  return s.open && typeof s.open.user === "string" ? s.open.user : null;
}

/** The project path a skill opens as in the editor, when it is the project's own. */
export function projectPathOf(s: Skill): string | null {
  return s.open && typeof s.open.project === "string" ? s.open.project : null;
}
