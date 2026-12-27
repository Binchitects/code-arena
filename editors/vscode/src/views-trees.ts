// The nodes of the three tree views, and how each is drawn: native tree items with codicons, no custom drawing.
import type * as VS from "vscode";
import { HookItem, PluginItem, ProjectItem, ServerItem, SessionItem, ToolGroup, ViewModel, dayGroup } from "./views-model";

export type ProjectNode =
  | { k: "folder" }
  | { k: "group" }
  | { k: "project"; p: ProjectItem }
  | { k: "note"; text: string };

export type SessionNode = { k: "day"; id: string; label: string; items: SessionItem[] } | { k: "session"; s: SessionItem };

export type ToolNode =
  | { k: "mode" }
  | { k: "cat"; id: "builtin" | "servers" | "groups" | "plugins" | "hooks" | "waiting" }
  | { k: "group"; g: ToolGroup }
  | { k: "server"; s: ServerItem; g?: ToolGroup }
  | { k: "fn"; name: string; group: string }
  | { k: "plugin"; p: PluginItem }
  | { k: "hook"; h: HookItem; waiting: boolean; i: number }
  | { k: "note"; text: string };

/** What each permission mode lets the agent do without asking, in the words of the chat's own picker. */
export const MODE_WORDS: Record<string, string> = {
  ask: "Asks before it changes a file or runs a command.",
  "auto-edit": "Changes files without asking; asks before it runs a command.",
  plan: "Only reads and plans; changes nothing.",
  yolo: "Runs everything without asking.",
};

type Api = typeof VS;

const mk = (vs: Api, label: string, icon: string, collapsible: VS.TreeItemCollapsibleState = vs.TreeItemCollapsibleState.None): VS.TreeItem => {
  const t = new vs.TreeItem(label, collapsible);
  t.iconPath = new vs.ThemeIcon(icon);
  return t;
};

const plural = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

export function projectRoots(m: ViewModel): ProjectNode[] {
  // Held: the tree is empty, so the view's welcome content (and its Choose Project button) is what shows.
  if (m.held) return [];
  const out: ProjectNode[] = [{ k: "folder" }];
  const p = m.projects;
  if (p?.items && p.items.length > 0) out.push({ k: "group" });
  else if (p?.items) out.push({ k: "note", text: "No Arena projects yet. Use New Project." });
  else if (p?.problem) out.push({ k: "note", text: p.problem });
  return out;
}

export function projectKids(m: ViewModel, n: ProjectNode): ProjectNode[] {
  if (n.k !== "group") return [];
  return (m.projects?.items ?? []).map((p) => ({ k: "project", p }));
}

export function projectItem(vs: Api, m: ViewModel, folderName: string, n: ProjectNode): VS.TreeItem {
  switch (n.k) {
    case "folder": {
      const t = mk(vs, folderName || "Workspace folder", "folder-opened");
      t.id = "folder";
      t.description = "workspace folder";
      t.tooltip = "Code Arena works in this folder. The agent reads and changes files only here.";
      return t;
    }
    case "group": {
      const t = mk(vs, "Arena projects", "organization", vs.TreeItemCollapsibleState.Expanded);
      t.id = "arena-projects";
      t.description = plural(m.projects?.items?.length ?? 0, "project", "projects");
      return t;
    }
    case "project": {
      const here = m.current?.id === n.p.id;
      const t = mk(vs, n.p.name, here ? "check" : n.p.global ? "globe" : "project");
      t.id = `project:${n.p.id}`;
      t.description = [here ? "current" : "", n.p.archived ? "archived" : "", m.projects?.suggested === n.p.id && !here ? "suggested for this folder" : ""].filter(Boolean).join(", ");
      t.tooltip = n.p.description || n.p.name;
      t.contextValue = here ? "projectCurrent" : "project";
      if (!here) t.command = { command: "codeArena.setProject", title: "Use This Project", arguments: [n.p.id] };
      return t;
    }
    case "note": {
      const t = mk(vs, n.text, "info");
      t.tooltip = n.text;
      return t;
    }
  }
}

export function sessionRoots(m: ViewModel): SessionNode[] {
  const by = new Map<string, SessionNode & { k: "day" }>();
  for (const s of m.sessions ?? []) {
    const g = dayGroup(s.days);
    let d = by.get(g.id);
    if (!d) by.set(g.id, (d = { k: "day", id: g.id, label: g.label, items: [] }));
    d.items.push(s);
  }
  return [...by.values()].sort((a, b) => Number(a.id) - Number(b.id));
}

export function sessionKids(n: SessionNode): SessionNode[] {
  return n.k === "day" ? n.items.map((s) => ({ k: "session", s })) : [];
}

export function sessionItem(vs: Api, n: SessionNode): VS.TreeItem {
  if (n.k === "day") {
    const t = mk(vs, n.label, "calendar", vs.TreeItemCollapsibleState.Expanded);
    t.id = `day:${n.id}`;
    t.description = String(n.items.length);
    return t;
  }
  const s = n.s;
  const title = s.title.trim() || (s.messages === 0 ? "New session" : "Untitled session");
  const t = mk(vs, title, s.current ? "check" : s.chat ? "comment-discussion" : "comment");
  t.id = `session:${s.id}`;
  t.description = [s.current ? "current" : "", s.doing, s.messages > 0 ? plural(s.messages, "message", "messages") : "", s.imported ? "older Code Arena" : ""].filter(Boolean).join(", ");
  t.tooltip = `${title}\n${s.chat ? "Kept with a chat in Arena.\n" : ""}${s.imported ? "Brought over from the older Code Arena (.NET).\n" : ""}${s.current ? "The session open in the chat." : "Click to resume it."}`;
  t.contextValue = s.current ? "sessionCurrent" : "session";
  if (!s.current) t.command = { command: "codeArena.resumeSession", title: "Resume Session", arguments: [s.id] };
  return t;
}

/** The server a group is the tools of (an MCP server's group is named as it). */
const serverOf = (m: ViewModel, g: ToolGroup): ServerItem | undefined => m.servers?.find((s) => s.name === g.id);

export function toolRoots(m: ViewModel): ToolNode[] {
  const out: ToolNode[] = [{ k: "mode" }];
  const groups = m.tools ?? [];
  if (groups.some((g) => g.locked)) out.push({ k: "cat", id: "builtin" });
  if ((m.servers?.length ?? 0) > 0) out.push({ k: "cat", id: "servers" });
  if (groups.some((g) => !g.locked && !serverOf(m, g))) out.push({ k: "cat", id: "groups" });
  if ((m.plugins?.length ?? 0) > 0) out.push({ k: "cat", id: "plugins" });
  if ((m.hooks?.items.length ?? 0) > 0) out.push({ k: "cat", id: "hooks" });
  if ((m.hooks?.waiting.length ?? 0) > 0) out.push({ k: "cat", id: "waiting" });
  return out;
}

export function toolKids(m: ViewModel, n: ToolNode): ToolNode[] {
  const groups = m.tools ?? [];
  switch (n.k) {
    case "cat":
      switch (n.id) {
        case "builtin":
          return groups.filter((g) => g.locked).flatMap((g) => g.functions.map((name): ToolNode => ({ k: "fn", name, group: g.id })));
        case "servers":
          return (m.servers ?? []).map((s): ToolNode => ({ k: "server", s, g: groups.find((g) => g.id === s.name) }));
        case "groups":
          return groups.filter((g) => !g.locked && !serverOf(m, g)).map((g): ToolNode => ({ k: "group", g }));
        case "plugins":
          return (m.plugins ?? []).map((p): ToolNode => ({ k: "plugin", p }));
        case "hooks":
          return (m.hooks?.items ?? []).map((h, i): ToolNode => ({ k: "hook", h, waiting: false, i }));
        case "waiting":
          return (m.hooks?.waiting ?? []).map((h, i): ToolNode => ({ k: "hook", h, waiting: true, i }));
      }
      return [];
    case "group":
      return n.g.functions.map((name): ToolNode => ({ k: "fn", name, group: n.g.id }));
    case "server":
      return (n.g?.functions ?? []).map((name): ToolNode => ({ k: "fn", name, group: n.g!.id }));
    default:
      return [];
  }
}

const CATEGORY: Record<string, { label: string; icon: string; tip: string }> = {
  builtin: { label: "Built-in tools", icon: "tools", tip: "The tools Code Arena has itself. They are always on." },
  servers: { label: "MCP servers", icon: "server-environment", tip: "Tool servers the session connects to." },
  groups: { label: "Other tool groups", icon: "extensions", tip: "Groups of tools that are not an MCP server, such as the Arena project's." },
  plugins: { label: "Plugins", icon: "plug", tip: "Plugins add commands, agents, hooks and tool servers." },
  hooks: { label: "Hooks", icon: "zap", tip: "Commands that run at a point of the session. Read only here." },
  waiting: { label: "Hooks waiting for trust", icon: "shield", tip: "The project's own hooks do not run until they are trusted. Trust them in Code Arena's chat." },
};

const ASKS: Record<string, string> = { ask: "asks first", allow: "never asks", never: "only reads", mode: "as the mode says" };

const SERVER_ICON: Record<string, string> = { connected: "pass", connecting: "sync~spin", unavailable: "warning", failed: "error" };

export function toolItem(vs: Api, m: ViewModel, n: ToolNode): VS.TreeItem {
  const col = vs.TreeItemCollapsibleState;
  switch (n.k) {
    case "mode": {
      const t = mk(vs, "Permission mode", "shield");
      t.id = "mode";
      t.description = m.mode || "not known yet";
      t.tooltip = `${MODE_WORDS[m.mode] ?? "The driver has not said its mode yet."}\nClick to change it.`;
      t.command = { command: "codeArena.chooseMode", title: "Set Permission Mode" };
      return t;
    }
    case "cat": {
      const c = CATEGORY[n.id];
      const t = mk(vs, c.label, c.icon, n.id === "builtin" || n.id === "waiting" ? col.Collapsed : col.Expanded);
      t.id = `cat:${n.id}`;
      t.tooltip = c.tip;
      return t;
    }
    case "group": {
      const t = mk(vs, n.g.title, n.g.on ? "pass" : "circle-slash", n.g.functions.length > 0 ? col.Collapsed : col.None);
      t.id = `group:${n.g.id}`;
      t.description = [n.g.on ? "on" : "off", n.g.loaded ? plural(n.g.functions.length, "tool", "tools") : "joins with the next message", n.g.on && n.g.listed > 0 ? `${n.g.listed} by name` : "", n.g.askFirst ? "asks first" : ""].filter(Boolean).join(", ");
      t.tooltip = [n.g.description || n.g.title, n.g.on && n.g.listed > 0 ? `The model is told ${n.g.listed} of ${n.g.functions.length} by name only and loads them when it needs them.` : ""].filter(Boolean).join("\n");
      t.contextValue = n.g.locked ? "toolLocked" : n.g.on ? "toolOn" : "toolOff";
      return t;
    }
    case "server": {
      const failed = n.s.state === "failed" || n.s.state === "unavailable";
      const t = mk(vs, n.s.title, SERVER_ICON[n.s.state], n.g && n.g.functions.length > 0 ? col.Collapsed : col.None);
      t.id = `server:${n.s.name}`;
      t.description = [n.s.state, n.g ? (n.g.on ? "on" : "off") : "", n.s.state === "connected" ? plural(n.s.tools, "tool", "tools") : ""].filter(Boolean).join(", ");
      t.tooltip = n.s.error ? `${n.s.title}\n${n.s.error}` : n.g?.description || n.s.title;
      t.contextValue = [n.g && !n.g.locked ? (n.g.on ? "toolOn" : "toolOff") : "", failed ? "serverRetry" : ""].filter(Boolean).join(" ");
      return t;
    }
    case "fn": {
      // What the tool's own settings say, read only: a tool turned off by them, and how it asks.
      const info = m.toolInfo[n.name];
      const t = mk(vs, n.name, info && !info.enabled ? "circle-slash" : "symbol-method");
      t.id = `fn:${n.group}:${n.name}`;
      if (info) t.description = [info.enabled ? "" : "off", ASKS[info.asks] ?? ""].filter(Boolean).join(", ");
      return t;
    }
    case "plugin": {
      const t = mk(vs, n.p.name, n.p.on ? "pass" : "circle-slash");
      t.id = `plugin:${n.p.name}`;
      t.description = [n.p.version, n.p.on ? "on" : "off"].filter(Boolean).join(", ");
      t.tooltip = n.p.description || n.p.name;
      t.contextValue = n.p.on ? "pluginOn" : "pluginOff";
      return t;
    }
    case "hook": {
      const t = mk(vs, n.h.event, n.waiting ? "debug-pause" : "zap");
      t.id = `hook:${n.waiting ? "w" : "r"}:${n.i}`;
      t.description = n.h.command;
      t.tooltip = `${n.h.event}: ${n.h.command}${n.h.from ? `\nFrom ${n.h.from}` : ""}`;
      return t;
    }
    case "note": {
      const t = mk(vs, n.text, "info");
      t.tooltip = n.text;
      return t;
    }
  }
}
