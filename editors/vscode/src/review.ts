// Review Changes: a review of the changes by the program's reviewer, its findings in the Problems list. The program
// does the review and keeps it (`review_*` in docs/editor-protocol.md); this asks for it, shows how it goes and where the
// findings are, and says back which one the person put away.
import type * as VS from "vscode";
import type { Clock } from "./host";
import { AskActions, Asked, REVIEW_SOURCE } from "./ask-actions";
import { plainLine, relPath, safeRel } from "./protocol";

const TYPE_RE = /^\{\s*(?:"to_face"\s*:\s*\d{1,9}\s*,\s*)?"type"\s*:\s*"(review|review_step)"/;
const MOST_FINDINGS = 200;
const GET_MS = 5000;
/** The first and the longest a finding's text may be in the list. */
const MOST_TITLE = 300;
const MOST_WHY = 2000;

const obj = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const line = (v: unknown): number => (typeof v === "number" && Number.isInteger(v) && v >= 1 && v < 10_000_000 ? v : 1);

export interface Finding {
  index: number;
  /** From the folder that is open, as the diff was made there. */
  path: string;
  line: number;
  end: number;
  severity: string;
  title: string;
  why: string;
  fix: string;
  open: boolean;
}

export interface Review {
  run: number;
  status: string;
  findings: Finding[];
  error: string;
  defaultBase: string;
  branch: string;
  /** The program can review for security faults alone (it says `focus`, if only as null). */
  focused: boolean;
}

/** A `review` message as it is kept here; a finding whose path leads out of the folder is left out. */
export function reviewOf(m: Record<string, unknown>): Review {
  const findings = (Array.isArray(m.findings) ? m.findings : []).slice(0, MOST_FINDINGS).flatMap((x, i): Finding[] => {
    const f = obj(x);
    const path = safeRel(str(f.path).replace(/^\.\//, ""));
    const title = str(f.title).trim();
    if (path === null || title === "") return [];
    const start = line(f.line);
    return [
      {
        index: typeof f.index === "number" ? f.index : i,
        path,
        line: start,
        end: Math.max(start, line(f.end_line)),
        severity: str(f.severity),
        title: plainLine(title, MOST_TITLE),
        why: str(f.why).trim().slice(0, MOST_WHY),
        fix: str(f.fix).trim().slice(0, MOST_WHY),
        open: f.state === undefined || f.state === "open",
      },
    ];
  });
  return {
    run: typeof m.run === "number" ? m.run : 0,
    status: str(m.status),
    findings,
    error: str(m.error),
    defaultBase: str(m.default_base),
    branch: str(m.branch),
    focused: "focus" in m,
  };
}

export interface ReviewDeps {
  /** One line to the program (false: not written). */
  send(o: Record<string, unknown>): boolean;
  /** One request for an answer, through the project rule. */
  request(o: Record<string, unknown>): Asked;
  ready(): boolean;
  show(): void;
  ask: AskActions;
  clock: Clock;
}

export class Reviews {
  private found: VS.DiagnosticCollection | null = null;
  private last: Review | null = null;
  /** The run before the review begun from here, which is told of as it ends (null: none was begun, or it is told). */
  private mine: number | null = null;
  private progress: { say(text: string): void; end(): void } | null = null;
  private readonly waiters = new Set<(r: Review | null) => void>();

  constructor(
    private readonly vs: typeof VS,
    private readonly d: ReviewDeps,
  ) {}

  register(): VS.Disposable[] {
    const { languages, CodeActionKind } = this.vs;
    const out: VS.Disposable[] = [];
    if (typeof languages.createDiagnosticCollection === "function") {
      this.found = languages.createDiagnosticCollection("codeArena.review");
      out.push(this.found);
    }
    if (typeof languages.registerCodeActionsProvider === "function" && CodeActionKind) {
      out.push(
        languages.registerCodeActionsProvider(
          { scheme: "file" },
          { provideCodeActions: (doc, _range, ctx) => this.quickFixes(doc, ctx) },
          { providedCodeActionKinds: [CodeActionKind.QuickFix] },
        ),
      );
    }
    return out;
  }

  /** The program is ready (its review, if it holds one, is asked for), or gone (what it found goes too). */
  setReady(ready: boolean): void {
    this.last = null;
    this.mine = null;
    this.found?.clear();
    this.endProgress();
    for (const w of [...this.waiters]) w(null);
    if (ready) this.d.send({ type: "review_get" });
  }

  onLine(text: string): void {
    const type = TYPE_RE.exec(text.slice(0, 64))?.[1];
    if (!type) return;
    let m: Record<string, unknown>;
    try {
      m = obj(JSON.parse(text));
    } catch {
      return;
    }
    if (type === "review_step") {
      if (this.last?.status === "running" && (typeof m.run !== "number" || m.run === this.last.run)) this.progress?.say(plainLine(str(m.text), 120));
      return;
    }
    const now = reviewOf(m);
    this.last = now;
    this.paint(now);
    if (now.status === "running") this.beginProgress();
    else {
      this.endProgress();
      if (this.mine !== null && now.run > this.mine) {
        this.mine = null;
        this.tell(now);
      }
    }
    for (const w of [...this.waiters]) w(now);
  }

  // ---- the commands ----

  /** `codeArena.reviewChanges`: which changes, then the review. */
  async start(): Promise<void> {
    const w = this.vs.window;
    if (!this.d.ready()) {
      this.d.show();
      void w.showWarningMessage("Code Arena is not running, so nothing is reviewed. Its view says why.");
      return;
    }
    // The branches are read anew each time: another may be checked out since.
    const known = await this.get();
    if (known === null) {
      void w.showWarningMessage("Code Arena did not answer. Try again, or see its log.");
      return;
    }
    if (known.status === "running") {
      void w.showInformationMessage("A review is running already.");
      return;
    }
    const base = known.defaultBase;
    const items: (VS.QuickPickItem & { ask: Record<string, unknown> })[] = [{ label: "Uncommitted changes", detail: "What is changed since the last commit, new files too.", ask: { base: null } }];
    if (base && base !== known.branch) {
      items.push({ label: `This branch over ${plainLine(base, 60)}`, description: plainLine(known.branch, 60), detail: "All that this branch changes.", ask: { base } });
    }
    if (known.focused) items.push({ label: "Security review", detail: "The uncommitted changes, for security faults alone.", ask: { base: null, focus: "security" } });
    const pick = await w.showQuickPick(items, { title: "Review Changes", placeHolder: "What to review. The model reads the changes: it costs tokens and may take minutes." });
    if (!pick) return;
    const before = this.last?.run ?? known.run;
    const how = this.d.request({ type: "review_start", ...pick.ask });
    if (how === "sent") this.mine = before;
    else if (how === "off") void w.showWarningMessage("Code Arena is not running, so nothing is reviewed.");
  }

  /** `codeArena.fixFinding`, a quick fix's. */
  async fix(index: unknown): Promise<void> {
    const f = this.finding(index);
    if (f) await this.d.ask.fixFinding(f);
  }

  /** `codeArena.dismissFinding`, a quick fix's. */
  dismiss(index: unknown): void {
    if (this.finding(index)) this.d.send({ type: "review_finding", index, state: "dismissed" });
  }

  private finding(index: unknown): Finding | null {
    return this.last?.findings.find((f) => f.index === index) ?? null;
  }

  private get(): Promise<Review | null> {
    return new Promise((resolve) => {
      const done = (r: Review | null): void => {
        this.d.clock.clearTimeout(timer);
        this.waiters.delete(done);
        resolve(r);
      };
      const timer = this.d.clock.setTimeout(() => done(null), GET_MS);
      this.waiters.add(done);
      if (!this.d.send({ type: "review_get" })) done(null);
    });
  }

  // ---- what is shown ----

  private paint(r: Review): void {
    const folder = this.vs.workspace.workspaceFolders?.[0];
    if (!this.found || !folder) return;
    this.found.clear();
    const { Diagnostic, DiagnosticSeverity: S, Position, Range, Uri } = this.vs;
    const by = new Map<string, VS.Diagnostic[]>();
    for (const f of r.findings) {
      if (!f.open) continue;
      const range = new Range(new Position(f.line - 1, 0), new Position(f.end - 1, 10_000));
      const d = new Diagnostic(range, f.why ? `${f.title}\n${f.why}` : f.title, f.severity === "error" ? S.Error : f.severity === "warning" ? S.Warning : S.Information);
      d.source = REVIEW_SOURCE;
      d.code = f.index + 1;
      const list = by.get(f.path);
      if (list) list.push(d);
      else by.set(f.path, [d]);
    }
    for (const [path, list] of by) this.found.set(Uri.joinPath(folder.uri, ...path.split("/")), list);
  }

  private quickFixes(doc: VS.TextDocument, ctx: VS.CodeActionContext): VS.CodeAction[] {
    const folder = this.vs.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const file = folder && doc.uri.scheme === "file" ? relPath(folder, doc.uri.fsPath) : null;
    return ctx.diagnostics.flatMap((d) => {
      const f = d.source === REVIEW_SOURCE && typeof d.code === "number" ? this.finding(d.code - 1) : null;
      if (!f || f.path !== file) return [];
      const action = (title: string, command: string): VS.CodeAction => {
        const a = new this.vs.CodeAction(title, this.vs.CodeActionKind.QuickFix);
        a.diagnostics = [d];
        a.command = { command, title, arguments: [f.index] };
        return a;
      };
      return [action("Fix with Code Arena", "codeArena.fixFinding"), action("Dismiss this finding", "codeArena.dismissFinding")];
    });
  }

  private beginProgress(): void {
    if (this.progress || typeof this.vs.window.withProgress !== "function") return;
    let end = (): void => undefined;
    const over = new Promise<void>((r) => (end = r));
    const me = { say: (_: string): void => undefined, end };
    this.progress = me;
    void this.vs.window.withProgress({ location: this.vs.ProgressLocation.Notification, title: "Code Arena reviews the changes", cancellable: true }, (p, token) => {
      me.say = (message) => p.report({ message });
      token.onCancellationRequested(() => this.d.send({ type: "review_stop" }));
      return over;
    });
  }

  private endProgress(): void {
    this.progress?.end();
    this.progress = null;
  }

  private tell(r: Review): void {
    const w = this.vs.window;
    if (r.status === "failed") void w.showErrorMessage(`The review failed: ${plainLine(r.error, 300) || "no reason was given"}`);
    else if (r.status === "done") {
      const n = r.findings.filter((f) => f.open).length;
      if (n === 0) void w.showInformationMessage("The review found nothing to fix.");
      else {
        void w.showInformationMessage(`${n} ${n === 1 ? "finding" : "findings"} in the changes.`, "Show Problems").then((c) => {
          if (c === "Show Problems") void this.vs.commands.executeCommand("workbench.actions.view.problems");
        });
      }
    }
  }
}
