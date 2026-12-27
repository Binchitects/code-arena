// What the app's page knows and does, apart from how it is drawn: how things stand, the one list, the row on the screen
// with its thread, the boxes with the words in them, and the lines both ways. The engine tells everything; the page asks
// for what a screen shows. What the thread holds is the page's own store (`stream.ts`), which its chat in a browser
// fills in the same way.
import { batch, createSignal } from "solid-js";
import { createStore, produce, reconcile, unwrap } from "solid-js/store";
import { prepend } from "../older.ts";
import { type Waiting, waitingOf } from "../queue.ts";
import { connectPhone, items, onMessage, send, session, setItems, setTasks } from "../stream.ts";
import { EMPTY, type Box, type Way, added, arrived, going, returned, tooLong, unsure, wrote } from "./box.ts";
import { out } from "./gate.ts";
import { itemsOf, openAsBefore, usedOf } from "./kept.ts";
import type { Line } from "./lines.ts";
import { type App, type ArenaState, type Open, follows } from "./may.ts";
import { type Face, Nav, type Past, type Screen, rowOf } from "./nav.ts";
import { type List, NONE, type Row, nameOf, taken } from "./rows.ts";

/** The engine's words when it had a fault and began anew: it knows nothing of the page then. */
export const FAULT = "The app had a fault and started once more. What you wrote is kept.";
/** Its words when it had another and stopped: it hears nothing until "Start again" was pressed on the shell's screen.
 * Once it has begun anew it says `app_state` by itself. */
export const DOWN = "The app had a fault again and stopped. Press Start again; what you wrote is kept.";
/** What is said of something that was asked for and did not come. */
export const NOT_COME = "This did not come. Try again.";

/** The row name New's box goes by. */
export const NEW = "new";

const str = (v: unknown): string | undefined => (typeof v === "string" && v ? v : undefined);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
const list_ = (v: unknown): any[] => (Array.isArray(v) ? v : []);

// ---- how things stand ----

const nothing = (): App => ({ computer: {}, arena: {}, computers: [], can: [], rights: [], whileWorking: "queue", version: "" });
export const [app, setApp] = createStore<App>(nothing());
/** Whether the engine said how things stand. */
export const [there, setThere] = createSignal(false);

export const [list, setList] = createStore<List>({ ...NONE });
/** More rows are on their way. */
export const [more, setMore] = createSignal(false);

/** Sentences for the person that belong to nothing on the screen, the newest last. */
export const [notes, setNotes] = createSignal<{ id: number; text: string }[]>([]);
let noted = 0;
/** The first one said on the screen that is shown: another screen is not covered by what was said on one before. */
let here = 0;
const leaving = new Map<number, ReturnType<typeof setTimeout>>();
export function note(text: string): void {
  const id = ++noted;
  setNotes((l) => [...l.filter((n) => n.text !== text), { id, text }].slice(-3));
  leaving.set(id, setTimeout(() => unnote(id), 9000));
}
export function unnote(id: number): void {
  clearTimeout(leaving.get(id));
  leaving.delete(id);
  setNotes((l) => l.filter((n) => n.id !== id));
}
/** The person went on: what they were told on the screen before the last one goes. What was said just as they went stays. */
function wentOn(): void {
  for (const n of notes()) if (n.id < here) unnote(n.id);
  here = noted + 1;
}

// ---- the screens ----

export const [screen, setScreen] = createSignal<Screen>({ at: "work" });
let nav: Nav | undefined;
export const goTo = (s: Screen): void => nav?.open(s);
export const goTab = (at: "work" | "history" | "new"): void => nav?.tab(at);
export const goBack = (): void => nav?.back();
/** Another face of the open chat. */
export const goFace = (at: Face): void => void (open() && nav?.face(at, open()!.row));
export const goInstead = (s: Screen): void => nav?.instead(s);

// ---- the row on the screen ----

export const [open, setOpen] = createSignal<Open | undefined>();
/** Where the thread shown goes on further back. */
export const [earlier, setEarlier] = createStore<{ before?: string; loading: boolean }>({ loading: false });
/** The running turn's name, for Stop. */
export const [turn, setTurn] = createSignal<number | undefined>();
/** Stop was pressed, for the turn of that name. */
export const [stopping, setStopping] = createSignal<number | undefined>();

export type Queue = { items: Waiting[]; held?: string; waits?: string; says?: string; error?: string };
export const [queue, setQueue] = createStore<Queue>({ items: [] });

export type Job = { id: string; kind: string; title: string; state: string; started_ms?: number; ended_ms?: number; result?: string; ask?: string; scope?: { edits?: boolean; mode?: string } };
export type Agent = { id: string; title: string; status: string; assistant?: string; now?: string; began?: number; ms?: number; model?: string; edits?: boolean; calls?: number };
export type Loop = { id: number; every_words?: string; prompt: string; runs?: number; last?: string };
/** The session's work beside its turns. */
export const [beside, setBeside] = createStore<{ jobs: Job[]; agents: Agent[]; loops: Loop[] }>({ jobs: [], agents: [], loops: [] });

export const nowName = (row: string): string => nameOf(list, row);
export const findRow = (row: string | undefined): Row | undefined => (row === undefined ? undefined : list.rows.find((r) => r.row === nameOf(list, row)));
export const openRow = (): Row | undefined => findRow(open()?.row);

/** What was asked for the open row last, so that it is asked anew when another way is open, and only then. */
let asked = "";
/** Counts the rows that were opened: a row that only gets another name is the same one still, with what is written in it. */
export const [opened, setOpened] = createSignal(0);
/** Counts what makes everything asked before worth nothing: the engine began anew, the computer is back. */
let epoch = 0;
/** The page of the thread a hit of the search is on. */
let at_: string | undefined;

function clear(): void {
  batch(() => {
    setItems([]);
    setEarlier({ before: undefined, loading: false });
    setTurn(undefined);
    setStopping(undefined);
    setQueue(reconcile({ items: [] }));
    setBeside(reconcile({ jobs: [], agents: [], loops: [] }));
    setTasks({ plan: null, goal: null, next: [], plan_left: null, interrupted: false, checklist: null, waiting: 0, jobs: [] });
    // The store of the thread is told of a session at rest.
    onMessage({ type: "state", running: false, messages: [] });
  });
}

/** The screen shows this row, or none. */
function show(row: string | undefined, before?: string): void {
  const now = open();
  if (now?.row === row && at_ === before) return;
  if (now && !row) send({ type: "phone_leave" });
  asked = "";
  at_ = before;
  clear();
  if (row) setOpened((n) => n + 1);
  setOpen(row ? { row, how: "asked", write: false } : undefined);
  if (!row) return;
  const r = findRow(row);
  if (r && (r.state === "failed" || r.state === "interrupted") && !r.seen) send({ type: "page_seen", row });
  look();
}

/** Asks for the open row's thread the best way there is now, if that is not what was asked last. */
function look(): void {
  const o = open();
  if (!o || !there()) return;
  // What is on the list says which way it goes; with the list not there yet, nothing is known.
  if (!list.there) return;
  const r = openRow();
  const follow = at_ === undefined && follows(app, r);
  // A chat that has just begun is followed before the list knows it, and that is no other way.
  const key = [follow, r?.way ?? (follow ? (o.row.startsWith("c:") ? "arena" : "computer") : ""), epoch].join(" ");
  if (key === asked) return;
  const lost = o.how === "followed" && o.way === "computer" && session.running && app.computer.away !== false;
  if (lost && !(follow && r?.way === "computer")) {
    // It works there still: what is on the screen stays, whatever else could be shown of the chat.
    if (o.lost === undefined) setOpen({ ...o, write: false, lost: app.computer.since ?? Date.now() });
    return;
  }
  asked = key;
  if (follow) {
    setOpen({ ...o, how: "asked", lost: undefined, why: undefined, error: undefined });
    send({ type: "phone_follow", row: o.row });
  } else read();
}

/** The chat as it can be read through another way, though the computer works in it. */
export function readOtherWay(): void {
  const o = open();
  if (!o) return;
  setOpen({ ...o, lost: undefined, how: "asked", way: undefined });
  asked = "";
  look();
}

/** A page of the thread, as it is or as it was kept. */
function read(why?: string): void {
  const o = open();
  if (!o) return;
  setOpen({ ...o, how: "asked", lost: undefined, why, error: undefined, arena: undefined, write: false });
  void ask({ type: "phone_thread", row: o.row, ...(at_ !== undefined ? { before: at_ } : {}) }).then((m) => {
    const now = open();
    if (!now || nowName(now.row) !== nowName(o.row) || now.how !== "asked") return;
    if (m.type !== "phone_thread") return setOpen({ ...now, how: "none", error: str(m.text) ?? now.why });
    batch(() => {
      const was = unwrap(items).slice();
      const next = openAsBefore(was, itemsOf(m.messages, false));
      setItems(next);
      setEarlier({ before: str(m.before), loading: false });
      const way = m.way as Open["way"];
      setOpen({ ...now, how: next.length || !m.error ? "read" : "none", way, title: str(m.title) ?? now.title, folder: str(m.folder) ?? now.folder, at: num(m.at), error: str(m.error) });
      onMessage({ type: "status", running: false, mode: m.mode });
    });
  });
}

/** Messages before the first one shown. */
export function loadEarlier(): void {
  const [o, before] = [open(), earlier.before];
  if (!o || !before || earlier.loading) return;
  setEarlier("loading", true);
  void ask({ type: "phone_thread", row: o.row, before }).then((m) => {
    if (open()?.row !== o.row || earlier.before !== before) return;
    if (m.type !== "phone_thread" || (m.error && !list_(m.messages).length)) {
      setEarlier({ before: undefined, loading: false });
      return note(str(m.error) ?? str(m.text) ?? "The earlier messages did not come.");
    }
    batch(() => {
      const came = itemsOf(m.messages, false);
      setItems(produce((l) => prepend(l, came)));
      setEarlier({ before: str(m.before), loading: false });
    });
  });
}

function takeQueue(m: Record<string, unknown>): void {
  setQueue(reconcile({ items: waitingOf(m.items), held: str(m.held), waits: str(m.waits), says: str(m.says) }, { key: "id" }));
}

/** The session as it is, said whole. What of the thread is as it was keeps its place on the screen. */
function takeState(m: Line): void {
  const o = open()!;
  const running = m.running === true;
  batch(() => {
    const was = unwrap(items).slice();
    onMessage({ ...m, messages: [], earlier: 0 });
    const next = openAsBefore(was, [...itemsOf(m.messages, running), ...unwrap(items)]);
    setItems(was);
    setItems(reconcile(next, { key: null, merge: true }));
    const first = num(m.first_turn);
    setEarlier({ before: num(m.earlier) && first !== undefined ? String(first) : undefined, loading: false });
    setTurn(running ? num(m.turn_started_at) : undefined);
    if (!running) setStopping(undefined);
    takeQueue({ items: m.queued, ...(m.queue as object | undefined) });
    if (m.while_working === "steer" || m.while_working === "queue") setApp("whileWorking", m.while_working);
    setOpen({ ...o, how: "followed", title: str(m.title) ?? o.title, folder: str(m.folder) ?? o.folder, error: undefined, lost: undefined });
  });
}

// ---- the boxes ----

export const [boxes, setBoxes] = createStore<Record<string, Box>>({});
export const boxFor = (row: string): Box => boxes[nowName(row)] ?? EMPTY;
const putBox = (row: string, b: Box) => void setBoxes(nowName(row), reconcile(b));
/** Whose words went under a name, so that a word on them finds its box. */
const rowOfKey = new Map<string, string>();
const drafts = new Map<string, ReturnType<typeof setTimeout>>();

const fresh = () => `p-${crypto.randomUUID()}`;

function keepDraft(row: string, soon = false): void {
  clearTimeout(drafts.get(row));
  const say = () => {
    drafts.delete(row);
    const b = boxFor(row);
    // Words too long for a message are too long for the engine too: what was kept last stays kept.
    if (!tooLong(b.text)) send({ type: "page_draft", row: nowName(row), text: b.text });
  };
  if (soon) say();
  else drafts.set(row, setTimeout(say, 400));
}

/** The drafts that wait to be kept are kept now: the app goes out of sight. */
export function keepDrafts(): void {
  for (const row of [...drafts.keys()]) keepDraft(row, true);
}

export function write(row: string, text: string): void {
  putBox(row, wrote(boxFor(row), text));
  keepDraft(row);
}

/** Sends a box's words; they stand in it until the session says that it has them. */
function sendWords(row: string, line: (key: string, text: string) => Record<string, unknown>): string | undefined {
  const g = going(boxFor(row), fresh);
  putBox(row, g.box);
  if (!("key" in g)) return undefined;
  rowOfKey.set(g.key, row);
  if (!send(line(g.key, g.box.text))) back(g.key, "The app is not ready yet. Try again.");
  return g.key;
}

export const sendTo = (row: string, when: Way): void =>
  void sendWords(row, (key, text) => ({ type: "phone_send", row: nowName(row), text, key, when }));

function gone(key: unknown): void {
  const row = typeof key === "string" ? rowOfKey.get(key) : undefined;
  if (row === undefined) return;
  putBox(row, arrived(boxFor(row), key));
  keepDraft(row, true);
}

/** Words that did not go: back in their box, and why. */
function back(key: unknown, why: string): boolean {
  const row = typeof key === "string" ? rowOfKey.get(key) : undefined;
  if (row === undefined) return false;
  putBox(row, returned(boxFor(row), key, why));
  keepDraft(row, true);
  return true;
}

// ---- something new ----

export type Folder = { path: string; name: string; model?: string; used?: number };
/** What New is set to; its words are the box `new`. */
export const [fresh_, setFresh] = createStore<{ kind: "chat" | "task"; folder?: string; edits: boolean; arena: boolean; model?: string }>({ kind: "chat", edits: false, arena: false });

/** Begins what New is set to; `arena`: a chat through Arena. */
export function begin(arena: boolean): void {
  sendWords(NEW, (key, text) =>
    arena
      ? { type: "arena_new", text, key, ...(fresh_.model ? { model: fresh_.model } : {}) }
      : { type: "phone_new", folder: fresh_.folder, kind: fresh_.kind, text, key, ...(fresh_.kind === "task" ? { edits: fresh_.edits } : {}) },
  );
}

function begun(m: Line): void {
  if (typeof m.key !== "string" || !rowOfKey.has(m.key)) return;
  if (m.error) return void back(m.key, String(m.error));
  gone(m.key);
  if (screen().at !== "new") return;
  if (typeof m.row === "string") nav?.instead({ at: "chat", row: m.row });
  else nav?.tab("work");
}

// ---- what is asked ----

let last = 0;
const waits = new Map<number, (m: Line) => void>();
/** Asks the engine: its answer, or the note that says why there is none. */
export function ask(m: Record<string, unknown>): Promise<Line> {
  const n = ++last;
  return new Promise((done) => {
    waits.set(n, done);
    if (!send({ ...m, n })) answer({ type: "app_note", n, text: NOT_COME });
  });
}

function answer(m: Line): boolean {
  const done = typeof m.n === "number" ? waits.get(m.n) : undefined;
  if (!done) return false;
  waits.delete(m.n!);
  done(m);
  return true;
}

/** Whatever was asked before will not be answered any more. */
function dropAsked(text = NOT_COME): void {
  for (const [n, done] of [...waits]) {
    waits.delete(n);
    done({ type: "app_note", n, text });
  }
}

export function moreRows(): void {
  if (!list.after || more()) return;
  setMore(true);
  void ask({ type: "phone_list", after: list.after }).then((m) => {
    if (m.type === "phone_list") takeList(m);
    setMore(false);
  });
}

/** The list asked for once more, by the person's hand. */
export const refresh = (): Promise<unknown> => ask({ type: "phone_list" }).then((m) => void (m.type === "phone_list" && takeList(m)));

export function stop(): void {
  const [o, at] = [open(), turn()];
  if (!o || at === undefined) return;
  setStopping(at);
  send({ type: "phone_stop", row: o.row, turn: at });
}

/** The question a row waits with: the shell's own sheet has its whole words, and is the only place for a yes. */
export const openQuestion = (row: string, id: unknown): void => void send({ type: "page_open", what: "ask", row: nowName(row), id });
export const openShell = (what: "pair" | "arena" | "settings" | "about"): void => void send({ type: "page_open", what });

// ---- what comes ----

/** The page can be told things (again): it is, from the beginning. */
let again: ReturnType<typeof setTimeout> | undefined;
function ready(): void {
  clearTimeout(again);
  send({ type: "page_ready" });
  // Until the engine said how things stand it may not have heard: it was beginning.
  again = setTimeout(ready, 3000);
}

/** The engine began anew, or stopped, and was not heard since: what is said to it meanwhile may fall on nothing. */
let unheard = false;
/** It stopped, and its next word on how things stand says that it was started again. */
let stopped = false;
function anew(): void {
  unheard = true;
  epoch++;
  told.clear();
  dropAsked();
  batch(() => {
    for (const row of Object.keys(boxes)) putBox(row, unsure(boxes[row]!));
    setMore(false);
    setStopping(undefined);
    const o = open();
    // Nothing is followed by an engine that began anew: a turn on the screen is asked for once more.
    if (o) setOpen({ ...o, how: "asked", lost: undefined });
  });
  // One that stopped hears nothing: it is told that the page is there when it is heard again.
  if (stopped) clearTimeout(again);
  else ready();
}

function takeList(m: Line): void {
  const next = taken(unwrap(list), m);
  const was = open();
  batch(() => {
    setList(reconcile(next, { key: "row", merge: true }));
    // A box follows its row's name, and so does the screen.
    for (const row of Object.keys(boxes)) {
      const now = nameOf(next, row);
      if (now === row) continue;
      setBoxes(produce((b) => {
        b[now] = b[now] ? added(b[now], b[row]!.text) : b[row]!;
        delete b[row];
      }));
    }
    if (was) {
      const now = nameOf(next, was.row);
      if (now !== was.row) {
        setOpen({ ...was, row: now });
        nav?.renamed(was.row, now);
      }
    }
  });
  look();
}

function takeApp(m: Line): void {
  clearTimeout(again);
  if (stopped) {
    stopped = false;
    ready();
  }
  if (unheard) {
    unheard = false;
    // Words sent while it was not heard: it may have been down, and says nothing of what it never got. They stand
    // in their box, and go again under their first name: taken once, if they had arrived.
    batch(() => {
      for (const row of Object.keys(boxes)) putBox(row, unsure(boxes[row]!));
    });
  }
  const [wasAway, arenaWas] = [app.computer.away, app.arena.away];
  batch(() => {
    setApp(
      reconcile({
        computer: (m.computer as App["computer"]) ?? {},
        arena: (m.arena as App["arena"]) ?? {},
        computers: list_(m.computers),
        can: list_(m.can),
        rights: list_(m.rights),
        top: str(m.top),
        whileWorking: m.while_working === "steer" ? "steer" : m.while_working === "queue" ? "queue" : app.whileWorking,
        newer: str(m.newer),
        version: str(m.version) ?? "",
      }),
    );
    setThere(true);
  });
  // The line was away and is back: what was followed on it is not any more.
  if (wasAway !== false && app.computer.away === false) {
    epoch++;
    // The list says next which rows go through it: a chat open through Arena is not asked for there once more before.
    if (open() && list.there && openRow()?.way !== "computer") return void setTimeout(look, 1500);
  } else if (arenaWas === true && app.arena.away === false && open()?.how !== "followed") epoch++;
  look();
}

function takeNote(m: Line): void {
  const text = str(m.text) ?? "";
  // It began anew, or stopped: either way it knows nothing of the page any more.
  if ((text === FAULT || text === DOWN) && !m.of) {
    stopped = text === DOWN;
    note(text);
    return anew();
  }
  if (back(m.key, text)) return;
  if (answer(m)) return;
  const o = open();
  const here = o && typeof m.row === "string" && nowName(m.row) === nowName(o.row);
  if (m.of === "phone_follow") {
    if (!here) return;
    // It cannot be followed now. What can be read of it is; when the list says another way, or the same one anew, it is
    // asked for again.
    asked = "";
    return read(text);
  }
  if (m.of === "page_draft" || m.of === "phone_leave" || m.of === "page_ready" || !text) return;
  if (here && m.of === "phone_stop") setStopping(undefined);
  note(text);
}
/** Whether kept words of a row were asked for since the page is there. */
const told = new Set<string>();
/** The words New had the last time. */
export function askNewsDraft(): void {
  if (told.has(NEW) || !there()) return;
  told.add(NEW);
  // A row's kept words are said when the row is first asked for; `new` is the name of New's.
  void ask({ type: "phone_thread", row: NEW });
}

export function heard(m: Line): void {
  switch (m.type) {
    case "app_state":
      return takeApp(m);
    case "phone_list":
      if (!answer(m)) takeList(m);
      return;
    case "app_note":
      return takeNote(m);
    case "app_draft":
      if (typeof m.row === "string" && typeof m.text === "string") putBox(m.row, added(boxFor(m.row), m.text));
      return;
    case "app_words": {
      const o = open();
      const row = o && screen().at === "chat" ? o.row : NEW;
      write(row, added(boxFor(row), String(m.text ?? "")).text);
      if (row === NEW) nav?.tab("new");
      return;
    }
    case "app_go":
      if (m.to === "row" && typeof m.row === "string") nav?.open({ at: "chat", row: m.row });
      else if (m.to === "work" || m.to === "history" || m.to === "new") nav?.tab(m.to);
      return;
    case "phone_new":
    case "arena_new":
      return begun(m);
  }
  if (typeof m.row === "string") ofRow(m);
  else answer(m);
}

/** A message of a row's session. */
function ofRow(m: Line): void {
  // Words that arrived are told by their name, whichever row is on the screen by now.
  if (m.type === "took" || m.type === "user" || m.type === "queued" || m.type === "deferred") gone(m.key);
  if (m.type === "refused") {
    if (!back(m.key, str(m.reason) ?? "It was not taken.") && str(m.reason)) note(str(m.reason)!);
    return;
  }
  const o = open();
  if (!o || nowName(m.row!) !== nowName(o.row)) return void answer(m);
  switch (m.type) {
    case "phone_follow": {
      if (m.error) return read(str(m.error));
      const way = openRow()?.way === "arena" ? "arena" : "computer";
      return void setOpen({ ...o, how: "followed", way, write: m.write === true, why: str(m.why), error: undefined, lost: undefined });
    }
    case "phone_leave":
      // Asked for by the page itself, it says nothing.
      if (!m.why) return;
      // The computer tells no more of it: nothing here knows when its turn ends, so none is shown as running. It is
      // not asked for again by itself while the list says the same of it: what was closed there is not opened there
      // by a phone nobody touched.
      return batch(() => {
        setTurn(undefined);
        setStopping(undefined);
        onMessage({ type: "status", running: false });
        setOpen({ ...o, how: "read", write: false, why: str(m.why) });
      });
    case "state":
      if (at_ !== undefined) return;
      return takeState(m);
    case "arena_state":
      return void setOpen({ ...o, arena: { state: String(m.state), model: str(m.model), by: str(m.by), text: str(m.text), write: m.write === true, again: m.again === true, keep: m.keep === true } satisfies ArenaState });
    case "turn_start":
      setTurn(num(m.at));
      setStopping(undefined);
      return onMessage(m);
    case "turn_end": {
      setTurn(undefined);
      setStopping(undefined);
      const usage = usedOf({ ...(m.usage as object | undefined), ms: num(m.ms) }, m.model);
      // How an answer through Arena broke off is said over the box, with what can be done about it.
      const said = o.way === "arena" && m.ok !== true && m.stopped !== true;
      return onMessage({ ...m, usage, ...(said ? { ok: true, error: undefined } : {}) });
    }
    case "phone_ask":
      if (items.some((x) => x.kind === "ask" && (x.id as unknown) === m.id && !x.answer)) return;
      return onMessage({ type: "ask", id: m.id, tool: m.tool, subject: m.subject, title: m.title, computer_only: m.computer_only });
    case "queue":
      takeQueue(m);
      return onMessage(m);
    case "queue_error":
      return void setQueue("error", str(m.reason) ?? "It could not be done.");
    case "jobs":
      return void setBeside("jobs", reconcile(list_(m.items), { key: "id" }));
    case "agent_tasks":
      return void setBeside("agents", reconcile(list_(m.items), { key: "id" }));
    case "loops":
      return void setBeside("loops", reconcile(list_(m.items), { key: "id" }));
    case "agent":
      return void setBeside("agents", produce((l) => {
        const i = l.findIndex((a) => a.id === m.id);
        if (i < 0) l.unshift(m as unknown as Agent);
        else Object.assign(l[i]!, m);
      }));
    default:
      if (!answer(m)) onMessage(m);
  }
}

// ---- the beginning ----

export function start(past: Past, hash: string): Nav {
  connectPhone({ open: ready, message: heard, out: (v) => out(v, open()?.row) });
  nav = new Nav(past, hash, (s) => {
    batch(() => {
      setScreen(s);
      wentOn();
      const row = rowOf(s);
      show(row === undefined ? undefined : nowName(row), s.at === "chat" ? s.before : at_ !== undefined && row !== undefined ? at_ : undefined);
    });
  });
  return nav;
}
