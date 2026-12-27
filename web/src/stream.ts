// The live stream to Code Arena, and the thread as the page shows it. Everything the session does arrives here as
// one JSON message at a time; the thread is a store, so a streamed token changes one text node.
import { createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { pathsOf, severalOf, type Mode as CallsMode, type Tool, callOf, decidedBy, modeOf as callsModeOf } from "./calls.ts";
import { canRate, endLine, ratingOf, startedHere } from "./answer.ts";
import { type Item, answerCame, askCame, current, fromStored, lastAnswer, lateCame, nowWaiting, questionCame, questionClosed, questionsEnded, rated, request, tookIn } from "./thread.ts";
import { attachmentsOf } from "./attach.ts";
import { rowsOf, waitingOf } from "./queue.ts";
import { Deltas } from "./deltas.ts";
import { Asked, type Mode, modeOf } from "./mode.ts";
import { listedModels } from "./models.ts";
import type { Info } from "./model-menu.ts";
import { type Preview, previewOf } from "./rewind.ts";
import { type Pr, prOf, samePr, saysCard } from "./pr.ts";
import { type Watch, sameWatch, saysWatchCard, watchOf } from "./pr-watch.ts";
import { PLAN_REPLIES, planReply } from "./replies.ts";
import { type Legacy, legacyAfter } from "./legacy.ts";
import { newerAfter, noNewer } from "./update.ts";
import { NO_PAGING, OLDER_WAIT_MS, type Paging, isUnreadableNotice, olderFailed, olderRequest, pagingIdle, olderWanted, pagingAfter, pagingOfState, prepend } from "./older.ts";
import { type Gate, PhoneTransport, type Status, VsCodeTransport, toHost, changeOf, inVsCode, onStatus, revertedNote } from "./host.ts";
import { type Line, heard } from "./phone/lines.ts";
import type { Compact, Context } from "./window.ts";

export type { Context, Item, Tool };
export { lastOfQuestion, lastOfTurn } from "./thread.ts";


export type Detail = {
  context: Context;
  kinds: { kind: string; tokens: number }[];
  biggest: { at: number; role: string; tokens: number; start: string }[];
};

export type Session = {
  connected: boolean;
  thinking: string;
  models: string[];
  /** What the session says of each model (its levels of thinking, whether it is loaded), and the levels it lists for all. */
  modelInfo: Info[];
  thinkingLevels: string[];
  context?: Context;
  /** Where the chat compacts for the model it has. */
  compact?: Compact;
  running: boolean;
  model: string;
  mode: string;
  folder: string;
  session: string;
  root: string;
  terminals: boolean;
  branch?: string | null;
  edition: string;
  version: string;
  lastTurn?: { ms: number; prompt: number; cached: number; completion: number };
  /** When the running turn began (ms since the epoch), so a page that comes mid-turn counts from it. */
  startedAt?: number;
  /** Whether answers can be rated (always), and whether the chat is kept in Arena. */
  rating: { can: boolean; arena: boolean };
};

export const [session, setSession] = createStore<Session>({
  connected: false,
  thinking: "default",
  models: [],
  modelInfo: [],
  thinkingLevels: [],
  running: false,
  model: "",
  mode: "",
  folder: "",
  session: "",
  root: "",
  terminals: false,
  edition: "",
  version: "",
  rating: { can: false, arena: false },
});

export const [items, setItems] = createStore<Item[]>([]);

/** How the chat shows its calls, as `codeArena.chat.toolCalls` says (the session's `settings` message); collapsed
 * until it says. */
export const [toolCalls, setToolCalls] = createSignal<CallsMode>("collapsed");

/** Whether the Commands list over the box is open. */
export const [commandsOpen, setCommandsOpen] = createSignal(false);

/** Workflow or Coding mode, as the session keeps it for the folder: none until its first `state` says. */
export const [workbenchMode, setWorkbenchMode] = createSignal<Mode | undefined>(undefined);

/** Workflow or Coding mode chosen here: shown at once, and the session told (it tells the other faces). */
export function chooseMode(m: Mode): void {
  // In VS Code the chat is the whole page: there is no other face.
  if (vscode) return;
  setWorkbenchMode(m);
  if (send({ type: "workbench_mode", mode: m })) asked.asked();
}

/** This page's switches not answered yet: the answers to older ones are not followed. */
const asked = new Asked();

/** Why the look kept for the folder could not be used was said: once a page. */
let lookTold = false;

/** How much of the thread is not shown (the driver's `earlier`), and whether the earlier turns were asked for. */
export const [paging, setPaging] = createSignal<Paging>(NO_PAGING);

/** The numbers of the messages in the queue: one that leaves it for the running answer is put in the thread. */
let inQueue = new Set<number>();

/** Counts the pages of earlier turns put before the thread: the thread keeps its place when it changes. */
export const [earlierPages, setEarlierPages] = createSignal(0);

/** The driver's word that some messages could not be shown, said while earlier turns were asked for: it goes with them. */
let unreadable: string | undefined;

/** The turns before the first shown are asked for (one request at a time). Whether it was sent. */
export function askEarlier(): boolean {
  const r = olderRequest(paging());
  if (!r || !send(r)) return false;
  setPaging({ ...paging(), loading: true });
  // A driver that never answers does not leave the button waiting for good.
  clearTimeout(olderTimer);
  olderTimer = setTimeout(stopWaitingForOlder, OLDER_WAIT_MS);
  (olderTimer as { unref?: () => void }).unref?.();
  return true;
}

let olderTimer: ReturnType<typeof setTimeout> | undefined;

/** Nothing is waited for any more (no answer came, or the connection did not last): the person may ask again. */
export function stopWaitingForOlder(): void {
  clearTimeout(olderTimer);
  olderTimer = undefined;
  setPaging(pagingIdle(paging()));
}

/** The pull request that is being opened, while one is. */
export const [pr, setPr] = createSignal<Pr | undefined>(undefined, { equals: samePr });
export const [prWatch, setPrWatch] = createSignal<Watch | undefined>(undefined, { equals: sameWatch });

/** What going back would do, as the driver last said it (the card that asked knows it by its key). */
export const [rewindPreview, setRewindPreview] = createSignal<Preview | undefined>(undefined);
export const [detail, setDetail] = createStore<{ open: boolean; data?: Detail }>({ open: false });

export type Goal = {
  text: string;
  status: string;
  turns: number;
  check?: { kind: string; text: string; by?: string } | null;
  budget?: { steps?: number | null; minutes?: number | null; tokens?: number | null; cost?: number | null; currency?: string | null; until_met?: boolean };
  /** What it cost so far, where the person wrote prices. */
  cost?: number | null;
  cost_approx?: boolean;
  steps?: number;
  tokens?: number;
  ms?: number;
  passed?: boolean | null;
  said?: string | null;
  outcome?: string | null;
};

export type PlanStep = { number: number; title: string; status: string; check?: string };
export type Tasks = {
  plan?: { title: string; steps: PlanStep[]; review?: string } | null;
  goal?: Goal | null;
  /** The goals waiting behind it. */
  next?: Goal[];
  /** The plan an earlier session of the folder left unfinished, while this one has none of its own. */
  plan_left?: { session: string; title: string; done: number; total: number } | null;
  /** The session's last turn was cut off (Code Arena closed before it ended), and may be gone on with. */
  interrupted?: boolean;
  /** The checklist on in the session's chat, as the session last heard of it. */
  checklist?: { name: string; done: number; total: number; items: { number: number; text: string; done: boolean }[] } | null;
  waiting: number;
  jobs: { id: number; command: string; running: boolean; exit?: number | null; background: boolean; status?: string }[];
};

/** What the session works through: its plan, its goal and its jobs, as Code Arena last said. */
export const [tasks, setTasks] = createStore<Tasks>({ waiting: 0, jobs: [] });

/** The end of a job's output (its last 200 lines), by its id, as the session said it when asked (`job_output`). */
export const [jobOutput, setJobOutput] = createStore<Record<string, string>>({});

let socket: WebSocket | undefined;
let wait = 500;
let host: VsCodeTransport | undefined;
let phone: { port: PhoneTransport<Line>; out(v: Record<string, unknown>): Line | null } | undefined;

/** Whether the page runs in a VS Code webview (the transport is postMessage, the layout the chat alone). */
export const vscode = inVsCode();

/**
 * Chats of the older .NET Code Arena are on this computer and not yet brought over (`offer`: what to say), or have just
 * been (`done`: the report). In VS Code the editor shows the same as a notification, so the page shows none there.
 */
export const [legacyChats, setLegacyChats] = createSignal<Legacy>({ offer: null, done: null });

/** A newer Code Arena is out, or in place (update.ts). In VS Code the extension says it. */
export const [newer, setNewer] = createSignal(noNewer());

/** What the driver says of those chats, taken into the signal. */
export function legacyFrom(m: any): void {
  const next = legacyAfter(legacyChats(), m);
  if (next === legacyChats()) return;
  setLegacyChats(next);
  // The sessions brought over are in the list now.
  if (m?.type === "legacy_done" && m.dry_run !== true && m.imported > 0) send({ type: "sessions" });
}

/** What the extension host says of the driver (starting, ready, dropped, refused, nofolder, nocli) and its words. */
export const [hostStatus, setHostStatus] = createSignal<Status>({ state: "starting", text: "" });

/** Whether the editor holds requests back until an Arena project is chosen (vscode mode), and the words for it. */
export const [projectGate, setProjectGate] = createSignal<Gate>({ held: false, text: "" });

/** The words of a revert, by the call whose change it was (vscode mode). */
export const [reverted, setReverted] = createStore<Record<string, { text: string; ok: boolean }>>({});

/** A revert is asked for: the words of an earlier one are dropped, then the host is asked. */
export function revert(call: string, path: string): void {
  setReverted(call, undefined as never);
  ask(toHost.revert(call, path));
}

/** A request to the editor host (open, diff, revert, changed); nothing in the normal page. */
export function ask(m: ReturnType<(typeof toHost)[keyof typeof toHost]>): void {
  host?.post(m);
}

/** Whether it was sent: not while the page is away from the session. */
export function send(v: Record<string, unknown>): boolean {
  if (host) return host.send(v);
  if (phone) {
    const line = phone.out(v);
    return line !== null && phone.port.send(line);
  }
  if (socket?.readyState !== WebSocket.OPEN) return false;
  socket.send(JSON.stringify(v));
  return true;
}

type Listener = (m: any) => void;
const listeners = new Set<Listener>();
const inserts = new Set<(text: string) => void>();

/** The editor's text for the box (an added selection or file); apart from the driver's lines, which cannot make one. */
export function onInsert(f: (text: string) => void): () => void {
  inserts.add(f);
  return () => inserts.delete(f);
}

const panelOpeners = new Set<(section: string) => void>();

/** The editor's request to open a feature panel (a command of the extension), for the panels to take. */
export function onPanel(f: (section: string) => void): () => void {
  panelOpeners.add(f);
  return () => panelOpeners.delete(f);
}

/** Every message from Code Arena, for the parts of the page that load later (Coder mode). */
export function listen(f: Listener): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

// The words of an answer, joined into one update per frame (see deltas.ts); with no page to draw (a test), at once.
const words = new Deltas(
  (kind, text) => setItems(produce((l) => void (current(l)[kind === "text" ? "text" : "reasoning"] += text))),
  (f) => (typeof requestAnimationFrame === "function" ? requestAnimationFrame(f) : (setTimeout(f, 0) as unknown as number)),
  (id) => (typeof cancelAnimationFrame === "function" ? cancelAnimationFrame(id) : clearTimeout(id)),
);

export function onMessage(m: any): void {
  // What is not a word is shown after the words that came before it.
  if (m.type !== "text" && m.type !== "reasoning") words.flush();
  for (const f of listeners) f(m);
  legacyFrom(m);
  setNewer((n) => newerAfter(n, m));
  switch (m.type) {
    case "state":
      setSession({
        model: m.model,
        mode: m.mode,
        folder: m.folder,
        session: m.session,
        root: m.root ?? "",
        branch: m.branch,
        terminals: !!m.terminals,
        edition: m.edition,
        version: m.version,
        running: m.running,
        thinking: m.thinking,
        models: m.models ?? [],
        modelInfo: Array.isArray(m.model_info) ? m.model_info : [],
        thinkingLevels: Array.isArray(m.thinking_levels) ? m.thinking_levels : [],
        context: m.context,
        compact: m.compact,
        startedAt: m.running
          ? m.turn_started_at !== undefined
            ? startedHere(m.turn_started_at, m.now, Date.now())
            : (session.startedAt ?? Date.now())
          : undefined,
        rating: canRate(m.rating),
      });
      {
        const known = new Set(items.flatMap((x) => (x.kind === "assistant" ? x.tools.filter((t) => pathsOf(t).length && t.id).map((t) => t.id) : [])));
        const next = fromStored(m.messages ?? [], !!m.running, vscode);
        nowWaiting(next, waitingOf(m.queued), true);
        inQueue = new Set(rowsOf(waitingOf(m.queued)).map((r) => r.id));
        setItems(next);
        if (vscode) {
          // A change seen again (the thread read anew) is told to the host once; a revert's words go with its call.
          const ids = new Set<string>();
          for (const x of next) {
            if (x.kind !== "assistant") continue;
            for (const t of x.tools) {
              const paths = pathsOf(t);
              if (!paths.length) continue;
              if (t.id) ids.add(t.id);
              if (!t.id || !known.has(t.id)) for (const p of paths) host?.post(toHost.changed(p));
            }
          }
          for (const k of Object.keys(reverted)) if (!ids.has(k)) setReverted(k, undefined as never);
        }
      }
      clearTimeout(olderTimer);
      setPaging(pagingOfState(m));
      // The thread was read anew: a word held for earlier turns that did not come is said where it is.
      if (unreadable) setItems(produce((l) => void l.push({ kind: "notice", text: unreadable! })));
      unreadable = undefined;
      asked.state();
      setPr(prOf(m.pr));
      setPrWatch(watchOf(m.pr_watch));
      setWorkbenchMode(vscode ? "workflow" : (modeOf(m.workbench_mode) ?? "coding"));
      if (m.view_state_problem && !lookTold) {
        lookTold = true;
        setItems(produce((l) => void l.push({ kind: "notice", text: m.view_state_problem })));
      }
      break;
    case "settings":
      setToolCalls(callsModeOf(m.values?.["codeArena.chat.toolCalls"]));
      break;
    case "settings_changed": {
      const listed = listedModels(m);
      if (listed) setSession("models", listed);
      if (Array.isArray(m.model_info)) setSession("modelInfo", m.model_info);
      break;
    }
    case "workbench_mode":
      if (!vscode && asked.answered() && modeOf(m.mode)) setWorkbenchMode(modeOf(m.mode)!);
      break;
    case "status":
      // Said while a turn runs (the mode changed), it leaves out the window and the branch: those stay as they are.
      // Another model, or another window for it: what filled the one before is not shown as this one's.
      if (m.context && detail.data && (m.context.size !== detail.data.context.size || m.context.model !== detail.data.context.model)) setDetail("data", undefined);
      setSession({
        model: m.model,
        mode: m.mode,
        running: m.running,
        thinking: "thinking" in m ? m.thinking : session.thinking,
        context: "context" in m ? m.context : session.context,
        compact: "compact" in m ? m.compact : session.compact,
        branch: "branch" in m ? m.branch : session.branch,
      });
      if (detail.open) send({ type: "context" });
      break;
    case "step_end":
      if (m.context) setSession({ context: m.context });
      break;
    case "compact_set":
      setSession({ context: m.context ?? session.context, compact: { at: m.at, tokens: m.tokens } });
      break;
    case "tasks":
      setTasks({
        plan: m.plan ?? null,
        goal: m.goal ?? null,
        next: Array.isArray(m.next) ? m.next : [],
        plan_left: m.plan_left ?? null,
        interrupted: m.interrupted === true,
        checklist: m.checklist ?? null,
        waiting: m.waiting ?? 0,
        jobs: m.jobs ?? [],
      });
      break;
    case "context_detail":
      setDetail("data", m);
      setSession({ context: m.context });
      break;
    case "user":
      // A note's turn (a job's end, a goal's next turn) is no question: it is part of the answer of question `within`.
      // A goal's start is one.
      setItems(
        produce((l) => {
          if (m.late === true) lateCame(l, m);
          l.push(request(m.text, m.q, m.note, m.within, m.attachments));
        }),
      );
      break;
    case "turn_start":
      setSession({ running: true, startedAt: startedHere(m.at, m.now, Date.now()) });
      break;
    case "text":
    case "reasoning":
      words.push(m.type, m.delta);
      break;
    case "tool_waiting":
    case "tool_start":
      setItems(
        produce((l) => {
          const status = m.type === "tool_waiting" ? "waiting" : "running";
          const began = status === "running" ? performance.now() : undefined;
          // A start is of the call that waited (by its id, or its name and subject); a wait with an id, of its own.
          const t = m.type === "tool_start" || m.id ? callOf(answers(l), m, false) : undefined;
          if (t) Object.assign(t, { status, began, subject: m.subject || t.subject, arguments: m.arguments ?? t.arguments });
          else current(l).tools.push({ id: m.id, name: m.name, subject: m.subject ?? "", arguments: m.arguments, done: false, status, began });
        }),
      );
      break;
    case "tool_end": {
      // In the editor: a change shown is told to the host, which warns when the file is open with unsaved changes. The
      // app shows a change by its counts, with a way to its lines.
      const change = vscode || phone ? changeOf(m) : undefined;
      const several = severalOf(m);
      if (vscode) for (const p of pathsOf({ change, several })) host?.post(toHost.changed(p));
      setItems(
        produce((l) => {
          const ended = { done: true as const, ok: m.ok, text: m.text, cut: m.cut, status: m.status, ms: m.ms, by: decidedBy(m.by), change, ...(several && { several }) };
          const t = callOf(answers(l), m, true);
          if (t) Object.assign(t, ended);
          else current(l).tools.push({ id: m.id, name: m.name, subject: m.subject ?? "", arguments: m.arguments, ...ended });
        }),
      );
      break;
    }
    case "diff_reverted": {
      const n = vscode ? revertedNote(m) : undefined;
      if (n) setReverted(n.call, { text: n.text, ok: m.ok === true });
      break;
    }
    case "job_output":
      setJobOutput(String(m.id), m.text ?? "");
      break;
    case "older":
      // Said to every face: taken only when this page asked for it, for the turn it still holds as its first.
      if (olderWanted(paging(), m)) {
        clearTimeout(olderTimer);
        if (olderFailed(m)) {
          unreadable = undefined;
          setPaging(pagingIdle(paging()));
          break;
        }
        const before = fromStored(Array.isArray(m.messages) ? m.messages : [], false, vscode);
        if (unreadable) before.unshift({ kind: "notice", text: unreadable });
        unreadable = undefined;
        setItems(produce((l) => prepend(l, before)));
        setPaging(pagingAfter(m));
        setEarlierPages(earlierPages() + 1);
      }
      break;
    case "pr":
      setPr(prOf(m));
      break;
    case "pr_watch":
      setPrWatch(watchOf(m));
      break;
    case "rewind_preview":
      setRewindPreview(previewOf(m));
      break;
    case "notice":
      // How to go on with a queue an earlier run left, for a face that has no list of it.
      if (m.of === "queued") break;
      if (saysCard(m) || saysWatchCard(m)) break;
      if (paging().loading && typeof m.text === "string" && isUnreadableNotice(m.text)) {
        unreadable = m.text;
        break;
      }
      // The engine's own word for a message sent meanwhile: the page shows that message already.
      if (/^› .*\(sent while it worked\)$/.test(m.text)) break;
      setItems(produce((l) => void l.push({ kind: "notice", text: m.text })));
      break;
    case "ask":
      setItems(produce((l) => askCame(l, m)));
      break;
    case "answered":
      setItems(produce((l) => answerCame(l, m)));
      break;
    case "question":
      setItems(produce((l) => questionCame(l, m)));
      break;
    case "question_closed":
      setItems(produce((l) => questionClosed(l, m)));
      break;
    case "queued":
      // One for after the work is in the list over the box (`queue-view.tsx`), as `queue` says it next.
      if (m.after === true) break;
      setItems(produce((l) => void l.push({ kind: "queued", text: m.text, id: m.id, attachments: attachmentsOf(m.attachments), waits: m.id !== undefined, later: m.later === true })));
      break;
    case "took_in":
      setItems(produce((l) => tookIn(l, m)));
      break;
    case "queue": {
      const [now, were] = [waitingOf(m.items), inQueue];
      inQueue = new Set(rowsOf(now).map((r) => r.id));
      setItems(produce((l) => nowWaiting(l, now, false, were)));
      break;
    }
    case "turn_end": {
      setSession({ running: false, startedAt: undefined });
      // A call not ended when its turn ended was interrupted.
      setItems(
        produce((l) => {
          for (const x of l)
            if (x.kind === "assistant") for (const t of x.tools) if (!t.done) Object.assign(t, { done: true, ok: false, status: "skipped" });
        }),
      );
      // A question the turn no longer waits on (it was stopped, or ended): its card says so.
      setItems(
        produce((l) => {
          for (const x of l) if (x.kind === "ask" && !x.answer) x.answer = "gone";
          questionsEnded(l);
        }),
      );
      // Its time however it ended: under its last answer, else (the model said nothing) on the line saying it ended.
      const answered = !!lastAnswer(items);
      if (m.usage) {
        setItems(
          produce((l) => {
            const a = lastAnswer(l);
            if (a) a.usage = { model: m.model, ...m.usage };
          }),
        );
        setSession("lastTurn", { ms: m.ms, ...m.usage });
      }
      const line = endLine(m.ok ? "ok" : m.stopped ? "stopped" : "failed", m.error, answered ? undefined : (m.usage?.ms ?? m.ms));
      if (line) setItems(produce((l) => void l.push(line)));
      break;
    }
    case "rated":
      if (typeof m.q === "number")
        setItems(
          produce((l) =>
            rated(l, m.q, ratingOf(m.rating) ?? (typeof m.up === "boolean" ? { up: m.up } : undefined), m.before_running === true),
          ),
        );
      break;
    case "behind":
      send({ type: "state" });
      break;
    default:
      // A plan request's reply: carried on, or why not (another session's plan open, done, unreadable).
      if ((PLAN_REPLIES as readonly string[]).includes(m.type)) {
        const said = planReply(m);
        if (said) setItems(produce((l) => void l.push(said)));
      }
  }
}

/** The calls of the thread's answers, the one being written last (none when the last item is not an answer). */
function answers(list: Item[]): Tool[][] {
  const out = list.flatMap((x) => (x.kind === "assistant" ? [x.tools] : []));
  if (list[list.length - 1]?.kind !== "assistant") out.push([]);
  return out;
}

function connectVsCode(): void {
  const api = (globalThis as any).acquireVsCodeApi();
  let was = "starting";
  host = new VsCodeTransport(api, window, {
    message: onMessage,
    insert: (text) => inserts.forEach((f) => f(text)),
    panel: (section) => panelOpeners.forEach((f) => f(section)),
    gate: setProjectGate,
    status: (s) => {
      setHostStatus(s);
      const d = onStatus(was, s.state);
      was = s.state;
      setSession("connected", d.connected);
      stopWaitingForOlder();
      // Ready (again after a restart): the driver is greeted and the settings are asked for, as when a socket opens.
      for (const t of d.send) send({ type: t });
    },
  });
  host.ready();
}

/** The page in the Android app: `send` goes to the app's engine from now on, and what the engine says comes to `hooks`.
 * `out` makes each line as it goes out (`phone/gate.ts`); null: it does not go. */
export function connectPhone(hooks: { message(m: Line): void; open(): void; out?(v: Record<string, unknown>): Line | null }): void {
  phone = { port: new PhoneTransport(window, { heard, message: hooks.message, open: hooks.open }), out: hooks.out ?? ((v) => v as Line) };
}

export function connect(): void {
  if (vscode) return connectVsCode();
  socket = new WebSocket(`ws://${location.host}/ws`);
  socket.onopen = () => {
    wait = 500;
    setSession("connected", true);
    stopWaitingForOlder();
    // What the settings say (how the chat shows its calls), told again whenever they change.
    send({ type: "settings" });

  };
  socket.onmessage = (e) => {
    try {
      onMessage(JSON.parse(e.data));
    } catch {
      // A message the page does not know: left out.
    }
  };
  socket.onclose = () => {
    setSession("connected", false);
    stopWaitingForOlder();
    setTimeout(connect, wait);
    wait = Math.min(wait * 2, 5000);
  };
}
