// What the page and the commands ask of the editor: diffs against the file as it was, revert, open a file, the
// unsaved-changes warning, and text for the chat box. The driver does the file work; this only shows and asks.
import type * as VS from "vscode";
import { MAX_DOC_BYTES, MAX_SELECTION_BYTES, capUtf8, pagePath, relPath, safeRel } from "./protocol";

export const BEFORE_SCHEME = "code-arena-before";
export const MAX_KEPT_DIFFS = 20;

export interface ActionDeps {
  /** Writes one JSON line to the driver; false when it was not written. */
  send(o: Record<string, unknown>): boolean;
  log(text: string): void;
  /** Puts text at the end of the chat box (and shows the view). */
  insert(text: string): void;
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
        void this.open(m.path, m.line);
        return true;
      default:
        return false;
    }
  }

  private askDiff(call: unknown, path: unknown): void {
    const folder = this.folder();
    const rel = folder ? pagePath(folder, path) : null;
    if (!callOk(call) || rel === null) return this.d.log("dropped a diff request from the page: bad call or path");
    const key = `${String(call)}\0${rel}`;
    if (this.d.send({ type: "diff_get", call, path: rel })) this.asked.add(key);
  }

  /** The driver's `diff_content`. Only an answer to a request of ours opens a diff. */
  onDiffContent(m: Record<string, unknown>): void {
    const { call, path } = m;
    if (!callOk(call) || typeof path !== "string") return;
    const key = `${String(call)}\0${path}`;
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
    const rel = safeRel(path);
    const right = rel === null ? null : this.fileUri(rel);
    if (rel === null || right === null || typeof m.before !== "string" || m.before.length > MAX_DOC_BYTES) return;
    const left = this.vs.Uri.from({ scheme: BEFORE_SCHEME, path: `/${encodeURIComponent(String(call))}/${rel}` });
    const k = left.toString();
    this.before.delete(k);
    this.before.set(k, m.before);
    while (this.before.size > MAX_KEPT_DIFFS) this.before.delete(this.before.keys().next().value as string);
    void this.vs.commands.executeCommand("vscode.diff", left, right, `${rel} (Code Arena change)`);
  }

  private async askRevert(call: unknown, path: unknown): Promise<void> {
    const folder = this.folder();
    const rel = folder ? pagePath(folder, path) : null;
    if (!callOk(call) || rel === null) return this.d.log("dropped a revert request from the page: bad call or path");
    const yes = "Revert";
    const a = await this.vs.window.showWarningMessage(`Revert Code Arena's change to ${rel}?`, { modal: true }, yes);
    if (a === yes) this.d.send({ type: "diff_revert", call, path: rel });
  }

  private warnChanged(path: unknown): void {
    const folder = this.folder();
    const rel = folder ? pagePath(folder, path) : null;
    if (!folder || rel === null) return;
    const doc = this.vs.workspace.textDocuments.find(
      (x) => x.isDirty && x.uri.scheme === "file" && relPath(folder, x.uri.fsPath) === rel,
    );
    if (doc) {
      void this.vs.window.showWarningMessage(
        `${rel} has unsaved changes in the editor, and Code Arena changed it on disk: save or revert in the editor to choose which to keep.`,
      );
    }
  }

  private async open(path: unknown, line: unknown): Promise<void> {
    if (this.vs.workspace.isTrusted === false) return this.d.log("refused to open a file: the workspace is not trusted");
    const folder = this.folder();
    const rel = folder ? pagePath(folder, path) : null;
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
