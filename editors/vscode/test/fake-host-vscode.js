"use strict";
// A fake VS Code for the controller: view, webview, status bar, tree view, commands, messages, settings.
const os = require("node:os");
const path = require("node:path");
const { nodeSpawn } = require("../out/node-host.js");
const { problemsApi, Position, Range } = require("./fake-vscode.js");
const FAKE = path.join(__dirname, "fake-driver.js");
function fakeVscode(opts = {}) {
  const clipboard = [], terminals = [], infos = [];
  const cmds = {}, listeners = {}, posted = [], warnings = [], executed = [], errors = [], updates = [], opened = [], contexts = {};
  const tree = { description: undefined };
  const trees = {}, bars = [], quick = [], inputs = [], answers = { quick: [], input: [], warn: [], info: [] };
  class Emitter { constructor() { const fns = []; this.fns = fns; this.event = (fn) => { fns.push(fn); return { dispose() {} }; }; } fire(d) { this.fns.slice().forEach((f) => f(d)); } dispose() {} }
  const msgHandlers = [];
  const out = { lines: [], appendLine(s) { this.lines.push(s); }, show() { this.shown = true; }, dispose() {} };
  const bar = { text: "", visible: false, show() { this.visible = true; }, hide() { this.visible = false; }, dispose() {} };
  let provider = null;
  const uri = (p) => ({ fsPath: p, toString: () => "vsc://" + p });
  const folders = opts.folders === undefined ? [{ uri: uri(os.tmpdir()), name: "t" }] : opts.folders;
  const cfg = { cliPath: opts.cliPath ?? "", startOnOpen: opts.startOnOpen ?? true, ...(opts.cfg ?? {}) };
  const none = () => ({ dispose() {} });
  const seen = {};
  const problems = problemsApi(seen);
  const vs = {
    Position, Range, CodeActionKind: problems.CodeActionKind, CodeAction: problems.CodeAction, Diagnostic: problems.Diagnostic, ProgressLocation: problems.ProgressLocation,
    DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
    languages: { getDiagnostics: () => [], onDidChangeDiagnostics: none, registerCodeActionsProvider: problems.registerCodeActionsProvider, createDiagnosticCollection: problems.createDiagnosticCollection },
    StatusBarAlignment: { Left: 1, Right: 2 },
    ThemeColor: class { constructor(id) { this.id = id; } },
    ThemeIcon: class { constructor(id) { this.id = id; } },
    TreeItem: class { constructor(label, collapsibleState = 0) { this.label = label; this.collapsibleState = collapsibleState; } },
    TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
    EventEmitter: Emitter,
    ConfigurationTarget: { Global: 1, Workspace: 2 },
    env: { openExternal: async (u) => { opened.push(String(u)); return true; }, remoteName: opts.remoteName, clipboard: { writeText: async (t) => { clipboard.push(t); } } },
    Uri: { parse: (v) => ({ fsPath: v, toString: () => v }), file: uri, joinPath: (b, ...p) => uri(path.join(b.fsPath, ...p)) },
    window: {
      createOutputChannel: () => out,
      createTerminal: (o) => { const t = { o, sent: [], shown: false, show() { this.shown = true; }, sendText(text, nl) { this.sent.push([text, nl]); } }; terminals.push(t); return t; },
      showInformationMessage: async (m, ...items) => { infos.push(m); return answers.info.length ? answers.info.shift() : undefined; },
      showWarningMessage: async (m, ...items) => { warnings.push(m); return answers.warn.length ? answers.warn.shift() : undefined; },
      showQuickPick: async (items, o) => { quick.push({ items, o }); const a = answers.quick.shift(); return a ? a(items) : undefined; },
      showInputBox: async (o) => { inputs.push(o); return answers.input.shift(); },
      withProgress: problems.withProgress,
      showErrorMessage: async (m, ...items) => { errors.push({ m, items }); return opts.errorAnswer; },
      showOpenDialog: async () => opts.picked,
      createTreeView: (id, o) => {
        const t = id === "codeArena.problem" ? tree : { description: undefined };
        trees[id] = { id, o, view: t };
        if (id === "codeArena.problem") vs.treeView = { id, o };
        return Object.assign(t, { dispose() {} });
      },
      createStatusBarItem: () => { if (bars.length === 0) { bars.push(bar); return bar; } const b = { text: "", visible: false, show() { this.visible = true; }, hide() { this.visible = false; }, dispose() {} }; bars.push(b); return b; },
      activeTextEditor: undefined, onDidChangeActiveTextEditor: none, onDidChangeTextEditorSelection: none,
      tabGroups: { all: [], onDidChangeTabs: none },
      registerWebviewViewProvider: (id, p, o) => { vs.registered = { id, o }; provider = p; return { dispose() {} }; },
    },
    commands: {
      registerCommand: (id, fn) => { cmds[id] = fn; return { dispose() {} }; },
      executeCommand: async (id, ...a) => { cmds.executed = id; executed.push([id, ...a]); if (id === "setContext") contexts[a[0]] = a[1]; if (cmds[id] && opts.runCommands) return cmds[id](...a); },
    },
    workspace: {
      get workspaceFolders() { return folders; },
      getConfiguration: () => ({ get: (k) => cfg[k], update: async (k, v, t) => { updates.push([k, v, t]); cfg[k] = v; } }),
      onDidChangeConfiguration: (fn) => { listeners.config = fn; return { dispose() {} }; },
      textDocuments: [], onDidChangeTextDocument: none, onDidSaveTextDocument: none, onDidCloseTextDocument: none,
      registerTextDocumentContentProvider: none,
      onDidChangeWorkspaceFolders: (fn) => { listeners.folders = fn; return { dispose() {} }; },
    },
  };
  const webview = {
    options: null, html: "", cspSource: "vsc-cs:",
    asWebviewUri: (u) => ({ toString: () => "wv:" + u.fsPath.replace(/\\/g, "/") }),
    postMessage: async (m) => { posted.push(m); return true; },
    onDidReceiveMessage: (fn) => { msgHandlers.push(fn); return { dispose() {} }; },
  };
  const view = { webview, visible: true, onDidDispose: () => ({}), onDidChangeVisibility: () => ({}) };
  /** The children of a tree view's node (or its roots), as the editor asks the provider. */
  const kids = async (id, n) => trees[id].o.treeDataProvider.getChildren(n);
  const item = (id, n) => trees[id].o.treeDataProvider.getTreeItem(n);
  return { seen, trees, bars, quick, inputs, answers, kids, item, vs, clipboard, terminals, infos, cmds, listeners, posted, warnings, out, bar, view, executed, errors, updates, opened, contexts, tree, webview, send: (m) => msgHandlers.forEach((f) => f(m)), resolve: () => provider.resolveWebviewView(view), cfg };
}

function deps(extra = {}) {
  return {
    spawn: (cli, args, cwd) => nodeSpawn(process.execPath, [FAKE, ...args], cwd),
    getVersion: async () => "9.9.9",
    findProgram: (s) => ({ path: s || "/usr/local/bin/code-arena" }),
    readFile: () => '<html><head><meta http-equiv="Content-Security-Policy" content="x"><script type="module" src="./assets/a.js"></script></head></html>',
    platform: "linux",
    clock: undefined,
    ...extra,
  };
}


module.exports = { fakeVscode, deps, FAKE };
