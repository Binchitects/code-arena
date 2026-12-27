// The Projects, Sessions and Tools views and their commands. They read the driver's lines (the controller hands each
// one over) and ask the driver for the lists themselves, so they work whether or not the chat page was ever opened.
// A driver that does not answer a list is said so in the view's welcome content; nothing here throws into the editor.
import type * as VS from "vscode";
import type { Clock } from "./host";
import { oneLine } from "./errors";
import { GATE_TEXT, MODES, Update, ViewModel, watchedType } from "./views-model";
import { MODE_WORDS, ProjectNode, SessionNode, ToolNode, projectItem, projectKids, projectRoots, sessionItem, sessionKids, sessionRoots, toolItem, toolKids, toolRoots } from "./views-trees";

export interface ViewIO {
  /** A line to the driver (false: it was not written). */
  send(o: Record<string, unknown>): boolean;
  log(t: string): void;
  context(key: string, value: unknown): void;
  toPage(m: unknown): void;
  hasPage(): boolean;
  folderName(): string;
  clock: Clock;
  /** How long a list may take before the view says the driver does not send it. */
  askTimeoutMs?: number;
}

export interface Views {
  /** One line from the driver, before it goes to the page. */
  onLine(line: string): void;
  /** The driver is ready (or not): the lists are asked for, or forgotten. */
  setReady(ready: boolean): void;
  /** Why a line from the page is not written to the driver (no project chosen); null when it may be. */
  gateRefusal(line: string): string | null;
  /** The page asks where the gate stands (after it loads). */
  pushGate(): void;
  /** What the page was told last, and the model (for tests and the controller). */
  model: ViewModel;
  dispose(): void;
}

type Area = "projects" | "sessions" | "tools";
/** The requests each list needs, by area. */
const ASKS: Record<Area, string[]> = { projects: ["projects"], sessions: ["sessions"], tools: ["tools", "servers", "plugins", "hooks", "tool_settings"] };

export function createViews(vs: typeof VS, io: ViewIO, add: (d: { dispose(): unknown }) => void): Views {
  const model = new ViewModel();
  const timeoutMs = io.askTimeoutMs ?? 8000;
  let ready = false;
  let disposed = false;
  const answered: Record<Area, boolean> = { projects: false, sessions: false, tools: false };
  const timers = new Map<string, unknown>();
  const stop = (k: string): void => {
    if (timers.has(k)) io.clock.clearTimeout(timers.get(k));
    timers.delete(k);
  };
  const later = (k: string, ms: number, fn: () => void): void => {
    stop(k);
    timers.set(
      k,
      io.clock.setTimeout(() => {
        timers.delete(k);
        try {
          fn();
        } catch (e) {
          io.log(`view update failed: ${oneLine(String((e as Error)?.message ?? e))}`);
        }
      }, ms),
    );
  };
  const safe = <A extends unknown[]>(what: string, fn: (...a: A) => unknown) => (...a: A): unknown => {
    try {
      const r = fn(...a);
      if (r && typeof (r as { then?: unknown }).then === "function") return (r as PromiseLike<unknown>).then(undefined, (e) => io.log(`${what} failed: ${oneLine(String((e as Error)?.message ?? e))}`));
      return r;
    } catch (e) {
      io.log(`${what} failed: ${oneLine(String((e as Error)?.message ?? e))}`);
      return undefined;
    }
  };

  // The data of each tree view and its tree.
  const emitters = { projects: new vs.EventEmitter<undefined>(), sessions: new vs.EventEmitter<undefined>(), tools: new vs.EventEmitter<undefined>() };
  const folder = (): string => io.folderName();
  const projectTree = vs.window.createTreeView<ProjectNode>("codeArena.projects", {
    treeDataProvider: {
      onDidChangeTreeData: emitters.projects.event,
      getTreeItem: (n) => projectItem(vs, model, folder(), n),
      getChildren: (n) => (ready ? (n ? projectKids(model, n) : projectRoots(model)) : []),
    },
  });
  const sessionTree = vs.window.createTreeView<SessionNode>("codeArena.sessions", {
    treeDataProvider: {
      onDidChangeTreeData: emitters.sessions.event,
      getTreeItem: (n) => sessionItem(vs, n),
      getChildren: (n) => (ready ? (n ? sessionKids(n) : sessionRoots(model)) : []),
    },
    showCollapseAll: true,
  });
  const toolTree = vs.window.createTreeView<ToolNode>("codeArena.tools", {
    treeDataProvider: {
      onDidChangeTreeData: emitters.tools.event,
      getTreeItem: (n) => toolItem(vs, model, n),
      getChildren: (n) => (ready ? (n ? toolKids(model, n) : model.tools || model.servers ? toolRoots(model) : []) : []),
    },
    showCollapseAll: true,
  });
  for (const d of [projectTree, sessionTree, toolTree, ...Object.values(emitters)]) add(d);

  const bar = vs.window.createStatusBarItem(vs.StatusBarAlignment.Left, -99);
  bar.name = "Code Arena project";
  bar.command = "codeArena.chooseProject";
  add(bar);

  /** What a view says while its list is not there: loading, or the driver never sent it. */
  const state = (a: Area): string => (answered[a] ? "ok" : timers.has(`wait:${a}`) || !ready ? "loading" : "silent");
  const paintState = (a: Area): void => io.context(`codeArena.${a}State`, state(a));
  const paintGate = (): void => {
    const held = ready && model.held;
    io.context("codeArena.projectHeld", held);
    if (ready && (model.needed || model.current)) {
      bar.text = held ? "$(warning) Choose project" : `$(project) ${model.current?.name ?? "No project"}`;
      bar.tooltip = held
        ? GATE_TEXT
        : model.current
          ? `This session counts to the Arena project ${model.current.name}. Click to change it.`
          : "This session is in no Arena project, and the model it uses needs none. Click to choose one.";
      bar.backgroundColor = held && vs.ThemeColor ? new vs.ThemeColor("statusBarItem.warningBackground") : undefined;
      bar.show();
    } else bar.hide();
    projectDescription();
  };
  const projectDescription = (): void => {
    projectTree.description = model.held ? "choose one" : model.current?.name;
  };
  const pushGate = (): void => io.toPage({ t: "gate", held: ready && model.held, text: GATE_TEXT });

  const ask = (a: Area): void => {
    if (!ready) return;
    for (const type of ASKS[a]) io.send({ type });
    if (!answered[a]) {
      later(`wait:${a}`, timeoutMs, () => {
        paintState(a);
        emitters[a].fire(undefined);
      });
    }
    paintState(a);
  };
  const askAll = (): void => {
    for (const a of ["projects", "sessions", "tools"] as const) ask(a);
  };

  const onUpdate = (u: Update): void => {
    if (u.changed.has("gate")) {
      paintGate();
      pushGate();
      emitters.projects.fire(undefined);
    }
    const mark = (a: Area, kinds: string[]): void => {
      if (!kinds.some((k) => u.changed.has(k as never))) return;
      answered[a] = true;
      stop(`wait:${a}`);
      paintState(a);
      emitters[a].fire(undefined);
    };
    mark("projects", ["projects"]);
    mark("sessions", ["sessions"]);
    mark("tools", ["tools", "servers", "plugins", "hooks"]);
    if (u.changed.has("toolinfo")) emitters.tools.fire(undefined);
    if (u.changed.has("mode")) emitters.tools.fire(undefined);
    toolTree.message = model.noTools;
    // A line that says a list is stale: asked again once, however many arrive together.
    for (const a of u.ask) later(`ask:${a}`, 150, () => ask(a));
  };

  // Chats of the older .NET Code Arena: offered once (by the driver's own word), or when the person asks.
  let legacyOffered = false;
  let legacyAsked = false;
  const legacyNow = (): void => {
    const done = model.legacyDone;
    if (done) {
      model.legacyDone = null;
      void vs.window.showInformationMessage(done);
      return;
    }
    const l = model.legacy;
    if (!l) {
      if (legacyAsked) void vs.window.showInformationMessage("No chats of the older Code Arena (.NET) are waiting to be brought over.");
      legacyAsked = false;
      return;
    }
    if ((!l.offer || legacyOffered) && !legacyAsked) return;
    legacyOffered = true;
    legacyAsked = false;
    void vs.window.showInformationMessage(l.said, "Bring over", "Not now").then((c) => {
      // Only a click answers. A notification closed (its x, Escape, or timed out into the notification list) is no
      // answer: nothing is sent, so the driver's marker is not written and the offer comes again at the next start of
      // the window. Only "Not now" puts it away for good (the Command Palette still brings the chats over).
      if (c === "Bring over") io.send({ type: "legacy_import" });
      else if (c === "Not now") io.send({ type: "legacy_dismiss" });
    });
  };

  let projectsWaiter: (() => void) | null = null;
  let foundWaiter: ((items: { id: string; seq: number; text: string }[]) => void) | null = null;

  const view: Views = {
    model,
    onLine(line) {
      if (disposed || watchedType(line) === null) return;
      const u = model.apply(line);
      if (u.changed.has("found") && foundWaiter) {
        const f = foundWaiter;
        foundWaiter = null;
        f(model.found?.items ?? []);
      }
      if (u.changed.has("projects") && projectsWaiter) {
        const w = projectsWaiter;
        projectsWaiter = null;
        w();
      }
      if (u.changed.has("legacy")) legacyNow();
      onUpdate(u);
    },
    setReady(r) {
      if (disposed || r === ready) return;
      ready = r;
      for (const k of [...timers.keys()]) stop(k);
      if (r) {
        askAll();
        // No page, no hello from it: the editor says it, so that the driver describes the session (mode, project).
        if (!io.hasPage()) io.send({ type: "hello" });
      } else {
        model.reset();
        answered.projects = answered.sessions = answered.tools = false;
        foundWaiter = null;
        projectsWaiter = null;
        legacyOffered = legacyAsked = false;
      }
      for (const a of ["projects", "sessions", "tools"] as const) {
        paintState(a);
        emitters[a].fire(undefined);
      }
      paintGate();
      pushGate();
    },
    gateRefusal(line) {
      if (!model.held) return null;
      let type = "";
      try {
        type = String((JSON.parse(line) as { type?: unknown }).type);
      } catch {
        return null;
      }
      return model.gateRefusal(type);
    },
    pushGate,
    dispose() {
      disposed = true;
      ready = false;
      for (const k of [...timers.keys()]) stop(k);
    },
  };
  add({ dispose: () => view.dispose() });

  // Commands. A command that needs the driver says so in words when it is not there.
  const say = (m: string, ...items: string[]): PromiseLike<string | undefined> => vs.window.showWarningMessage(m, ...items);
  const needReady = (): boolean => {
    if (ready) return true;
    void say("Code Arena is not running. Start it first.");
    return false;
  };
  const idOf = (arg: unknown, key: string): string | null => {
    if (typeof arg === "string") return arg;
    const a = arg as Record<string, Record<string, unknown> | undefined> | null;
    const v = a?.[key]?.id ?? a?.[key]?.name;
    return typeof v === "string" ? v : null;
  };
  const busy = (what: string): boolean => {
    if (!model.running) return false;
    void say(`Code Arena is answering. Wait for the answer, or stop it, before you ${what}.`);
    return true;
  };

  const chooseProject = async (arg?: unknown): Promise<void> => {
    if (!needReady()) return;
    if (typeof arg === "string") return setProject(arg);
    // Without a list in hand the reply is waited for (the first Choose Project can come before it); with one, it is shown
    // at once and asked for again.
    const had = model.projects?.items != null;
    ask("projects");
    if (!had) {
      await new Promise<void>((resolve) => {
        projectsWaiter = resolve;
        later("choose", timeoutMs, resolve);
      });
      stop("choose");
      projectsWaiter = null;
    }
    const items = (model.projects?.items ?? []).filter((p) => !p.archived);
    if (items.length === 0) {
      void say(model.projects?.problem ?? (model.projects ? "You have no Arena projects yet. Make one with New Project." : "Code Arena did not send your projects. Try again."));
      return;
    }
    const pick = await vs.window.showQuickPick(
      items.map((p) => ({
        label: p.name,
        description: [model.current?.id === p.id ? "current" : "", model.projects?.suggested === p.id ? "suggested for this folder" : ""].filter(Boolean).join(", "),
        detail: p.description || undefined,
        id: p.id,
      })),
      { title: "Choose the Arena project for this session", placeHolder: "Search your projects", matchOnDescription: true, matchOnDetail: true },
    );
    if (pick) setProject(pick.id);
  };
  const setProject = (id: string): void => {
    if (!needReady()) return;
    if (!io.send({ type: "project_set", id })) void say("Code Arena did not take the request. Try again.");
  };
  const newProject = async (): Promise<void> => {
    if (!needReady()) return;
    if (model.projects && !model.projects.canCreate && model.projects.items) {
      void say("Arena does not let you make projects.");
      return;
    }
    const name = (await vs.window.showInputBox({ title: "New Arena project", prompt: "Name of the project", placeHolder: "Payments" }))?.trim();
    if (name) io.send({ type: "project_new", name, global: false });
  };

  const newSession = (): void => {
    if (!needReady() || busy("start a new session")) return;
    io.send({ type: "session_new" });
  };
  const resumeSession = (arg: unknown): void => {
    if (!needReady() || busy("take up another session")) return;
    const id = idOf(arg, "s");
    if (id && id !== model.session) io.send({ type: "session_resume", id });
  };
  /** A copy of the session, taken up here: the one it is made of stays as it is. */
  const forkSession = (arg: unknown): void => {
    if (!needReady() || busy("fork a session")) return;
    const id = idOf(arg, "s");
    if (id) io.send({ type: "session_fork", id });
  };
  const searchSessions = async (): Promise<void> => {
    if (!needReady()) return;
    const words = (await vs.window.showInputBox({ title: "Search sessions", prompt: "Words that a message of this folder's sessions holds" }))?.trim();
    if (!words) return;
    const found = await new Promise<{ id: string; seq: number; text: string }[] | null>((resolve) => {
      const t = io.clock.setTimeout(() => {
        foundWaiter = null;
        resolve(null);
      }, timeoutMs);
      foundWaiter = (items) => {
        io.clock.clearTimeout(t);
        resolve(items);
      };
      io.send({ type: "session_search", words });
    });
    if (found === null) return void say("Code Arena did not answer the search.");
    if (found.length === 0) return void say(`No message holds "${words}".`);
    const title = (id: string): string => model.sessions?.find((s) => s.id === id)?.title.trim() || "Untitled session";
    const pick = await vs.window.showQuickPick(
      found.map((f) => ({ label: oneLine(f.text) || "(empty)", description: title(f.id), id: f.id })),
      { title: `Sessions with "${words}"`, placeHolder: "Pick a message to take up its session", matchOnDescription: true },
    );
    if (pick) resumeSession(pick.id);
  };

  const chooseMode = async (): Promise<void> => {
    if (!needReady()) return;
    const pick = await vs.window.showQuickPick(
      MODES.map((m) => ({ label: m, description: m === model.mode ? "current" : "", detail: MODE_WORDS[m], mode: m })),
      { title: "Permission mode", placeHolder: "What the agent may do without asking" },
    );
    if (!pick || pick.mode === model.mode) return;
    if (pick.mode === "yolo") {
      const ok = await vs.window.showWarningMessage("Switch to yolo mode?", { modal: true, detail: MODE_WORDS.yolo }, "Switch");
      if (ok !== "Switch") return;
    }
    io.send({ type: "mode", mode: pick.mode });
  };
  const toggleGroup = (arg: unknown, on: boolean): void => {
    if (!needReady()) return;
    const a = arg as { g?: { id?: unknown } } | null;
    const group = a?.g?.id;
    if (typeof group === "string") io.send({ type: "tools_set", group, on });
  };
  const togglePlugin = (arg: unknown, on: boolean): void => {
    if (!needReady()) return;
    const name = idOf(arg, "p");
    if (name) io.send({ type: "plugin_set", name, on });
  };
  const retryServer = (arg: unknown): void => {
    if (!needReady()) return;
    const a = arg as { s?: { name?: unknown } } | null;
    const name = a?.s?.name;
    io.send(typeof name === "string" ? { type: "servers_retry", name } : { type: "servers_retry" });
  };

  const cmds: [string, (...a: never[]) => unknown][] = [
    ["chooseProject", chooseProject],
    ["setProject", (id: unknown) => (typeof id === "string" ? setProject(id) : chooseProject())],
    ["newProject", newProject],
    ["refreshProjects", () => needReady() && ask("projects")],
    ["newSession", newSession],
    ["resumeSession", resumeSession],
    ["forkSession", forkSession],
    ["searchSessions", searchSessions],
    ["refreshSessions", () => needReady() && ask("sessions")],
    [
      "importLegacy",
      () => {
        if (!needReady()) return;
        legacyAsked = true;
        io.send({ type: "legacy_scan" });
      },
    ],
    ["refreshTools", () => needReady() && ask("tools")],
    ["chooseMode", chooseMode],
    ["enableTool", (n: unknown) => toggleGroup(n, true)],
    ["disableTool", (n: unknown) => toggleGroup(n, false)],
    ["retryServer", retryServer],
    ["enablePlugin", (n: unknown) => togglePlugin(n, true)],
    ["disablePlugin", (n: unknown) => togglePlugin(n, false)],
  ];
  for (const [id, fn] of cmds) add(vs.commands.registerCommand(`codeArena.${id}`, safe(id, fn as (...a: unknown[]) => unknown)));

  for (const a of ["projects", "sessions", "tools"] as const) paintState(a);
  paintGate();
  return view;
}
