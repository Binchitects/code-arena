// Edit in place: the person chooses lines and says what is to become of them, the program asks the model on the side
// (`inline_edit`), and the new lines are shown as a compare of the file with what it would be. Accept puts them in as one
// edit of the editor's, which one Undo takes back, and saves nothing; until then nothing of the file is touched. One at a
// time, and only as long as the file has the text the model was asked about.
import type * as VS from "vscode";
import type { Asked } from "./ask-actions";
import { MAX_DOC_BYTES, parsedLine, plainLine, relPath } from "./protocol";
import { compareVersions } from "./program";

export const PROPOSAL_SCHEME = "code-arena-proposal";
/** The first program that knows `inline_edit`: an older one would leave it unanswered. */
export const FIRST_WITH_INLINE = "2.10.0";
/** The program's own limits of a selection, in lines and in characters. */
const MOST_LINES = 400;
const MOST_CHARS = 24_000;
/** What is sent of the text around the lines, in characters: the program takes the nearest of it. */
const MOST_BEFORE = 12_000;
const MOST_AFTER = 4_000;

export interface InPlaceDeps {
  /** One request for an answer, through the project rule. */
  request(o: Record<string, unknown>): Asked;
  /** Writes one JSON line to the program; false when it was not written. */
  send(o: Record<string, unknown>): boolean;
  /** Shows the chat (or, when the program is not ready, the view that says why). */
  show(): void;
  ready(): boolean;
  /** The version the program said, and how to have a newer one. */
  version(): string | null;
  updateHint(): string;
  /** Sets a context key for the menus. */
  context(key: string, value: unknown): void;
}

/** Lines of a file as they were when the model was asked about them. Offsets are into `whole`. */
interface Place {
  uri: VS.Uri;
  /** The file from the open folder. */
  file: string;
  language: string;
  /** First and last line, 0-based. */
  start: number;
  end: number;
  whole: string;
  from: number;
  to: number;
}

interface Asking {
  id: string;
  place: Place;
  /** Ends the wait: what the program said, or null when it was given up. */
  done(m: Record<string, unknown> | null): void;
}

interface Proposal {
  place: Place;
  text: string;
  uri: VS.Uri;
}

const linesOf = (p: Place): string => `${p.start === p.end ? `line ${p.start + 1}` : `lines ${p.start + 1} to ${p.end + 1}`} of ${plainLine(p.file, 200)}`;

/** The last `most` characters, from a line's start where there is one. */
export function nearestBefore(text: string, most = MOST_BEFORE): string {
  if (text.length <= most) return text;
  const cut = text.slice(-most);
  return cut.slice(cut.indexOf("\n") + 1);
}

/** The first `most` characters, to a line's end where there is one. */
export function nearestAfter(text: string, most = MOST_AFTER): string {
  if (text.length <= most) return text;
  const line = text.lastIndexOf("\n", most - 1);
  return text.slice(0, line < 0 ? most : line + 1);
}

/** What differs of two texts, in whole lines: how many characters are the same at their start and at their end. */
export function differing(old: string, now: string): { head: number; tail: number } {
  const [a, b] = [old, now].map((t) => t.split(/(?<=\n)/));
  const least = Math.min(a.length, b.length);
  let i = 0;
  while (i < least && a[i] === b[i]) i++;
  let j = 0;
  while (j < least - i && a[a.length - 1 - j] === b[b.length - 1 - j]) j++;
  const size = (l: string[]): number => l.reduce((n, x) => n + x.length, 0);
  return { head: size(a.slice(0, i)), tail: size(a.slice(a.length - j)) };
}

export class EditInPlace {
  private asking: Asking | null = null;
  private proposal: Proposal | null = null;
  /** The last words and the file they were about: in the box again until an edit of it is accepted. */
  private last: { file: string; words: string } | null = null;
  private n = 0;
  private readonly me = Math.random().toString(36).slice(2, 12);

  constructor(
    private readonly vs: typeof VS,
    private readonly d: InPlaceDeps,
  ) {}

  register(): VS.Disposable[] {
    const ws = this.vs.workspace;
    return [
      ws.registerTextDocumentContentProvider(PROPOSAL_SCHEME, {
        provideTextDocumentContent: (u) => {
          const p = this.proposal;
          return p?.uri.toString() === u.toString() ? withText(p.place, p.text) : "";
        },
      }),
      ws.onDidChangeTextDocument((e) => {
        // Told of a file that is saved too, with its text as it was.
        const place = this.place();
        if (place && same(e.document.uri, place.uri) && e.document.getText() !== place.whole) this.end(`${plainLine(place.file, 200)} changed, so its edit in place ended.`);
      }),
      ws.onDidCloseTextDocument((doc) => {
        // While its proposal is open the file is one side of it, and closing that is what ends it.
        if (this.asking && same(doc.uri, this.asking.place.uri)) this.end(`${plainLine(this.asking.place.file, 200)} was closed, so its edit in place ended.`);
      }),
      this.vs.window.tabGroups.onDidChangeTabs((e) => {
        const { closed } = e as { closed?: readonly VS.Tab[] };
        if (this.proposal && closed?.some((t) => this.shows(t)) && !this.tab()) this.end();
      }),
    ];
  }

  /** The program is ready, or no more: what it was asked is not answered, and the person may be in another folder. */
  setReady(ready: boolean): void {
    if (!ready) this.end("Code Arena stopped, so the edit in place ended.");
  }

  /** The program's line, when it is the answer to what is asked now. */
  onLine(line: string): void {
    if (!this.asking || !line.slice(0, 64).includes('"inline_edited"')) return;
    const m = parsedLine(line);
    if (m?.type === "inline_edited" && m.id === this.asking.id) this.asking.done(m);
  }

  /** `codeArena.editSelection`. */
  async start(): Promise<void> {
    if (this.taken()) return;
    const place = this.chosen();
    if (place) await this.ask(place, this.last?.file === place.file ? this.last.words : "");
  }

  /** `codeArena.changeProposalWords`: other words for the same lines. The proposal stays until there are some. */
  async again(): Promise<void> {
    const p = this.proposal;
    if (!p) return this.none();
    await this.ask(p.place, this.last?.words ?? "", p);
  }

  /** `codeArena.rejectProposal`. */
  reject(): void {
    if (!this.proposal) return this.none();
    this.end();
  }

  /** `codeArena.acceptProposal`: one edit of the lines that differ, not saved. */
  async accept(): Promise<void> {
    const p = this.proposal;
    if (!p) return this.none();
    // Taken: pressed twice it is put in once, and the change it makes to the file is not someone's.
    this.proposal = null;
    this.d.context("codeArena.proposal", false);
    const { place, text } = p;
    const file = plainLine(place.file, 200);
    const w = this.vs.window;
    let doc: VS.TextDocument | null = null;
    try {
      doc = await this.vs.workspace.openTextDocument(place.uri);
    } catch {
      /* the file is gone: said below */
    }
    if (doc?.getText() !== place.whole) {
      this.close(p);
      void w.showWarningMessage(`${file} is not as it was when the edit was proposed, so nothing was changed.`);
      return;
    }
    const { head, tail } = differing(place.whole.slice(place.from, place.to), text);
    const edit = new this.vs.WorkspaceEdit();
    edit.replace(place.uri, new this.vs.Range(doc.positionAt(place.from + head), doc.positionAt(place.to - tail)), text.slice(head, text.length - tail));
    if (!(await this.vs.workspace.applyEdit(edit))) {
      this.close(p);
      void w.showWarningMessage(`The editor did not take the edit of ${file}, so nothing was changed.`);
      return;
    }
    this.last = null;
    // The file with its unsaved text is shown before the compare goes.
    const at = new this.vs.Position(place.start, 0);
    await w.showTextDocument(doc, { selection: new this.vs.Range(at, at), preview: false });
    this.close(p);
  }

  // ---- asking ----

  /** Whether one is open already, which is said. */
  private taken(): boolean {
    const w = this.vs.window;
    if (this.asking) void w.showInformationMessage("An edit in place is being asked for already. Cancel it first, or wait for it.");
    else if (this.proposal) void w.showInformationMessage("A proposed edit is open already. Accept or reject it first.");
    else return false;
    return true;
  }

  private none(): void {
    void this.vs.window.showInformationMessage("There is no proposed edit.");
  }

  /** The lines the person chose, whole; null when they cannot be asked about, which is said. */
  private chosen(): Place | null {
    const no = (words: string): null => {
      void this.vs.window.showInformationMessage(words);
      return null;
    };
    if (!this.d.ready()) {
      this.d.show();
      return no("Code Arena is not running, so nothing was asked. Its view says why.");
    }
    const version = this.d.version();
    if (version !== null && (compareVersions(version, FIRST_WITH_INLINE) ?? 0) < 0) {
      return no(`Edit in place needs Code Arena ${FIRST_WITH_INLINE} or newer, and ${version} is installed. ${this.d.updateHint()}`);
    }
    const ed = this.vs.window.activeTextEditor;
    const folder = this.vs.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const file = ed && folder && ed.document.uri.scheme === "file" ? relPath(folder, ed.document.uri.fsPath) : null;
    if (!ed || file === null) return no("Open a file of the folder first.");
    if (ed.selections.length > 1) return no("Edit in place takes one selection, not several.");
    const doc = ed.document;
    const s = ed.selection;
    const start = s.start.line;
    const end = s.end.character === 0 && s.end.line > start ? s.end.line - 1 : s.end.line;
    const whole = doc.getText();
    if (whole.length > MAX_DOC_BYTES) return no(`${plainLine(file, 200)} is too big to edit in place.`);
    const from = doc.offsetAt(new this.vs.Position(start, 0));
    const to = end + 1 < doc.lineCount ? doc.offsetAt(new this.vs.Position(end + 1, 0)) : whole.length;
    // Counted as the program does, by characters and not by their halves.
    if (end - start + 1 > MOST_LINES || to - from > 2 * MOST_CHARS || [...whole.slice(from, to)].length > MOST_CHARS) {
      return no(`Choose fewer lines: ${MOST_LINES} lines or ${MOST_CHARS.toLocaleString("en-US")} characters at most.`);
    }
    return { uri: doc.uri, file, language: doc.languageId, start, end, whole, from, to };
  }

  /** Asks for the words and then for the edit, and shows it. `instead`: the proposal it takes the place of. */
  private async ask(place: Place, words: string, instead: Proposal | null = null): Promise<void> {
    const w = this.vs.window;
    const said = await w.showInputBox({ title: "Edit in Place", prompt: `What to do with ${linesOf(place)}`, placeHolder: "Say what to change", value: words });
    if (said === undefined || said.trim() === "") return;
    // The box was open for a while: another may have been asked for, or the file is not what it was.
    if (this.proposal !== instead) return;
    if (this.asking) return void this.taken();
    this.last = { file: place.file, words: said };
    const doc = this.vs.workspace.textDocuments.find((x) => same(x.uri, place.uri));
    if (doc?.getText() !== place.whole) {
      void w.showWarningMessage(`${plainLine(place.file, 200)} changed meanwhile, so nothing was asked. Choose the lines again.`);
      return;
    }
    const id = `code-${this.me}-${++this.n}`;
    const whole = place.whole;
    const how = this.d.request({
      type: "inline_edit",
      id,
      path: place.file,
      language: place.language,
      instruction: said,
      before: nearestBefore(whole.slice(0, place.from)),
      text: whole.slice(place.from, place.to),
      after: nearestAfter(whole.slice(place.to)),
    });
    if (how === "off") {
      this.d.show();
      void w.showWarningMessage("Code Arena is not running, so nothing was asked. Its view says why.");
    }
    if (how !== "sent") return;
    if (instead) this.end();
    const m = await this.answer(id, place);
    if (m === null) return;
    if (typeof m.text !== "string") {
      const why = typeof m.error === "string" ? plainLine(m.error, 400) : "";
      if ((await w.showWarningMessage(why || "The edit in place failed.", "Try Again")) === "Try Again" && !this.taken()) await this.ask(place, said);
    } else if (m.text === whole.slice(place.from, place.to)) {
      void w.showInformationMessage("The model changed nothing.");
    } else await this.propose(place, m.text, id);
  }

  /** Waits for the answer, with a message that can be cancelled; null when it is given up. */
  private answer(id: string, place: Place): Promise<Record<string, unknown> | null> {
    const got = new Promise<Record<string, unknown> | null>((resolve) => {
      const done = (m: Record<string, unknown> | null): void => {
        if (this.asking?.id === id) this.asking = null;
        resolve(m);
      };
      this.asking = { id, place, done };
    });
    const o = { location: this.vs.ProgressLocation.Notification, title: `Code Arena edits ${linesOf(place)}`, cancellable: true };
    void this.vs.window.withProgress(o, (_, token) => {
      token.onCancellationRequested(() => {
        if (this.asking?.id === id) this.end();
      });
      return got;
    });
    return got;
  }

  // ---- the proposal ----

  private async propose(place: Place, text: string, id: string): Promise<void> {
    const uri = this.vs.Uri.from({ scheme: PROPOSAL_SCHEME, path: `/${id}/${place.file}` });
    const p: Proposal = { place, text, uri };
    this.proposal = p;
    this.d.context("codeArena.proposal", true);
    const at = new this.vs.Position(place.start, 0);
    try {
      await this.vs.commands.executeCommand("vscode.diff", place.uri, uri, `${place.file} (proposed edit)`, { preview: false, selection: new this.vs.Range(at, at) });
    } catch (e) {
      if (this.proposal === p) this.end();
      throw e;
    }
    // Ended while it opened: nothing of it stays.
    if (this.proposal !== p) this.close(p);
  }

  private place(): Place | null {
    return (this.asking ?? this.proposal)?.place ?? null;
  }

  /** What is asked is given up and what is proposed dropped; `why` is said when there was one. */
  private end(why?: string): void {
    const { asking, proposal } = this;
    if (!asking && !proposal) return;
    if (asking) {
      this.d.send({ type: "inline_edit_stop", id: asking.id });
      asking.done(null);
    }
    if (proposal) {
      this.proposal = null;
      this.d.context("codeArena.proposal", false);
      this.close(proposal);
    }
    if (why) void this.vs.window.showInformationMessage(why);
  }

  private shows(t: VS.Tab, p = this.proposal): boolean {
    const right = (t.input as { modified?: VS.Uri } | null | undefined)?.modified;
    return right !== undefined && p !== null && same(right, p.uri);
  }

  private tab(p = this.proposal): VS.Tab | undefined {
    return this.vs.window.tabGroups.all.flatMap((g) => [...g.tabs]).find((t) => this.shows(t, p));
  }

  private close(p: Proposal): void {
    const tab = this.tab(p);
    // Closed by the person in the same moment: there is nothing left to close.
    if (tab) this.vs.window.tabGroups.close(tab).then(undefined, () => undefined);
  }
}

const same = (a: VS.Uri, b: VS.Uri): boolean => a.toString() === b.toString();

/** The file as it would be. */
const withText = (p: Place, text: string): string => p.whole.slice(0, p.from) + text + p.whole.slice(p.to);
