// The VS Code glue: view, commands, status, log. The host core does the work; this wires it to the editor.
import type * as VS from "vscode";
import { AskActions, Asked } from "./ask-actions";
import { EditInPlace } from "./edit-in-place";
import { EditorActions } from "./editor-actions";
import { Tracker } from "./editor";
import { Child, Clock, HostCore, HostOptions, Status, realClock } from "./host";
import { noPageHtml, pageHtml } from "./html";
import { McpBroker } from "./mcp";
import { MCP_MISSING, McpProvider, hasMcpApi, registerMcpProvider } from "./mcp-provider";
import { oneLine } from "./errors";
import { InFront } from "./in-front";
import { PROTOCOL, isErrorLine, isHelloLine, lineRead, redact } from "./protocol";
import {
  FOREIGN_TEXT,
  FoundHow,
  INSTALL_PAGE_URL,
  InsideGone,
  LOST_TEXT,
  NoProgramView,
  hostKindOf,
  installOs,
  isMismatchRefusal,
  isTooOld,
  noProgramView,
  protocolNeedsProgramUpdate,
  protocolText,
  tooOldText,
  updateHint,
} from "./program";
import { PAGE_COMMANDS, barLook, contextState, isProblem, parseStatusBarSetting, plainWords, waitsText } from "./ui-state";
import { Reviews } from "./review";
import { TurnChanges } from "./turn-changes";
import { TurnState } from "./turn-state";
import { Views, createViews } from "./views";
import { EDITOR_COMMAND_IDS, VIEW_COMMAND_IDS } from "./views-model";
import { PANEL_COMMANDS, PANEL_COMMAND_IDS, PanelOpener } from "./panels";

export interface Deps {
  spawn(cli: string, args: string[], cwd: string): Child;
  getVersion(cli: string): Promise<string>;
  /** The program: the setting as it is, else the one inside, else PATH, else the install folders; null when there is none. */
  findProgram(setting: string): { path: string; how?: FoundHow } | null;
  /** Why a package with a program inside has none for this system (it is gone, or another system's); null otherwise. */
  insideGone?(): InsideGone | null;
  readFile(path: string): string;
  /** Whether a path is there (none given: nothing is). */
  exists?(path: string): boolean;
  /** The platform the extension runs on (process.platform there: the machine where the folder is). */
  platform: string;
  clock?: Clock;
  /** Timing of the host core (tests make it short): check period, silence limits, restart budget, back-off. */
  timing?: Partial<Pick<HostOptions, "checkMs" | "silenceMs" | "helloMs" | "maxRestarts" | "stableMs" | "backoff" | "quitMs">>;
}

export interface Extension {
  /** Resolves once the CLI process is gone. */
  stop(): Promise<void>;
}

/**
 * Starts the extension and never throws, whatever the editor does: a failure is written to the log and shown once, and
 * the commands and the problem view still answer (with "reload the window"). Returns null when it could not start.
 */
export function activateSafely(vs: typeof VS, ctx: VS.ExtensionContext, deps: Deps): Extension | null {
  let mark = 0;
  try {
    mark = ctx.subscriptions.length;
  } catch {
    mark = 0;
  }
  try {
    return createExtension(vs, ctx, deps);
  } catch (e) {
    activationFailed(vs, ctx, e, mark);
    return null;
  }
}

function activationFailed(vs: typeof VS, ctx: VS.ExtensionContext, e: unknown, mark: number): void {
  const step = (f: () => unknown): void => {
    try {
      const r = f() as { then?: unknown } | undefined;
      if (r && typeof r.then === "function") (r as PromiseLike<unknown>).then(undefined, () => undefined);
    } catch {
      /* the editor is not answering: nothing more to do for this step */
    }
  };
  const why = oneLine(String((e as Error)?.message ?? e)) || "unknown error";
  let out: VS.OutputChannel | null = null;
  step(() => {
    out = vs.window.createOutputChannel("Code Arena");
    out.appendLine(`Code Arena could not start: ${why}`);
    const stack = (e as Error)?.stack;
    if (typeof stack === "string") out.appendLine(redact(stack));
  });
  // What the half-started extension registered goes away, so the fallbacks below do not collide with it.
  step(() => {
    for (const d of ctx.subscriptions.splice(mark)) step(() => d.dispose());
  });
  const keep = (d: unknown): void => {
    step(() => ctx.subscriptions.push(d as { dispose(): unknown }));
  };
  const reload = (): void =>
    step(() =>
      vs.window.showErrorMessage(`Code Arena could not start (${why}).`, "Reload Window", "Show Log").then((c) => {
        if (c === "Reload Window") step(() => vs.commands.executeCommand("workbench.action.reloadWindow"));
        else if (c === "Show Log") step(() => out?.show(true));
      }),
    );
  step(() => vs.commands.executeCommand("setContext", "codeArena.problem", true));
  step(() => vs.commands.executeCommand("setContext", "codeArena.state", "crashed"));
  for (const id of ["restart", "openChat", "chooseProgram", "copyInstallCommand", "openInstallTerminal", "openInstallPage", "checkAgain", "addSelection", "addFile", "refreshMcpServers", ...PANEL_COMMAND_IDS, ...VIEW_COMMAND_IDS, ...EDITOR_COMMAND_IDS]) {
    step(() => keep(vs.commands.registerCommand(`codeArena.${id}`, reload)));
  }
  step(() => keep(vs.commands.registerCommand("codeArena.showLog", () => step(() => out?.show(true)))));
  step(() => keep(vs.window.createTreeView("codeArena.problem", { treeDataProvider: { getTreeItem: (x) => x, getChildren: () => [] } })));
  reload();
}

export function createExtension(vs: typeof VS, ctx: VS.ExtensionContext, deps: Deps): Extension {
  const out = vs.window.createOutputChannel("Code Arena");
  const log = (t: string): void => {
    try {
      out.appendLine(redact(t));
    } catch {
      /* the log is gone: nothing to do */
    }
  };
  const bar = vs.window.createStatusBarItem(vs.StatusBarAlignment.Left, -100);
  bar.name = "Code Arena";
  bar.command = "codeArena.openChat";
  /** Anything that goes wrong in a handler is logged, never thrown into the editor and never left as a rejected promise. */
  const fail = (what: string, e: unknown): void => log(`${what} failed: ${oneLine(String((e as Error)?.message ?? e)) || "unknown error"}`);
  const swallow = (what: string, r: unknown): void => {
    const t = r as { then?: unknown } | null | undefined;
    if (t && typeof t.then === "function") (r as PromiseLike<unknown>).then(undefined, (e) => fail(what, e));
  };
  const guard =
    <A extends unknown[]>(what: string, fn: (...a: A) => unknown) =>
    (...a: A): unknown => {
      try {
        const r = fn(...a);
        if (r && typeof (r as { then?: unknown }).then === "function") return (r as PromiseLike<unknown>).then(undefined, (e) => fail(what, e));
        return r;
      } catch (e) {
        fail(what, e);
        return undefined;
      }
    };
  const exec = (id: string, ...a: unknown[]): void => {
    try {
      swallow(id, vs.commands.executeCommand(id, ...a));
    } catch (e) {
      fail(id, e);
    }
  };
  let notified = false;
  // The machine the extension runs on: this computer, or the SSH host, WSL or container of a remote window.
  const remoteName = (vs.env as { remoteName?: string } | undefined)?.remoteName;
  const noProgram: NoProgramView = noProgramView(deps.platform, remoteName);
  /** The version the program last reported, for the update hint (its own `code-arena update` exists from 1.8.0). */
  let seenVersion: string | null = null;
  /** The last look found no program at all (nocli, then, means not installed rather than cannot run). */
  let notInstalled = false;
  /** Why the package's own program is none to run, where the last look found no program at all. */
  let insideGone: InsideGone | null = null;
  /** How the program was found (the one inside is updated with the extension). */
  let how: FoundHow | undefined;

  let view: VS.WebviewView | null = null;
  let host: HostCore | null = null;
  let hostKey = "";
  let restarting: Promise<void> | null = null;
  let stopped = false;
  let last: Status = { state: "starting", text: "" };
  let wasReady = false;
  let pageReady = false;
  const pendingInserts: string[] = [];

  const sendLine = (o: Record<string, unknown>): boolean => (host ? host.fromPage(JSON.stringify(o), true) === null : false);
  const tracker = new Tracker(vs, (o) => void sendLine(o), deps.clock ?? realClock);
  const inFront = new InFront(vs, (o) => void sendLine(o));
  const postInsert = (text: string): void => {
    exec("codeArena.chat.focus");
    if (view && pageReady) swallow("insert", view.webview.postMessage({ t: "insert", text }));
    else if (pendingInserts.length < 5) pendingInserts.push(text);
  };
  const actions = new EditorActions(vs, { send: sendLine, log: (t) => log(t), insert: postInsert, prefix: () => views?.model.changePrefix ?? null, exists: deps.exists, fresh: () => tracker.flush() });
  const isReady = (): boolean => last.state === "ready";
  /** The chat, or the view that says why there is none. */
  const showChat = (): void => exec(isProblem(last.state) ? "codeArena.problem.focus" : "codeArena.chat.focus");
  /** A request for an answer the editor's side makes: held for want of a project as the page's are. */
  const request = (o: Record<string, unknown>): Asked => {
    if (!isReady()) return "off";
    const refusal = views?.gateRefusal(JSON.stringify(o));
    if (refusal) {
      refuseRequest(refusal);
      return "held";
    }
    tracker.flush();
    return sendLine(o) ? "sent" : "off";
  };
  const turn = new TurnState();
  const changes = new TurnChanges();
  const asks = new AskActions(vs, { request, show: showChat, running: () => turn.running, queues: () => turn.queues });
  const inPlace = new EditInPlace(vs, {
    request,
    send: sendLine,
    show: showChat,
    ready: isReady,
    version: () => seenVersion,
    updateHint: () => updateHint(deps.platform, seenVersion, how),
    context: (k, v) => exec("setContext", k, v),
  });
  const reviews = new Reviews(vs, { send: sendLine, request, ready: isReady, show: showChat, ask: asks, clock: deps.clock ?? realClock });

  const broker = new McpBroker(sendLine, deps.clock ?? realClock, log);
  let mcpProvider: McpProvider | null = null;
  let mcpWarned = false;
  /** Registers the Farzan provider while the setting is on (and VS Code has the API), drops it when off. */
  const syncMcp = (): void => {
    const want = config().registerMcpServers;
    if (!want && mcpProvider) {
      mcpProvider.dispose();
      mcpProvider = null;
    } else if (want && !mcpProvider) {
      if (hasMcpApi(vs)) mcpProvider = registerMcpProvider(vs, broker, log);
      else if (!mcpWarned) {
        mcpWarned = true;
        log(MCP_MISSING);
      }
    }
  };

  const post = (m: unknown): void => {
    if (view) swallow("post to the page", view.webview.postMessage(m));
  };
  const panels = new PanelOpener({ focus: () => exec("codeArena.chat.focus"), post, pageReady: () => view !== null && pageReady });
  let problemView: VS.TreeView<unknown> | null = null;
  let views: Views | null = null;
  const paintBar = (): void => {
    const look = barLook(last.state, last.text, parseStatusBarSetting(vs.workspace.getConfiguration("codeArena").get<string>("statusBar")), turn);
    bar.text = look.text;
    bar.tooltip = look.tooltip;
    bar.command = look.command;
    bar.backgroundColor = look.tint && vs.ThemeColor ? new vs.ThemeColor(look.tint === "error" ? "statusBarItem.errorBackground" : "statusBarItem.warningBackground") : undefined;
    if (look.visible) bar.show();
    else bar.hide();
  };
  /** Ends the line that runs along the top of the chat view while an answer is written. */
  let endWorking: (() => void) | null = null;
  const paintTurn = (): void => {
    paintBar();
    if (view) view.badge = turn.waiting > 0 ? { value: turn.waiting, tooltip: waitsText(turn.waiting) } : undefined;
    const working = turn.running && turn.waiting === 0;
    if (working && !endWorking && view && typeof vs.window.withProgress === "function") {
      const over = new Promise<void>((done) => (endWorking = done));
      swallow("progress", vs.window.withProgress({ location: { viewId: "codeArena.chat" } }, () => over));
    } else if (!working && endWorking) {
      endWorking();
      endWorking = null;
    }
  };
  const paintChanges = (): void => exec("setContext", "codeArena.hasChanges", changes.list().length > 0);
  /** A driver line for what the editor itself shows of the session: what waits, what changed, the review. */
  const watch = (line: string): void => {
    const now = turn.apply(line);
    if (now) {
      paintTurn();
      // A chat in sight has the question's card; else it is said once, and answered on the card, where all of it is seen.
      if (view?.visible !== true) {
        for (const subject of now.asked) {
          swallow("notification", vs.window.showInformationMessage(`Code Arena asks: ${subject}`, "Show").then((c) => void (c === "Show" && showChat())));
        }
      }
    }
    if (changes.apply(line)) paintChanges();
    reviews.onLine(line);
    inPlace.onLine(line);
  };
  /** The last state is being said again to a page that loaded: it may be older than the turn that runs. */
  let replaying = false;
  const onFinalFailure = (s: Status): void => {
    // One notification per failure, with buttons; a manual Restart (or a ready program) allows the next one.
    if (notified) return;
    notified = true;
    const lead = s.state === "silent" ? "Code Arena started but does not answer." : "Code Arena stopped and could not be restarted automatically.";
    swallow(
      "notification",
      vs.window.showErrorMessage(lead, "Restart", "Show Log").then((c) => {
        if (c === "Restart") exec("codeArena.restart");
        else if (c === "Show Log") exec("codeArena.showLog");
      }),
    );
  };
  const onStatus = (s: Status): void => {
    last = s;
    try {
      exec("setContext", "codeArena.state", contextState(s.state));
      exec("setContext", "codeArena.problem", isProblem(s.state));
      exec("setContext", "codeArena.needsUpdate", s.state === "refused" && s.update === true);
      // nocli is also "found, but cannot run" (a stale setting, no permission, another platform): only no program at all is "not installed".
      exec("setContext", "codeArena.notInstalled", s.state === "nocli" && notInstalled);
      // The view says itself what became of the package's own program (package.json's viewsWelcome).
      exec("setContext", "codeArena.insideGone", s.state === "nocli" && insideGone ? insideGone : false);
      paintBar();
      if (problemView) problemView.description = isProblem(s.state) ? oneLine(plainWords(s.state, s.text)) : undefined;
      if (s.state === "ready") notified = false;
      if (s.state === "silent" || s.state === "crashed") onFinalFailure(s);
    } catch (e) {
      fail("status", e);
    }
    // The driver takes editor_* silently before the page's hello, so a (re)ready sends both at once; the page's
    // hello sends them again (below), which is what a driver that waits for the hello needs.
    const ready = s.state === "ready";
    tracker.setReady(ready);
    broker.setReady(ready);
    inFront.setReady(ready);
    try {
      views?.setReady(ready);
    } catch (e) {
      fail("the views", e);
    }
    if (ready !== wasReady) {
      mcpProvider?.changed();
      try {
        turn.reset();
        changes.reset();
        paintTurn();
        paintChanges();
        reviews.setReady(ready);
        inPlace.setReady(ready);
      } catch (e) {
        fail("what the editor shows of the session", e);
      }
    }
    if (ready && !wasReady) tracker.resend();
    wasReady = ready;
    if (s.text) log(`${s.state}: ${s.text}`);
    post({ t: "status", state: s.state, text: s.text });
  };

  const config = (): { cliPath: string; startOnOpen: boolean; logDriverOutput: boolean; registerMcpServers: boolean } => {
    const c = vs.workspace.getConfiguration("codeArena");
    return {
      cliPath: c.get<string>("cliPath") ?? "",
      startOnOpen: c.get<boolean>("startOnOpen") !== false,
      logDriverOutput: c.get<boolean>("logDriverOutput") === true,
      registerMcpServers: c.get<boolean>("registerMcpServers") === true,
    };
  };

  /** Starts a host; does nothing while one exists, while a restart is pending, or after stop. */
  const startHost = (): void => {
    try {
      startHostNow();
    } catch (e) {
      host = null;
      log(`start failed: ${redact(String((e as Error)?.stack ?? e))}`);
      onStatus({ state: "crashed", text: `Code Arena could not start: ${oneLine(String((e as Error)?.message ?? e)) || "unknown error"}` });
    }
  };
  const startHostNow = (): void => {
    if (host || restarting || stopped) return;
    const folder = vs.workspace.workspaceFolders?.[0];
    if (!folder) {
      host = null;
      onStatus({ state: "nofolder", text: "Open a folder to use Code Arena." });
      return;
    }
    const found = deps.findProgram(config().cliPath);
    const gone = found ? null : (deps.insideGone?.() ?? null);
    insideGone = gone;
    notInstalled = !found && !gone;
    how = found?.how;
    if (!found) {
      host = null;
      onStatus({ state: "nocli", text: gone === "foreign" ? FOREIGN_TEXT : gone ? LOST_TEXT : noProgram.text });
      return;
    }
    const cli = found.path;
    hostKey = `${cli}\n${folder.uri.fsPath}`;
    host = new HostCore({
      cli,
      inside: how === "inside",
      cwd: folder.uri.fsPath,
      spawn: deps.spawn,
      getVersion: deps.getVersion,
      checkVersion: (v) => {
        seenVersion = v;
        return isTooOld(v) ? tooOldText(v, deps.platform, remoteName, undefined, how) : null;
      },
      protocolProblem: (found) => ({ text: protocolText(found, PROTOCOL, deps.platform, remoteName, how), update: protocolNeedsProgramUpdate(found, PROTOCOL) }),
      isMismatch: isMismatchRefusal,
      updateHint: () => updateHint(deps.platform, seenVersion, how),
      onLine: (line) => {
        if (isErrorLine(line) && broker.onError(line)) return;
        try {
          views?.onLine(line);
        } catch (e) {
          fail("a view", e);
        }
        try {
          if (!replaying) watch(line);
        } catch (e) {
          fail("what the editor shows of the session", e);
        }
        lineRead();
        post({ t: "in", line });
      },
      onMcpLine: (line) => broker.onLine(line),
      mcp: () => config().registerMcpServers && hasMcpApi(vs),
      onStatus,
      onDiffContent: (m) => actions.onDiffContent(m),
      log,
      logDriverOutput: () => config().logDriverOutput,
      clock: deps.clock,
      ...deps.timing,
    });
    host.start();
  };

  /** Stop what runs and start again with the current folder and setting. */
  const restart = (): Promise<void> => {
    if (stopped) return Promise.resolve();
    // One restart at a time: a request made while one is pending joins it, and it reads the settings only when it
    // starts the new host, so the newest setting wins.
    if (restarting) return restarting;
    const old = host;
    host = null;
    const p = Promise.resolve().then(async (): Promise<void> => {
      try {
        if (old) await old.quit();
      } catch (e) {
        fail("stopping the program", e);
      } finally {
        restarting = null;
        startHost();
      }
    });
    restarting = p;
    return p;
  };

  const html = (w: VS.Webview): string => {
    let root: VS.Uri;
    let src: string;
    try {
      root = vs.Uri.joinPath(ctx.extensionUri, "media", "page");
      src = deps.readFile(vs.Uri.joinPath(root, "index.html").fsPath);
    } catch {
      return noPageHtml(w.cspSource, "The Code Arena page is missing from this install. Reinstall the extension.");
    }
    return pageHtml(src, w.cspSource, (rel) => w.asWebviewUri(vs.Uri.joinPath(root, ...rel.split("/"))).toString());
  };

  const onPageMessage = (m: unknown): void => {
    const msg = m as { t?: unknown; line?: unknown; id?: unknown } | null;
    if (!msg || typeof msg !== "object") return;
    if (msg.t === "ready") {
      pageReady = true;
      views?.pushGate();
      if (host) {
        replaying = true;
        try {
          host.replay();
        } finally {
          replaying = false;
        }
      }
      else post({ t: "status", state: last.state, text: last.text });
      for (const text of pendingInserts.splice(0)) post({ t: "insert", text });
      panels.flush();
    } else if (msg.t === "out") {
      // With no project chosen on Arena, a request for an answer is not written at all (the page has its box off too).
      const refusal = typeof msg.line === "string" ? views?.gateRefusal(msg.line) : null;
      if (refusal) return refuseRequest(refusal);
      const why = host ? host.fromPage(msg.line) : "not connected";
      if (why) log(`dropped a line from the page: ${why}`);
      else if (isHelloLine(msg.line)) tracker.resend();
    } else if (msg.t === "command") {
      // The message page's buttons: only the commands in the table, by name.
      const id = typeof msg.id === "string" && Object.prototype.hasOwnProperty.call(PAGE_COMMANDS, msg.id) ? PAGE_COMMANDS[msg.id] : null;
      if (id) exec(id);
      else log("dropped a command from the page: unknown");
    } else {
      actions.fromPage(msg as { t?: unknown });
    }
  };

  const refuseRequest = (words: string): void => {
    log("did not send a request: no Arena project is chosen");
    post({ t: "gate", held: true, text: words });
    swallow(
      "notification",
      vs.window.showWarningMessage(words, "Choose Project").then((c) => {
        if (c === "Choose Project") exec("codeArena.chooseProject");
      }),
    );
  };

  const provider: VS.WebviewViewProvider = {
    resolveWebviewView(v) {
      view = v;
      try {
        v.webview.options = { enableScripts: true, localResourceRoots: [vs.Uri.joinPath(ctx.extensionUri, "media")] };
        v.webview.html = html(v.webview);
      } catch (e) {
        fail("showing the chat page", e);
        try {
          v.webview.html = noPageHtml(v.webview.cspSource, "The Code Arena page could not be shown. Show the log for details.");
        } catch {
          /* the view stays empty; the log has the reason */
        }
      }
      const folders = vs.workspace.workspaceFolders ?? [];
      // Only the first folder is worked in: said where more than one is open.
      v.description = folders.length > 1 ? folders[0].name : undefined;
      endWorking?.();
      endWorking = null;
      paintTurn();
      v.webview.onDidReceiveMessage(guard("a message from the page", onPageMessage));
      v.onDidDispose(() => {
        if (view === v) {
          view = null;
          pageReady = false;
        }
      });
      if (!host) startHost();
    },
  };

  const chooseProgram = async (): Promise<void> => {
    const picked = await vs.window.showOpenDialog({ canSelectFiles: true, canSelectFolders: false, canSelectMany: false, title: "Choose the Code Arena program", openLabel: "Use This Program" });
    const file = picked?.[0];
    if (!file) return;
    await vs.workspace.getConfiguration("codeArena").update("cliPath", file.fsPath, vs.ConfigurationTarget.Global);
    log(`program chosen: ${file.fsPath}`);
  };

  // The extension downloads nothing. It shows the install command of the real install script, copies it, or types it
  // into a terminal of the machine where the folder is; a person runs it.
  const copyInstallCommand = async (): Promise<void> => {
    await vs.env.clipboard.writeText(noProgram.command);
    swallow("notification", vs.window.showInformationMessage("The install command is copied. Paste it in a terminal on the machine where your folder is."));
  };
  const openInstallTerminal = (): void => {
    // On Windows the command is PowerShell's, whatever shell the editor starts by default.
    const t = vs.window.createTerminal(deps.platform === "win32" ? { name: "Install Code Arena", shellPath: "powershell.exe" } : { name: "Install Code Arena" });
    t.show();
    t.sendText(noProgram.command, false); // typed, not run: Enter is the person's
  };

  const restartCommand = async (): Promise<void> => {
    notified = false;
    if (restarting) await restarting;
    else if (host && hostKey === currentKey()) host.restart();
    else await restart();
  };

  const reg = (id: string, fn: (...a: never[]) => unknown): VS.Disposable => vs.commands.registerCommand(id, guard(id, fn as (...a: unknown[]) => unknown));
  const subs: { dispose(): unknown }[] = [];
  const add = (f: () => { dispose(): unknown }): void => {
    try {
      subs.push(f());
    } catch (e) {
      fail("setting up", e);
    }
  };
  add(() => out);
  add(() => bar);
  add(() => vs.window.registerWebviewViewProvider("codeArena.chat", provider, { webviewOptions: { retainContextWhenHidden: true } }));
  add(() => {
    // The native welcome content (viewsWelcome) only shows in an empty tree view, so the problem states live in one.
    const tv = vs.window.createTreeView<unknown>("codeArena.problem", { treeDataProvider: { getTreeItem: (x) => x, getChildren: () => [] } });
    problemView = tv;
    tv.description = isProblem(last.state) ? oneLine(plainWords(last.state, last.text)) : undefined;
    return tv;
  });
  for (const c of PANEL_COMMANDS) add(() => reg(`codeArena.${c.id}`, () => panels.open(c.section)));
  add(() => reg("codeArena.restart", restartCommand));
  add(() => reg("codeArena.openChat", () => vs.commands.executeCommand("codeArena.chat.focus")));
  add(() => reg("codeArena.refreshMcpServers", () => {
    broker.invalidate();
    mcpProvider?.changed();
  }));
  add(() => reg("codeArena.showLog", () => out.show(true)));
  add(() => reg("codeArena.chooseProgram", chooseProgram));
  add(() => reg("codeArena.copyInstallCommand", copyInstallCommand));
  add(() => reg("codeArena.openInstallTerminal", openInstallTerminal));
  add(() => reg("codeArena.openInstallPage", () => vs.env.openExternal(vs.Uri.parse(INSTALL_PAGE_URL))));
  add(() => reg("codeArena.checkAgain", restartCommand));
  add(() => reg("codeArena.addSelection", () => actions.addSelection()));
  add(() => reg("codeArena.addFile", (arg: unknown) => actions.addFile(arg)));
  add(() => reg("codeArena.explain", (arg: unknown) => asks.run("explain", arg)));
  add(() => reg("codeArena.fix", (arg: unknown) => asks.run("fix", arg)));
  add(() => reg("codeArena.reviewChanges", () => reviews.start()));
  add(() => reg("codeArena.fixFinding", (index: unknown) => reviews.fix(index)));
  add(() => reg("codeArena.dismissFinding", (index: unknown) => reviews.dismiss(index)));
  add(() => reg("codeArena.showChanges", () => actions.showAll(changes.list(), changes.unlisted())));
  add(() => reg("codeArena.editSelection", () => inPlace.start()));
  add(() => reg("codeArena.acceptProposal", () => inPlace.accept()));
  add(() => reg("codeArena.rejectProposal", () => inPlace.reject()));
  add(() => reg("codeArena.changeProposalWords", () => inPlace.again()));
  try {
    views = createViews(
      vs,
      {
        send: sendLine,
        log,
        context: (k, v) => exec("setContext", k, v),
        toPage: post,
        hasPage: () => view !== null && pageReady,
        folderName: () => vs.workspace.workspaceFolders?.[0]?.name ?? "",
        clock: deps.clock ?? realClock,
      },
      (d) => void subs.push(d),
    );
  } catch (e) {
    fail("setting up the views", e);
  }
  try {
    for (const d of [...actions.register(), ...tracker.start(), ...inFront.start(), ...asks.register(), ...reviews.register(), ...inPlace.register()]) subs.push(d);
  } catch (e) {
    fail("setting up the editor hooks", e);
  }
  add(() =>
    vs.workspace.onDidChangeConfiguration(
      guard("a settings change", (e: VS.ConfigurationChangeEvent) => {
        if (e.affectsConfiguration("codeArena.cliPath")) void restart();
        if (e.affectsConfiguration("codeArena.statusBar")) paintBar();
        if (e.affectsConfiguration("codeArena.registerMcpServers")) {
          // The hello says what the client can do, so the program starts again with the new answer.
          syncMcp();
          void restart().then(() => mcpProvider?.changed());
        }
      }),
    ),
  );
  add(() =>
    vs.workspace.onDidChangeWorkspaceFolders(
      guard("a folder change", () => {
        const folders = vs.workspace.workspaceFolders ?? [];
        if (view) view.description = folders.length > 1 ? folders[0].name : undefined;
        if (!host || hostKey !== currentKey()) void restart();
      }),
    ),
  );
  ctx.subscriptions.push(...subs);

  function currentKey(): string {
    const folder = vs.workspace.workspaceFolders?.[0];
    const cli = deps.findProgram(config().cliPath)?.path;
    return folder && cli ? `${cli}\n${folder.uri.fsPath}` : "";
  }

  // What the welcome view of a missing program names: the kind of machine and the install command's system.
  exec("setContext", "codeArena.hostKind", hostKindOf(remoteName));
  exec("setContext", "codeArena.installOs", installOs(deps.platform));
  // The first state is set before anything can fail, so the views show the chat (or the problem) from the start.
  onStatus(last);
  try {
    syncMcp();
  } catch (e) {
    fail("the tool servers", e);
  }
  if (config().startOnOpen) startHost();

  return {
    stop: async () => {
      stopped = true;
      try {
        mcpProvider?.dispose();
        mcpProvider = null;
        tracker.dispose();
        broker.setReady(false);
        endWorking?.();
        endWorking = null;
        reviews.setReady(false);
        views?.dispose();
        if (restarting) await restarting;
      } catch (e) {
        fail("stopping", e);
      }
      const h = host;
      host = null;
      try {
        await h?.quit();
      } catch (e) {
        fail("stopping the program", e);
      }
    },
  };
}
