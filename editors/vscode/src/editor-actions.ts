// What the page and the commands ask of the editor: diffs against the file as it was, revert, open a file, the
// unsaved-changes warning, and text for the chat box. The driver does the file work; this only shows and asks.
import type * as VS from "vscode";
import { Changed, MOST_FILES } from "./turn-changes";
import { ChangePath, MAX_DOC_BYTES, MAX_SELECTION_BYTES, capUtf8, changeFile, changePath, pagePath, prefixByGit, relPath } from "./protocol";

export const BEFORE_SCHEME = "code-arena-before";
/** The texts before that are kept for the diffs open: more than one answer's (`turn-changes.ts`). */
export const MAX_KEPT_DIFFS = 60;
const ASK_MS = 5000;
const BUSY_MS = 150;
const MOST_BUSY = 20;

export interface ActionDeps {
  /** Writes one JSON line to the driver; false when it was not written. */
  send(o: Record<string, unknown>): boolean;
  log(text: string): void;
  /** Puts text at the end of the chat box (and shows the view). */
  insert(text: string): void;
  /** What a change's path begins with for a file of the open folder, as the driver says it (null: it does not say). */
  prefix?(): string | null;
  /** Whether a path is there, for a driver that says no prefix. */
  exists?(path: string): boolean;
  /** Says the editor's state now, so the driver does not hold a revert back for text that was saved a moment ago. */
  fresh?(): void;
}

// The driver reads `call` as a string only, so a number would fail there as "gone".
const callOk = (c: unknown): c is string => typeof c === "string" && c !== "" && c.length <= 200;

const fence = (text: string): string => {
  let n = 3;
  for (const m of text.match(/`{3,}/g) ?? []) n = Math.max(n, m.length + 1);
  return "`".repeat(n);
};

export class EditorActions {
  private readonly before = new Map<string, string>(); // uri string -> text, oldest first
  private readonly asked = new Set<string>(); // `${call}\0${path}` of diff_get lines written
  private readonly waiting = new Map<string, (m: Record<string, unknown>) => void>(); // those asked for `showAll`
  private showing = false;

  constructor(
    private readonly vs: typeof VS,
    private readonly d: ActionDeps,
  ) {}

  /** Registers the virtual document provider and its drop-on-close; disposables for the subscriptions. */
  register(): VS.Disposable[] {
    return [
      this.vs.workspace.registerTextDocumentContentProvider(BEFORE_SCHEME, {
        provideTextDocumentContent: (u) => this.before.get(u.toString()) ?? "",
      }),
      this.vs.workspace.onDidCloseTextDocument((doc) => {
        if (doc.uri.scheme === BEFORE_SCHEME) this.before.delete(doc.uri.toString());
      }),
    ];
  }

  private folder(): string | null {
    return this.vs.workspace.workspaceFolders?.[0]?.uri.fsPath ?? null;
  }

  /** Where a change's path from the driver is: in the open folder, or outside it but in its repository. */
  private change(p: unknown): ChangePath | null {
    const folder = this.folder();
    return folder ? changePath(folder, this.prefix(folder), p) : null;
  }

  private prefix(folder: string): string {
    return this.d.prefix?.() ?? prefixByGit(folder, this.d.exists ?? (() => false));
  }

  private outside(c: ChangePath): void {
    void this.vs.window.showInformationMessage(`${c.sent} is outside the folder that is open here. Open its folder to see it.`);
  }

  /** Whether the editor holds unsaved text of a change's file, one of the repository outside the open folder too (the driver is not told of those). */
  private unsaved(c: ChangePath): boolean {
    const folder = this.folder();
    const whole = folder ? changeFile(folder, this.prefix(folder), c) : null;
    if (whole === null) return false;
    const at = whole.lastIndexOf("/");
    return this.vs.workspace.textDocuments.some((x) => x.isDirty && x.uri.scheme === "file" && relPath(whole.slice(0, at), x.uri.fsPath) === whole.slice(at + 1));
  }

  private fileUri(rel: string): VS.Uri | null {
    const f = this.vs.workspace.workspaceFolders?.[0];
    return f ? this.vs.Uri.joinPath(f.uri, ...rel.split("/")) : null;
  }

  /** A message from the page; true when it was one of ours (handled or refused). */
  fromPage(m: { t?: unknown; [k: string]: unknown }): boolean {
    switch (m.t) {
      case "diff":
        this.askDiff(m.call, m.path);
        return true;
      case "revert":
        void this.askRevert(m.call, m.path);
        return true;
      case "changed":
        this.warnChanged(m.path);
        return true;
      case "open":
        void this.open(m.path, m.line, m.top === true);
        return true;
      default:
        return false;
    }
  }

  private askDiff(call: unknown, path: unknown): void {
    const c = this.change(path);
    if (!callOk(call) || c === null) return this.d.log("dropped a diff request from the page: bad call or path");
    if (c.file === null) return this.outside(c);
    const key = `${String(call)}\0${c.sent}`;
    if (this.d.send({ type: "diff_get", call, path: c.sent })) this.asked.add(key);
  }

  /** The driver's `diff_content`. Only an answer to a request of ours opens a diff. */
  onDiffContent(m: Record<string, unknown>): void {
    const { call, path } = m;
    if (!callOk(call) || typeof path !== "string") return;
    const key = `${String(call)}\0${path}`;
    const waiter = this.waiting.get(key);
    if (waiter) return waiter(m);
    if (!this.asked.delete(key)) return;
    if (typeof m.error === "string") {
      void this.vs.window.showInformationMessage(
        m.error === "gone"
          ? `Code Arena no longer has the earlier version of ${path}.`
          : m.error === "big"
            ? `${path} is too big to show as a change.`
            : `Code Arena could not show the change to ${path}.`,
      );
      return;
    }
    const rel = this.change(path)?.file ?? null;
    const right = rel === null ? null : this.fileUri(rel);
    if (rel === null || right === null || typeof m.before !== "string" || m.before.length > MAX_DOC_BYTES) return;
    const left = this.keep(call, rel, m.before);
    void this.vs.commands.executeCommand("vscode.diff", left, right, `${rel} (Code Arena change)`);
  }

  /** The text before a call, kept as a document the editor can show. */
  private keep(call: string, rel: string, before: string): VS.Uri {
    const left = this.vs.Uri.from({ scheme: BEFORE_SCHEME, path: `/${encodeURIComponent(call)}/${rel}` });
    const k = left.toString();
    this.before.delete(k);
    this.before.set(k, before);
    while (this.before.size > MAX_KEPT_DIFFS) this.before.delete(this.before.keys().next().value as string);
    return left;
  }

  /** One change's text before, asked of the driver; null when it has it no more or does not answer. */
  private async textBefore(c: Changed): Promise<string | null> {
    const key = `${c.call}\0${c.path}`;
    for (let n = 0; n < MOST_BUSY; n++) {
      const m = await new Promise<Record<string, unknown> | null>((resolve) => {
        const timer = setTimeout(() => done(null), ASK_MS);
        const done = (got: Record<string, unknown> | null): void => {
          clearTimeout(timer);
          this.waiting.delete(key);
          resolve(got);
        };
        this.waiting.set(key, done);
        if (!this.d.send({ type: "diff_get", call: c.call, path: c.path })) done(null);
      });
      if (m?.error !== "busy") return typeof m?.before === "string" && m.before.length <= MAX_DOC_BYTES ? m.before : null;
      await new Promise<void>((r) => void setTimeout(r, BUSY_MS));
    }
    return null;
  }

  /** The edits of the last answer in one editor: each file as it was before the answer, and as it is now. `unlisted`: how
   * many files more it changed. */
  async showAll(changes: readonly Changed[], unlisted = 0): Promise<void> {
    // Pressed twice, it is on its way already.
    if (this.showing) return;
    this.showing = true;
    try {
      await this.showEach(changes, unlisted);
    } finally {
      this.showing = false;
    }
  }

  private async showEach(changes: readonly Changed[], unlisted: number): Promise<void> {
    const w = this.vs.window;
    if (changes.length === 0 && unlisted === 0) {
      void w.showInformationMessage("The last answer edited no file. What a command changed is not listed.");
      return;
    }
    const rows: { file: string; left: VS.Uri; right: VS.Uri }[] = [];
    let missing = unlisted + Math.max(0, changes.length - MOST_FILES);
    // One at a time: the driver reads two at most, and the page may ask for one meanwhile.
    for (const c of changes.slice(0, MOST_FILES)) {
      const file = this.change(c.path)?.file ?? null;
      const right = file === null ? null : this.fileUri(file);
      const before = right === null ? null : await this.textBefore(c);
      if (file === null || right === null || before === null) missing++;
      else rows.push({ file, left: this.keep(c.call, file, before), right });
    }
    if (missing > 0) void w.showInformationMessage(`${missing} ${missing === 1 ? "file" : "files"} of the last answer cannot be shown: outside the open folder, only moved, too many, or the earlier text is not kept.`);
    if (rows.length === 0) return;
    const title = "Edits of the last answer (Code Arena)";
    try {
      await this.vs.commands.executeCommand(
        "vscode.changes",
        title,
        rows.map((r) => [r.right, r.left, r.right]),
      );
    } catch {
      // An editor without it: one of them at a time.
      const pick = await w.showQuickPick(rows.map((r) => ({ label: r.file, row: r })), { title });
      if (pick) await this.vs.commands.executeCommand("vscode.diff", pick.row.left, pick.row.right, `${pick.row.file} (Code Arena change)`);
    }
  }

  private async askRevert(call: unknown, path: unknown): Promise<void> {
    const c = this.change(path);
    if (!callOk(call) || c === null) return this.d.log("dropped a revert request from the page: bad call or path");
    const name = c.file ?? c.sent;
    const yes = "Revert";
    const a = await this.vs.window.showWarningMessage(`Revert Code Arena's change to ${name}?`, { modal: true }, yes);
    if (a !== yes) return;
    // The driver looks too, but one before 2.10 does not know the file by this name in a folder inside a repository.
    if (this.unsaved(c)) {
      void this.vs.window.showWarningMessage(`${name} has unsaved changes in the editor, so it was not reverted. Save or undo them first.`);
      return;
    }
    this.d.fresh?.();
    this.d.send({ type: "diff_revert", call, path: c.sent });
  }

  private warnChanged(path: unknown): void {
    const c = this.change(path);
    if (c && this.unsaved(c)) {
      void this.vs.window.showWarningMessage(
        `${c.file ?? c.sent} has unsaved changes in the editor, and Code Arena changed it on disk: save or revert in the editor to choose which to keep.`,
      );
    }
  }

  /** Opens a file. `top`: its path is a change's, from the repository's top; else it is from the open folder. */
  private async open(path: unknown, line: unknown, top: boolean): Promise<void> {
    if (this.vs.workspace.isTrusted === false) return this.d.log("refused to open a file: the workspace is not trusted");
    const folder = this.folder();
    const change = top ? this.change(path) : null;
    if (change && change.file === null) return this.outside(change);
    const rel = top ? (change?.file ?? null) : folder ? pagePath(folder, path) : null;
    const uri = rel === null ? null : this.fileUri(rel);
    if (!uri) return this.d.log("refused to open a path outside the folder");
    try {
      const doc = await this.vs.workspace.openTextDocument(uri);
      const n = typeof line === "number" && Number.isInteger(line) && line >= 1 && line <= 10_000_000 ? line - 1 : 0;
      const p = new this.vs.Position(n, 0);
      await this.vs.window.showTextDocument(doc, { selection: new this.vs.Range(p, p) });
    } catch {
      void this.vs.window.showWarningMessage(`Cannot open ${rel}.`);
    }
  }

  // ---- commands ----

  addSelection(): void {
    const folder = this.folder();
    const ed = this.vs.window.activeTextEditor;
    const rel = folder && ed && ed.document.uri.scheme === "file" ? relPath(folder, ed.document.uri.fsPath) : null;
    if (!ed || rel === null) {
      void this.vs.window.showInformationMessage("Open a file in the folder and select some text first.");
      return;
    }
    const s = ed.selection;
    if (s.isEmpty) {
      void this.vs.window.showInformationMessage("Select some text first.");
      return;
    }
    const c = capUtf8(ed.document.getText(s), MAX_SELECTION_BYTES);
    const f = fence(c.text);
    const end = s.end.character === 0 && s.end.line > s.start.line ? s.end.line : s.end.line + 1;
    const lang = ed.document.languageId.replace(/[^A-Za-z0-9_+.-]/g, "");
    this.d.insert(`@${rel}:${s.start.line + 1}-${end}\n${f}${lang}\n${c.text}\n${f}${c.truncated ? "\n(cut: the selection is longer)" : ""}\n`);
  }

  addFile(arg?: unknown): void {
    const folder = this.folder();
    const given = (arg as { fsPath?: unknown } | null | undefined)?.fsPath;
    const fs = typeof given === "string" ? given : this.vs.window.activeTextEditor?.document.uri.fsPath;
    const rel = folder && typeof fs === "string" ? relPath(folder, fs) : null;
    if (rel === null) {
      void this.vs.window.showInformationMessage("Open a file in the folder first.");
      return;
    }
    this.d.insert(`@${rel} `);
  }
}
