// What the Projects, Sessions and Tools views know of the driver, read from its lines. Pure: no Node, no VS Code.
//
// Only the few kinds below are parsed, and only after the same head test `protocol.ts` uses; every other line is
// passed over without being read. A field a driver does not send leaves the model as it was (an older driver says
// no `project`, so no project is ever asked for here).

import { changePrefix, parsedLine } from "./protocol";

const HEAD = 64;
const TYPE_RE = /^\{\s*(?:"to_face"\s*:\s*\d{1,9}\s*,\s*)?"type"\s*:\s*"([a-z_]+)"/;

const WATCHED = new Set(["state", "status", "projects", "sessions", "tools", "servers", "plugins", "hooks", "turn_start", "turn_end", "project_needed", "notice", "session_found", "tool_settings", "legacy_found", "legacy_done", "settings_changed"]);

/** The kind of a driver line when a view reads it, else null. */
export function watchedType(line: string): string | null {
  const m = TYPE_RE.exec(line.slice(0, HEAD));
  return m && WATCHED.has(m[1]) ? m[1] : null;
}

export type Kind = "gate" | "toolinfo" | "projects" | "sessions" | "tools" | "servers" | "plugins" | "hooks" | "mode" | "found" | "legacy";

/** What a line tells the views: which data changed, and what to ask the driver for again. */
export interface Update {
  changed: Set<Kind>;
  ask: Set<"projects" | "sessions" | "tools">;
}

export interface Named {
  id: string;
  name: string;
}
export interface ProjectItem extends Named {
  description: string;
  global: boolean;
  archived: boolean;
  mine: boolean;
}
export interface SessionItem {
  id: string;
  title: string;
  days: number;
  messages: number;
  chat: boolean;
  current: boolean;
  /** Brought over from the older .NET Code Arena (`code-arena import legacy`). */
  imported: boolean;
  /** What it does where that is worth saying: "working", "waiting for you", "interrupted"; empty for one that is idle, or a driver that does not say. */
  doing: string;
}
const DOING: Record<string, string> = { working: "working", waiting: "waiting for you", interrupted: "interrupted" };
/** Old chats waiting to be brought over: how many, the words to say, and whether the driver is offering them (`offer`: unasked). */
export interface LegacyOffer {
  count: number;
  said: string;
  offer: boolean;
}
export interface ToolGroup {
  id: string;
  title: string;
  description: string;
  on: boolean;
  locked: boolean;
  askFirst: boolean;
  functions: string[];
  /** How many of its tools the model in force is told by name only. */
  listed: number;
  loaded: boolean;
}
export interface ServerItem {
  name: string;
  title: string;
  state: "connecting" | "connected" | "unavailable" | "failed";
  tools: number;
  error: string | null;
}
export interface PluginItem {
  name: string;
  version: string;
  description: string;
  on: boolean;
}
export interface HookItem {
  event: string;
  command: string;
  from: string;
}
/** What one tool's settings say now (read only here): whether it is on, and how it asks. */
export interface ToolInfo {
  enabled: boolean;
  asks: string;
}
export interface Found {
  id: string;
  seq: number;
  text: string;
}

const str = (v: unknown, d = ""): string => (typeof v === "string" ? v : d);
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const obj = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);

function named(v: unknown): Named | null {
  const o = obj(v);
  return typeof o.id === "string" && o.id !== "" ? { id: o.id, name: str(o.name) || o.id } : null;
}

/** The permission modes, as the page's own picker lists them. */
export const MODES = ["ask", "auto-edit", "plan", "yolo"] as const;

/** The messages that start a model request; none is written to the driver while a project is held. */
export const REQUEST_TYPES = new Set(["send", "again", "goal_set", "goal_resume", "goal_next", "plan_review", "loop_add", "review_start", "inline_edit"]);

/** Said when a request is not sent for want of a project. */
export const GATE_TEXT = "Choose an Arena project first. Nothing is asked of Arena's models until this session is in one.";

const hookList = (v: unknown): HookItem[] =>
  arr(v).flatMap((x) => {
    const o = obj(x);
    return typeof o.event === "string" ? [{ event: o.event, command: str(o.command), from: str(o.from) }] : [];
  });

export class ViewModel {
  /** The driver says what the session's project is (an older one does not: then nothing is held back here). */
  gateKnown = false;
  needed = false;
  held = false;
  /** Held only because the driver refused (it says nothing of the project in `state`): let go at the next `state` or `status`. */
  private refusalHold = false;
  current: Named | null = null;
  projects: { items: ProjectItem[] | null; problem: string | null; suggested: string | null; canCreate: boolean } | null = null;
  sessions: SessionItem[] | null = null;
  found: { words: string; items: Found[] } | null = null;
  /** Chats of the older .NET Code Arena that wait to be brought over (null: none, or not said), and the words of the last report. */
  legacy: LegacyOffer | null = null;
  legacyDone: string | null = null;
  tools: ToolGroup[] | null = null;
  servers: ServerItem[] | null = null;
  plugins: PluginItem[] | null = null;
  hooks: { items: HookItem[]; waiting: HookItem[] } | null = null;
  toolInfo: Record<string, ToolInfo> = Object.create(null);
  mode = "";
  /** The model in force with the size of its window, and which of the listed models call no tools. */
  model = "";
  private size = 0;
  private toolless = new Set<string>();
  running = false;
  session = "";
  folder = "";
  /** What a change's path begins with for a file of the open folder (null: the driver does not say). */
  changePrefix: string | null = null;

  /** Forgets what a driver said (it ended; a new one is asked again). */
  reset(): void {
    Object.assign(this, new ViewModel());
  }

  /** What stands over the tools while the model in force calls none. */
  get noTools(): string | undefined {
    return this.toolless.has(this.model) ? `${this.model} calls no tools: none of these is used while it is the model.` : undefined;
  }

  /** The model as `state` and `status` say it: another one, or another window for it, is told more tools or fewer. A
   * status said during a turn has no window: the model it names is the next one, and takes over with the turn's end. */
  private modelField(m: Record<string, unknown>, u: Update): void {
    const size = num(obj(m.context).size);
    if (typeof m.model !== "string" || size === 0) return;
    if (this.model !== "" && (this.model !== m.model || this.size !== size)) u.ask.add("tools");
    this.model = m.model;
    this.size = size;
  }

  private modelsField(v: unknown): void {
    if (Array.isArray(v)) this.toolless = new Set(v.map(obj).filter((x) => x.tools === false).map((x) => str(x.id)));
  }

  /** Reads one line of the driver. */
  apply(line: string): Update {
    const u: Update = { changed: new Set(), ask: new Set() };
    const type = watchedType(line);
    const m = type === null ? null : parsedLine(line);
    if (type === null || m === null) return u;
    switch (type) {
      case "state":
        this.session = str(m.session, this.session);
        this.folder = str(m.root, this.folder);
        this.changePrefix = changePrefix(m.change_prefix);
        this.running = m.running === true;
        this.mode = str(m.mode, this.mode);
        this.projectField(m.project, u);
        this.modelsField(m.model_info);
        this.modelField(m, u);
        u.changed.add("mode");
        u.ask.add("sessions");
        if (obj(m.legacy_chats).said !== undefined && str(obj(m.legacy_chats).said) !== "") {
          const l = obj(m.legacy_chats);
          this.legacy = { count: num(l.count), said: str(l.said), offer: true };
          u.changed.add("legacy");
        }
        break;
      case "status":
        this.running = m.running === true;
        this.mode = str(m.mode, this.mode);
        this.projectField(m.project, u);
        this.modelField(m, u);
        u.changed.add("mode");
        break;
      case "settings_changed":
        this.modelsField(m.model_info);
        u.changed.add("mode");
        break;
      case "turn_start":
        this.running = true;
        break;
      case "turn_end":
        this.running = false;
        u.ask.add("sessions");
        break;
      case "project_needed":
        // The driver refused a request for want of a project: held. When it does not say its project in `state` the
        // hold is the refusal's alone, and the next `state` or `status` lets it go (a model or session switch).
        this.refusalHold = !this.gateKnown;
        this.needed = true;
        this.held = true;
        u.changed.add("gate");
        break;
      case "notice": {
        const of = str(m.of);
        if ((of === "project_set" || of === "project_new" || of === "project_put_session") && m.error !== true) u.ask.add("projects");
        break;
      }
      case "projects": {
        const items = Array.isArray(m.items) ? arr(m.items).flatMap((x) => this.project(x)) : null;
        this.projects = {
          items,
          problem: typeof m.problem === "string" ? m.problem : null,
          suggested: typeof m.suggested === "string" ? m.suggested : null,
          canCreate: m.can_create === true,
        };
        const was = [this.held, this.current?.id];
        if (m.current !== undefined) this.current = named(m.current);
        // The driver's own word wins; without it a project chosen means nothing is held.
        if (typeof m.held === "boolean") this.held = m.held;
        else if (this.current) this.held = false;
        if (this.held === false) this.refusalHold = false;
        if (was[0] !== this.held || was[1] !== this.current?.id) u.changed.add("gate");
        u.changed.add("projects");
        break;
      }
      case "sessions":
        this.sessions = arr(m.items).flatMap((x) => {
          const o = obj(x);
          return typeof o.id === "string" && o.id !== ""
            ? [{ id: o.id, title: str(o.title), days: num(o.days), messages: num(o.messages), chat: o.chat === true, current: o.current === true, imported: o.imported === true, doing: DOING[str(o.state)] ?? "" }]
            : [];
        });
        u.changed.add("sessions");
        break;
      case "legacy_found": {
        const said = str(m.said);
        this.legacy = num(m.count) > 0 && said ? { count: num(m.count), said, offer: m.offer === true } : null;
        u.changed.add("legacy");
        break;
      }
      case "legacy_done":
        this.legacy = null;
        this.legacyDone = str(m.said) || "The chats were brought over.";
        // The sessions brought over are in the list now.
        if (m.dry_run !== true && num(m.imported) > 0) u.ask.add("sessions");
        u.changed.add("legacy");
        break;
      case "session_found":
        this.found = {
          words: str(m.words),
          items: arr(m.items).flatMap((x) => {
            const o = obj(x);
            return typeof o.id === "string" ? [{ id: o.id, seq: num(o.seq), text: str(o.text) }] : [];
          }),
        };
        u.changed.add("found");
        break;
      case "tools":
        // The reply to one group's switch carries the whole list as well.
        this.tools = arr(m.groups).flatMap((x) => {
          const o = obj(x);
          return typeof o.id === "string"
            ? [
                {
                  id: o.id,
                  title: str(o.title) || o.id,
                  description: str(o.description),
                  on: o.on === true,
                  locked: o.locked === true,
                  askFirst: o.ask_first === true,
                  functions: arr(o.functions).filter((f): f is string => typeof f === "string"),
                  listed: num(o.listed),
                  loaded: o.loaded !== false,
                },
              ]
            : [];
        });
        u.changed.add("tools");
        break;
      case "servers":
        this.servers = arr(m.items).flatMap((x): ServerItem[] => {
          const o = obj(x);
          const state = o.state === "connected" || o.state === "unavailable" || o.state === "failed" ? o.state : "connecting";
          return typeof o.name === "string" ? [{ name: o.name, title: str(o.title) || o.name, state, tools: num(o.tools), error: typeof o.error === "string" ? o.error : null }] : [];
        });
        u.changed.add("servers");
        break;
      case "plugins":
        this.plugins = arr(m.items).flatMap((x) => {
          const o = obj(x);
          return typeof o.name === "string" ? [{ name: o.name, version: str(o.version), description: str(o.description), on: o.on === true }] : [];
        });
        u.changed.add("plugins");
        break;
      case "tool_settings":
        this.toolInfo = Object.create(null);
        for (const x of arr(m.tools)) {
          const o = obj(x);
          if (typeof o.name === "string") this.toolInfo[o.name] = { enabled: o.enabled !== false, asks: str(o.asks) };
        }
        u.changed.add("toolinfo");
        break;
      case "hooks":
        this.hooks = { items: hookList(m.items), waiting: hookList(m.waiting) };
        u.changed.add("hooks");
        break;
    }
    return u;
  }

  private project(x: unknown): ProjectItem[] {
    const o = obj(x);
    if (typeof o.id !== "string" || o.id === "") return [];
    return [{ id: o.id, name: str(o.name) || o.id, description: str(o.description), global: o.global === true, archived: o.archived === true, mine: o.mine === true }];
  }

  private projectField(v: unknown, u: Update): void {
    if (typeof v !== "object" || v === null || Array.isArray(v)) {
      // A driver that says nothing of the project: what a refusal held is let go, and nothing is ever held back here.
      if (this.refusalHold) {
        this.refusalHold = false;
        this.held = false;
        u.changed.add("gate");
      }
      return;
    }
    this.refusalHold = false;
    const p = obj(v);
    const next = { needed: p.needed === true, held: p.held === true, current: named(p.current) };
    if (!this.gateKnown || next.held !== this.held || next.needed !== this.needed || next.current?.id !== this.current?.id) u.changed.add("gate");
    this.gateKnown = true;
    this.needed = next.needed;
    this.held = next.held;
    this.current = next.current;
    if (this.needed && this.projects === null) u.ask.add("projects");
  }

  /** Why a line of this type from the page is not written to the driver; null when it may be. */
  gateRefusal(type: string): string | null {
    return this.held && REQUEST_TYPES.has(type) ? GATE_TEXT : null;
  }
}

/** Where a session sits in the list, by the days since it was worked in. */
export function dayGroup(days: number): { id: string; label: string } {
  if (days <= 0) return { id: "0", label: "Today" };
  if (days === 1) return { id: "1", label: "Yesterday" };
  if (days < 7) return { id: "2", label: "Earlier this week" };
  if (days < 31) return { id: "3", label: "Earlier this month" };
  return { id: "4", label: "Older" };
}

/** The commands of the editor's side that ask for an answer, a review or a diff (they too answer after a failed start). */
export const EDITOR_COMMAND_IDS = ["explain", "fix", "reviewChanges", "fixFinding", "dismissFinding", "showChanges", "editSelection", "acceptProposal", "rejectProposal", "changeProposalWords"];

/** The extension's commands for the three views (the fallback after a failed start answers each of them too). */
export const VIEW_COMMAND_IDS = [
  "chooseProject",
  "setProject",
  "newProject",
  "refreshProjects",
  "newSession",
  "resumeSession",
  "forkSession",
  "searchSessions",
  "refreshSessions",
  "importLegacy",
  "refreshTools",
  "chooseMode",
  "enableTool",
  "disableTool",
  "retryServer",
  "enablePlugin",
  "disablePlugin",
];
