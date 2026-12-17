// The VS Code glue: view, commands, status, log. The host core does the work; this wires it to the editor.
import type * as VS from "vscode";
import { EditorActions } from "./editor-actions";
import { Tracker } from "./editor";
import { Child, Clock, HostCore, Status, realClock } from "./host";
import { noPageHtml, pageHtml } from "./html";
import { McpBroker } from "./mcp";
import { MCP_MISSING, McpProvider, hasMcpApi, registerMcpProvider } from "./mcp-provider";
import { isErrorLine, isHelloLine, redact } from "./protocol";

export interface Deps {
  spawn(cli: string, args: string[], cwd: string): Child;
  getVersion(cli: string): Promise<string>;
  resolveCli(setting: string, extensionPath: string, platform: string, arch: string): string | null;
  readFile(path: string): string;
  chmodExec(path: string): void;
  /** True when the file has an execute bit; when absent the program is always chmod'ed (the old behaviour). */
  isExecutable?(path: string): boolean;
  platform: string;
  arch: string;
  clock?: Clock;
}

export interface Extension {
  /** Resolves once the CLI process is gone. */
  stop(): Promise<void>;
}

const LABEL: Record<string, string> = {
  starting: "starting",
  ready: "",
  dropped: "reconnecting",
  refused: "refused",
  nofolder: "no folder",
  nocli: "program missing",
};

export function createExtension(vs: typeof VS, ctx: VS.ExtensionContext, deps: Deps): Extension {
  const out = vs.window.createOutputChannel("Code Arena");
  const log = (t: string): void => out.appendLine(redact(t));
  const bar = vs.window.createStatusBarItem(vs.StatusBarAlignment.Left, 0);
  bar.command = "codeArena.showLog";

  let view: VS.WebviewView | null = null;
  let host: HostCore | null = null;
  let hostKey = "";
  let restarting: Promise<void> | null = null;
  let stopped = false;
  let last: Status = { state: "starting", text: "" };
  let wasReady = false;
  let pageReady = false;
  const chmodTried = new Set<string>();
  const pendingInserts: string[] = [];

  const sendLine = (o: Record<string, unknown>): boolean => (host ? host.fromPage(JSON.stringify(o), true) === null : false);
  const tracker = new Tracker(vs, (o) => void sendLine(o), deps.clock ?? realClock);
  const postInsert = (text: string): void => {
    void vs.commands.executeCommand("codeArena.chat.focus");
    if (view && pageReady) void view.webview.postMessage({ t: "insert", text });
    else if (pendingInserts.length < 5) pendingInserts.push(text);
  };
  const actions = new EditorActions(vs, { send: sendLine, log: (t) => log(t), insert: postInsert });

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
    if (view) void view.webview.postMessage(m);
  };
  const onStatus = (s: Status): void => {
    last = s;
    bar.text = `$(comment-discussion) Code Arena${LABEL[s.state] ? ": " + LABEL[s.state] : ""}`;
    bar.tooltip = s.text || undefined;
    bar.show();
    // The driver takes editor_* silently before the page's hello, so a (re)ready sends both at once; the page's
    // hello sends them again (below), which is what a driver that waits for the hello needs.
    const ready = s.state === "ready";
    tracker.setReady(ready);
    broker.setReady(ready);
    if (ready !== wasReady) mcpProvider?.changed();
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
    if (host || restarting || stopped) return;
    const folder = vs.workspace.workspaceFolders?.[0];
    if (!folder) {
      host = null;
      onStatus({ state: "nofolder", text: "Open a folder to use Code Arena." });
      return;
    }
    const setting = config().cliPath;
    const cli = deps.resolveCli(setting, ctx.extensionPath, deps.platform, deps.arch);
    if (!cli) {
      host = null;
      onStatus({
        state: "nocli",
        text: "No Code Arena program is bundled for this platform. Set codeArena.cliPath to one.",
      });
      return;
    }
    if (setting.trim() === "" && deps.platform !== "win32" && !chmodTried.has(cli)) {
      // A zip or a file copy may drop the execute bit of the bundled program; put it back once, and say so if that fails.
      chmodTried.add(cli);
      let needs = true;
      try {
        needs = deps.isExecutable ? !deps.isExecutable(cli) : true;
      } catch {
        needs = true;
      }
      if (needs) {
        try {
          deps.chmodExec(cli);
          log(`made the bundled program executable: ${cli}`);
        } catch (e) {
          const why = e instanceof Error ? e.message : String(e);
          log(`could not make the bundled program executable (${cli}): ${why}`);
          void vs.window.showWarningMessage(
            `Code Arena could not make its bundled program executable (${why}). Run chmod +x on ${cli}, or set codeArena.cliPath.`,
          );
        }
      }
    }
    hostKey = `${cli}\n${folder.uri.fsPath}`;
    host = new HostCore({
      cli,
      cwd: folder.uri.fsPath,
      spawn: deps.spawn,
      getVersion: deps.getVersion,
      onLine: (line) => {
        if (isErrorLine(line) && broker.onError(line)) return;
        post({ t: "in", line });
      },
      onMcpLine: (line) => broker.onLine(line),
      mcp: () => config().registerMcpServers && hasMcpApi(vs),
      onStatus,
      onDiffContent: (m) => actions.onDiffContent(m),
      log,
      logDriverOutput: () => config().logDriverOutput,
      clock: deps.clock,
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
      } finally {
        restarting = null;
        startHost();
      }
    });
    restarting = p;
    return p;
  };

  const html = (w: VS.Webview): string => {
    const root = vs.Uri.joinPath(ctx.extensionUri, "media", "page");
    let src: string;
    try {
      src = deps.readFile(vs.Uri.joinPath(root, "index.html").fsPath);
    } catch {
      return noPageHtml(w.cspSource, "The Code Arena page is missing from this install. Reinstall the extension.");
    }
    return pageHtml(src, w.cspSource, (rel) => w.asWebviewUri(vs.Uri.joinPath(root, ...rel.split("/"))).toString());
  };

  const provider: VS.WebviewViewProvider = {
    resolveWebviewView(v) {
      view = v;
      v.webview.options = { enableScripts: true, localResourceRoots: [vs.Uri.joinPath(ctx.extensionUri, "media")] };
      v.webview.html = html(v.webview);
      v.webview.onDidReceiveMessage((m) => {
        const msg = m as { t?: unknown; line?: unknown } | null;
        if (!msg || typeof msg !== "object") return;
        if (msg.t === "ready") {
          pageReady = true;
          if (host) host.replay();
          else post({ t: "status", state: last.state, text: last.text });
          for (const text of pendingInserts.splice(0)) post({ t: "insert", text });
        } else if (msg.t === "out") {
          const why = host ? host.fromPage(msg.line) : "not connected";
          if (why) log(`dropped a line from the page: ${why}`);
          else if (isHelloLine(msg.line)) tracker.resend();
        } else {
          actions.fromPage(msg as { t?: unknown });
        }
      });
      v.onDidDispose(() => {
        if (view === v) {
          view = null;
          pageReady = false;
        }
      });
      if (!host) startHost();
    },
  };

  ctx.subscriptions.push(
    out,
    bar,
    vs.window.registerWebviewViewProvider("codeArena.chat", provider, { webviewOptions: { retainContextWhenHidden: true } }),
    vs.commands.registerCommand("codeArena.restart", async () => {
      if (restarting) await restarting;
      else if (host && hostKey === currentKey()) host.restart();
      else await restart();
    }),
    vs.commands.registerCommand("codeArena.openChat", () => vs.commands.executeCommand("codeArena.chat.focus")),
    vs.commands.registerCommand("codeArena.refreshMcpServers", () => {
      broker.invalidate();
      mcpProvider?.changed();
    }),
    vs.commands.registerCommand("codeArena.showLog", () => out.show(true)),
    vs.commands.registerCommand("codeArena.addSelection", () => actions.addSelection()),
    vs.commands.registerCommand("codeArena.addFile", (arg) => actions.addFile(arg)),
    ...actions.register(),
    ...tracker.start(),
    vs.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("codeArena.cliPath")) void restart();
      if (e.affectsConfiguration("codeArena.registerMcpServers")) {
        // The hello says what the client can do, so the program starts again with the new answer.
        syncMcp();
        void restart().then(() => mcpProvider?.changed());
      }
    }),
    vs.workspace.onDidChangeWorkspaceFolders(() => {
      if (!host || hostKey !== currentKey()) void restart();
    }),
  );

  function currentKey(): string {
    const folder = vs.workspace.workspaceFolders?.[0];
    const cli = deps.resolveCli(config().cliPath, ctx.extensionPath, deps.platform, deps.arch);
    return folder && cli ? `${cli}\n${folder.uri.fsPath}` : "";
  }

  syncMcp();
  if (config().startOnOpen) startHost();

  return {
    stop: async () => {
      stopped = true;
      mcpProvider?.dispose();
      mcpProvider = null;
      tracker.dispose();
      if (restarting) await restarting;
      const h = host;
      host = null;
      await h?.quit();
    },
  };
}
