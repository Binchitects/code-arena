// The editor tracker: watches the active editor, its selection, unsaved files, open tabs and the active file's
// diagnostics, and says them to the driver as `editor_state` / `editor_diagnostics`. Only the selected text (capped)
// is ever sent of a file's contents. Sends only while ready; resend() says both again.
import type * as VS from "vscode";
import { REVIEW_SOURCE } from "./ask-actions";
import { Clock } from "./host";
import { MAX_DIAGNOSTICS, MAX_DIAG_MESSAGE, MAX_LIST, MAX_SELECTION_BYTES, capUtf8, relPath } from "./protocol";

export const STATE_DEBOUNCE_MS = 150;
export const DIAG_DEBOUNCE_MS = 300;

const SEVERITY = ["error", "warning", "info", "hint"] as const;

export class Tracker {
  private ready = false;
  private timers: { state: unknown; diag: unknown } = { state: null, diag: null };
  private lastState = "";
  private lastDiag = "";
  private known = new Set<string>(); // fsPaths of documents last seen dirty

  constructor(
    private readonly vs: typeof VS,
    private readonly send: (o: Record<string, unknown>) => void,
    private readonly clock: Clock,
  ) {}

  /** Registers the listeners; the returned disposables go to the extension's subscriptions. */
  start(): VS.Disposable[] {
    const { window: w, workspace: ws, languages } = this.vs;
    const state = (): void => this.later("state");
    const both = (): void => {
      this.later("state");
      this.later("diag");
    };
    return [
      w.onDidChangeActiveTextEditor(both),
      w.onDidChangeTextEditorSelection(state),
      w.tabGroups.onDidChangeTabs(state),
      ws.onDidChangeTextDocument((e) => {
        // Typing in a clean file turns it dirty; typing in a dirty one changes nothing here.
        if (e.document.isDirty !== this.known.has(e.document.uri.fsPath)) state();
      }),
      ws.onDidSaveTextDocument(state),
      ws.onDidCloseTextDocument(state),
      languages.onDidChangeDiagnostics((e) => {
        const a = w.activeTextEditor?.document.uri.fsPath;
        if (a !== undefined && e.uris.some((u) => u.fsPath === a)) this.later("diag");
      }),
    ];
  }

  setReady(r: boolean): void {
    this.ready = r;
    if (!r) this.cancel();
  }

  /** Says both again (after a (re)ready and the page's hello), even when nothing changed. */
  resend(): void {
    if (!this.ready) return;
    this.cancel();
    this.lastState = "";
    this.lastDiag = "";
    this.sendState();
    this.sendDiagnostics();
  }

  /** Says a change of the editor's state that waits for its moment now: what is asked next leans on it. */
  flush(): void {
    if (this.timers.state === null) return;
    this.clock.clearTimeout(this.timers.state);
    this.timers.state = null;
    this.sendState();
  }

  dispose(): void {
    this.ready = false;
    this.cancel();
  }

  private cancel(): void {
    for (const k of ["state", "diag"] as const) {
      if (this.timers[k] !== null) this.clock.clearTimeout(this.timers[k]);
      this.timers[k] = null;
    }
  }

  private later(kind: "state" | "diag"): void {
    if (!this.ready) return;
    if (this.timers[kind] !== null) this.clock.clearTimeout(this.timers[kind]);
    this.timers[kind] = this.clock.setTimeout(
      () => {
        this.timers[kind] = null;
        if (kind === "state") this.sendState();
        else this.sendDiagnostics();
      },
      kind === "state" ? STATE_DEBOUNCE_MS : DIAG_DEBOUNCE_MS,
    );
  }

  private folder(): string | null {
    return this.vs.workspace.workspaceFolders?.[0]?.uri.fsPath ?? null;
  }

  private activeFile(): { rel: string; doc: VS.TextDocument; ed: VS.TextEditor } | null {
    const folder = this.folder();
    const ed = this.vs.window.activeTextEditor;
    if (!folder || !ed || ed.document.uri.scheme !== "file") return null;
    const rel = relPath(folder, ed.document.uri.fsPath);
    return rel === null ? null : { rel, doc: ed.document, ed };
  }

  private sendState(): void {
    if (!this.ready) return;
    const folder = this.folder();
    if (!folder) return;
    const a = this.activeFile();
    let selection: unknown = null;
    let text: string | null = null;
    let truncated = false;
    if (a) {
      const s = a.ed.selection;
      selection = {
        start: { line: s.start.line + 1, col: s.start.character + 1 },
        end: { line: s.end.line + 1, col: s.end.character + 1 },
      };
      if (!s.isEmpty) {
        const c = capUtf8(a.doc.getText(s), MAX_SELECTION_BYTES);
        text = c.text;
        truncated = c.truncated;
      }
    }
    const dirty: string[] = [];
    const known = new Set<string>();
    for (const d of this.vs.workspace.textDocuments) {
      if (!d.isDirty || d.uri.scheme !== "file") continue;
      known.add(d.uri.fsPath);
      const r = relPath(folder, d.uri.fsPath);
      if (r !== null) dirty.push(r);
    }
    this.known = known;
    const open = new Set<string>();
    for (const g of this.vs.window.tabGroups.all) {
      for (const t of g.tabs) {
        const u = (t.input as { uri?: VS.Uri } | null | undefined)?.uri;
        if (!u || u.scheme !== "file") continue;
        const r = relPath(folder, u.fsPath);
        if (r !== null) open.add(r);
      }
    }
    const msg: Record<string, unknown> = {
      type: "editor_state",
      file: a ? a.rel : null,
      language: a ? a.doc.languageId : null,
      selection,
      text,
      dirty: dirty.sort().slice(0, MAX_LIST),
      open: [...open].sort().slice(0, MAX_LIST),
    };
    if (truncated) msg.truncated = true;
    const key = JSON.stringify(msg);
    if (key === this.lastState) return;
    this.lastState = key;
    this.send(msg);
  }

  private sendDiagnostics(): void {
    if (!this.ready) return;
    const a = this.activeFile();
    if (!a) return;
    const items = this.vs.languages
      .getDiagnostics(a.doc.uri)
      // The findings of a review are the reviewer's words, not the file's problems: they are not said back as such.
      .filter((d) => d.source !== REVIEW_SOURCE)
      .map((d) => ({
        line: d.range.start.line + 1,
        col: d.range.start.character + 1,
        severity: SEVERITY[d.severity] ?? "info",
        message: d.message.length > MAX_DIAG_MESSAGE ? d.message.slice(0, MAX_DIAG_MESSAGE) : d.message,
        source: d.source ?? "",
      }))
      .sort((x, y) => SEVERITY.indexOf(x.severity) - SEVERITY.indexOf(y.severity) || x.line - y.line || x.col - y.col)
      .slice(0, MAX_DIAGNOSTICS);
    const msg = { type: "editor_diagnostics", file: a.rel, items };
    const key = JSON.stringify(msg);
    if (key === this.lastDiag) return;
    this.lastDiag = key;
    this.send(msg);
  }
}
