// A fake of the parts of the VS Code API the extension uses, with emitters the tests fire by hand.
"use strict";
const path = require("node:path");

function emitter() {
  const fns = [];
  const ev = (fn) => { fns.push(fn); return { dispose() { const i = fns.indexOf(fn); if (i >= 0) fns.splice(i, 1); } }; };
  ev.fire = (e) => fns.slice().forEach((f) => f(e));
  ev.count = () => fns.length;
  return ev;
}

class Position { constructor(line, character) { this.line = line; this.character = character; } }
class Range {
  constructor(start, end) { this.start = start; this.end = end; }
  get isEmpty() { return this.start.line === this.end.line && this.start.character === this.end.character; }
}

const mkUri = (scheme, p) => ({
  scheme, path: p, fsPath: p,
  toString: () => `${scheme}:${p}`,
});

class EventEmitter {
  constructor() { const fns = []; this.fns = fns; this.event = (fn) => { fns.push(fn); return { dispose() { const i = fns.indexOf(fn); if (i >= 0) fns.splice(i, 1); } }; }; }
  fire(d) { this.fns.slice().forEach((f) => f(d)); }
  dispose() { this.fns.length = 0; }
}
class McpHttpServerDefinition {
  constructor(label, uri, headers = {}, version) { this.label = label; this.uri = uri; this.headers = headers; this.version = version; }
}

/** The classes and the parts of `languages` that quick fixes and findings use, with what was registered in `into`. */
function problemsApi(into) {
  into.actions = []; into.found = new Map(); into.progress = [];
  return {
    CodeActionKind: { QuickFix: { value: "quickfix" } },
    CodeAction: class { constructor(title, kind) { this.title = title; this.kind = kind; } },
    Diagnostic: class { constructor(range, message, severity) { this.range = range; this.message = message; this.severity = severity; } },
    ProgressLocation: { SourceControl: 1, Window: 10, Notification: 15 },
    registerCodeActionsProvider: (selector, p, meta) => { into.actions.push({ selector, p, meta }); return { dispose() {} }; },
    createDiagnosticCollection: (name) => ({ name, set(u, d) { into.found.set(u.fsPath, d); }, clear() { into.found.clear(); }, dispose() {} }),
    withProgress: (o, task) => {
      const row = { o, said: [], done: false, cancel: null };
      into.progress.push(row);
      return Promise.resolve(task({ report: (v) => row.said.push(v.message) }, { isCancellationRequested: false, onCancellationRequested: (fn) => { row.cancel = fn; return { dispose() {} }; } })).then((x) => { row.done = true; return x; });
    },
  };
}

function fakeVscode(opts = {}) {
  const root = opts.root ?? "/work/proj";
  const ev = {
    activeEditor: emitter(), selection: emitter(), tabs: emitter(), change: emitter(), save: emitter(),
    close: emitter(), diagnostics: emitter(), config: emitter(), folders: emitter(),
  };
  const st = {
    activeTextEditor: undefined, textDocuments: [], tabGroups: { all: [], onDidChangeTabs: ev.tabs },
    edits: [], diagnostics: new Map(), warnings: [], infos: [], executed: [], shown: [], opened: [], providers: {},
    warnAnswer: undefined, config: { ...(opts.config ?? {}) }, mcp: [], isTrusted: true, throwOpen: false, posted: [], cmds: {}, contexts: {},
  };
  const doc = (fsPath, text, extra = {}) => ({
    get lineCount() { return this.text.split("\n").length; },
    async save() { st.saved = (st.saved ?? 0) + 1; if (st.saveFails) return false; this.isDirty = false; return true; },
    uri: mkUri(extra.scheme ?? "file", fsPath), languageId: extra.languageId ?? "typescript", isDirty: !!extra.isDirty,
    text,
    getText(r) {
      return r ? this.text.slice(this.offsetAt(r.start), this.offsetAt(r.end)) : this.text;
    },
    offsetAt(p) { return this.text.split("\n").slice(0, p.line).reduce((n, l) => n + l.length + 1, 0) + p.character; },
    positionAt(n) { const before = this.text.slice(0, n).split("\n"); return new Position(before.length - 1, before[before.length - 1].length); },
  });
  // A tab is closed as the editor does it: it is gone, and is said after.
  st.tabGroups.close = async (tab) => { for (const g of st.tabGroups.all) g.tabs = g.tabs.filter((t) => t !== tab); ev.tabs.fire({ opened: [], closed: [tab], changed: [] }); return true; };
  const problems = problemsApi(st);
  const vs = {
    Position, Range, EventEmitter,
    CodeActionKind: problems.CodeActionKind, CodeAction: problems.CodeAction, Diagnostic: problems.Diagnostic, ProgressLocation: problems.ProgressLocation,
    ...(opts.noMcp ? {} : { McpHttpServerDefinition }),
    DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
    WorkspaceEdit: class { constructor() { this.edits = []; } replace(uri, range, text) { this.edits.push({ uri, range, text }); } },
    ThemeColor: class { constructor(id) { this.id = id; } },
    StatusBarAlignment: { Left: 1, Right: 2 },
    Uri: {
      parse: (v) => { const u = mkUri("https", v); u.toString = () => v; return u; },
      file: (p) => mkUri("file", p),
      from: ({ scheme, path: p }) => mkUri(scheme, p),
      joinPath: (b, ...p) => mkUri(b.scheme, path.posix.join(b.fsPath, ...p)),
    },
    window: {
      createOutputChannel: () => (st.out ??= { lines: [], appendLine(s) { this.lines.push(s); }, show() {}, dispose() {} }),
      createStatusBarItem: () => ({ show() {}, hide() {}, dispose() {} }),
      createTreeView: () => ({ dispose() {} }),
      showErrorMessage: async () => undefined,
      registerWebviewViewProvider: (id, p) => { st.view = p; return { dispose() {} }; },
      get activeTextEditor() { return st.activeTextEditor; },
      onDidChangeActiveTextEditor: ev.activeEditor,
      onDidChangeTextEditorSelection: ev.selection,
      tabGroups: st.tabGroups,
      showTextDocument: async (d, o) => { st.shown.push({ d, o }); return {}; },
      showWarningMessage: async (m, ...items) => { st.warnings.push({ m, items }); return st.warnAnswer; },
      showInformationMessage: async (m) => { st.infos.push(m); return st.infoAnswer; },
      showInputBox: async (o) => { (st.boxes ??= []).push(o); return typeof st.words === "function" ? st.words(o) : st.words; },
      showQuickPick: async (items, o) => { (st.picks ??= []).push({ items, o }); return st.pick?.(items); },
      withProgress: problems.withProgress,
    },
    commands: {
      registerCommand: (id, fn) => { st.cmds[id] = fn; return { dispose() {} }; },
      executeCommand: async (id, ...a) => { if (id === "setContext") { st.contexts[a[0]] = a[1]; return; } st.executed.push([id, ...a]); if (st.onCommand) return st.onCommand(id, ...a); },
    },
    lm: opts.noMcp ? undefined : { registerMcpServerDefinitionProvider: (id, p) => { const r = { id, p, disposed: false }; st.mcp.push(r); return { dispose() { r.disposed = true; } }; } },
    languages: {
      getDiagnostics: (u) => st.diagnostics.get(u.fsPath) ?? [],
      onDidChangeDiagnostics: ev.diagnostics,
      registerCodeActionsProvider: problems.registerCodeActionsProvider,
      createDiagnosticCollection: problems.createDiagnosticCollection,
    },
    workspace: {
      get workspaceFolders() { return opts.folders === undefined ? [{ uri: mkUri("file", root), name: "p" }] : opts.folders; },
      get isTrusted() { return st.isTrusted; },
      get textDocuments() { return st.textDocuments; },
      getConfiguration: () => ({ get: (k) => ({ cliPath: opts.cliPath ?? "", startOnOpen: true, ...st.config })[k] }),
      onDidChangeConfiguration: ev.config,
      onDidChangeWorkspaceFolders: ev.folders,
      onDidChangeTextDocument: ev.change,
      onDidSaveTextDocument: ev.save,
      onDidCloseTextDocument: ev.close,
      registerTextDocumentContentProvider: (scheme, p) => { st.providers[scheme] = p; return { dispose() {} }; },
      applyEdit: async (e) => {
        st.edits.push(e.edits);
        if (st.editRefused) return false;
        for (const { uri, range, text } of e.edits) {
          const d = st.textDocuments.find((x) => x.uri.fsPath === uri.fsPath);
          d.text = d.text.slice(0, d.offsetAt(range.start)) + text + d.text.slice(d.offsetAt(range.end));
          d.isDirty = true;
          ev.change.fire({ document: d });
        }
        return true;
      },
      openTextDocument: async (u) => { if (st.throwOpen) throw new Error("nope"); st.opened.push(u); return st.textDocuments.find((d) => d.uri.fsPath === u.fsPath) ?? doc(u.fsPath, ""); },
    },
  };
  return { vs, ev, st, root, doc, Position, Range };
}

module.exports = { fakeVscode, problemsApi, Position, Range, McpHttpServerDefinition };
