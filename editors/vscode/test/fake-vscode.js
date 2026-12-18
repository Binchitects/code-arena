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

function fakeVscode(opts = {}) {
  const root = opts.root ?? "/work/proj";
  const ev = {
    activeEditor: emitter(), selection: emitter(), tabs: emitter(), change: emitter(), save: emitter(),
    close: emitter(), diagnostics: emitter(), config: emitter(), folders: emitter(),
  };
  const st = {
    activeTextEditor: undefined, textDocuments: [], tabGroups: { all: [], onDidChangeTabs: ev.tabs },
    diagnostics: new Map(), warnings: [], infos: [], executed: [], shown: [], opened: [], providers: {},
    warnAnswer: undefined, config: { ...(opts.config ?? {}) }, mcp: [], isTrusted: true, throwOpen: false, posted: [], cmds: {}, contexts: {},
  };
  const doc = (fsPath, text, extra = {}) => ({
    uri: mkUri(extra.scheme ?? "file", fsPath), languageId: extra.languageId ?? "typescript", isDirty: !!extra.isDirty,
    text,
    getText(r) {
      if (!r) return text;
      const lines = text.split("\n");
      const at = (p) => lines.slice(0, p.line).reduce((n, l) => n + l.length + 1, 0) + p.character;
      return text.slice(at(r.start), at(r.end));
    },
  });
  const vs = {
    Position, Range, EventEmitter,
    ...(opts.noMcp ? {} : { McpHttpServerDefinition }),
    DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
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
      showInformationMessage: async (m) => { st.infos.push(m); return undefined; },
    },
    commands: {
      registerCommand: (id, fn) => { st.cmds[id] = fn; return { dispose() {} }; },
      executeCommand: async (id, ...a) => { if (id === "setContext") { st.contexts[a[0]] = a[1]; return; } st.executed.push([id, ...a]); },
    },
    lm: opts.noMcp ? undefined : { registerMcpServerDefinitionProvider: (id, p) => { const r = { id, p, disposed: false }; st.mcp.push(r); return { dispose() { r.disposed = true; } }; } },
    languages: {
      getDiagnostics: (u) => st.diagnostics.get(u.fsPath) ?? [],
      onDidChangeDiagnostics: ev.diagnostics,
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
      openTextDocument: async (u) => { if (st.throwOpen) throw new Error("nope"); st.opened.push(u); return doc(u.fsPath, ""); },
    },
  };
  return { vs, ev, st, root, doc, Position, Range };
}

module.exports = { fakeVscode, Position, Range, McpHttpServerDefinition };
