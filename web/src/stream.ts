// The live stream to Code Arena, and the thread as the page shows it. Everything the session does arrives here as
// one JSON message at a time; the thread is a store, so a streamed token changes one text node.
import { createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { type Mode as CallsMode, type Tool, callOf, modeOf as callsModeOf, storedCalls } from "./calls";
import { type Rating, type Usage, canRate, endLine, ratingOf, startedHere, storedEndLine } from "./answer";
import { Asked, type Mode, modeOf } from "./mode";
import { listedModels } from "./models";
import { PLAN_REPLIES, planReply } from "./replies";

export type { Tool };

export type Item =
  | { kind: "user"; text: string; q?: number }
  | {
      kind: "assistant";
      text: string;
      reasoning: string;
      tools: Tool[];
      open?: boolean;
      /** The question it answers (none: not known). */
      q?: number;
      /** What its turn used, on the turn's last answer once it ended (stopped or failed too). */
      usage?: Usage;
      /** The person's rating of it, on the turn's last answer. */
      rating?: Rating;
    }
  | { kind: "notice"; text: string }
  | { kind: "error"; text: string }
  | { kind: "queued"; text: string }
  | { kind: "ask"; id: number; tool: string; subject: string; answer?: string };

export type Context = { used: number; size: number; compact_at?: number | null };

export type Detail = {
  context: Context;
  kinds: { kind: string; tokens: number }[];
  biggest: { at: number; role: string; tokens: number; start: string }[];
};

export type Session = {
  connected: boolean;
  thinking: string;
  models: string[];
  context?: Context;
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

type Stored = {
  role: string;
  text: string;
  tools: string[];
  tool_calls?: Record<string, unknown>[];
  q?: number | null;
  usage?: Usage;
  rating?: unknown;
  /** How the turn ended, on its last message, and why when it failed. */
  ended?: string | null;
  error?: string | null;
};

export const [session, setSession] = createStore<Session>({
  connected: false,
  thinking: "default",
  models: [],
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
  setWorkbenchMode(m);
  if (send({ type: "workbench_mode", mode: m })) asked.asked();
}

/** This page's switches not answered yet: the answers to older ones are not followed. */
const asked = new Asked();

/** Why the look kept for the folder could not be used was said: once a page. */
let lookTold = false;

export const [detail, setDetail] = createStore<{ open: boolean; data?: Detail }>({ open: false });

export type PlanStep = { number: number; title: string; status: string; check?: string };
export type Tasks = {
  plan?: { title: string; steps: PlanStep[]; review?: string } | null;
  goal?: { text: string; status: string; turns: number } | null;
  /** The plan an earlier session of the folder left unfinished, while this one has none of its own. */
  plan_left?: { session: string; title: string; done: number; total: number } | null;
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

/** Whether it was sent: not while the page is away from the session. */
export function send(v: Record<string, unknown>): boolean {
  if (socket?.readyState !== WebSocket.OPEN) return false;
  socket.send(JSON.stringify(v));
  return true;
}

type Answer = Extract<Item, { kind: "assistant" }>;

/** The answer being written: the last assistant item, made when there is none after the last message (with the
 * question it answers: the last one asked). */
function current(list: Item[]): Answer {
  const last = list[list.length - 1];
  if (last?.kind === "assistant") return last;
  let q: number | undefined;
  for (let i = list.length - 1; i >= 0 && q === undefined; i--) {
    const x = list[i];
    if (x.kind === "user") q = x.q;
  }
  const made: Item = { kind: "assistant", text: "", reasoning: "", tools: [], q };
  list.push(made);
  return made as Answer;
}

/** The last answer of the last question (none: the model said nothing since it). */
function lastAnswer(list: Item[]): Answer | undefined {
  for (let i = list.length - 1; i >= 0; i--) {
    const x = list[i];
    if (x.kind === "user") return undefined;
    if (x.kind === "assistant") return x;
  }
  return undefined;
}

/** The answer of question `q` its rating is kept on: the last of those after it. */
function answerOf(list: Item[], q: number): Answer | undefined {
  let found: Answer | undefined;
  for (const x of list) if (x.kind === "assistant" && x.q === q) found = x;
  return found;
}

/** Whether the answer at `i` is its turn's last: no other answer before the next question. */
export function lastOfTurn(list: readonly Item[], i: number): boolean {
  for (let j = i + 1; j < list.length; j++) {
    if (list[j].kind === "user") return true;
    if (list[j].kind === "assistant") return false;
  }
  return true;
}

export function fromStored(messages: Stored[], running = false): Item[] {
  const out: Item[] = [];
  for (const m of messages) {
    if (m.role === "user") {
      if (!m.text.startsWith("(Code Arena")) out.push({ kind: "user", text: m.text, q: m.q ?? undefined });
    } else if (m.role === "assistant") {
      const a = current(out);
      if (m.text) a.text += (a.text ? "\n\n" : "") + m.text;
      a.tools.push(...storedCalls(m, running));
      if (m.usage) a.usage = m.usage;
      const r = ratingOf(m.rating);
      if (r) a.rating = r;
    }
    // A turn's last message says how it ended, as its end said it when it came.
    const line = storedEndLine(m);
    if (line) out.push(line);
  }
  return out;
}

type Listener = (m: any) => void;
const listeners = new Set<Listener>();

/** Every message from Code Arena, for the parts of the page that load later (Coder mode). */
export function listen(f: Listener): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

function onMessage(m: any): void {
  for (const f of listeners) f(m);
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
        context: m.context,
        startedAt: m.running
          ? m.turn_started_at !== undefined
            ? startedHere(m.turn_started_at, m.now, Date.now())
            : (session.startedAt ?? Date.now())
          : undefined,
        rating: canRate(m.rating),
      });
      setItems(fromStored(m.messages ?? [], !!m.running));
      asked.state();
      setWorkbenchMode(modeOf(m.workbench_mode) ?? "coding");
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
      break;
    }
    case "workbench_mode":
      if (asked.answered() && modeOf(m.mode)) setWorkbenchMode(modeOf(m.mode)!);
      break;
    case "status":
      // Said while a turn runs (the mode changed), it leaves out the window and the branch: those stay as they are.
      setSession({ model: m.model, mode: m.mode, running: m.running, thinking: m.thinking, context: "context" in m ? m.context : session.context, branch: "branch" in m ? m.branch : session.branch });
      if (detail.open) send({ type: "context" });
      break;
    case "tasks":
      setTasks({
        plan: m.plan ?? null,
        goal: m.goal ?? null,
        plan_left: m.plan_left ?? null,
        checklist: m.checklist ?? null,
        waiting: m.waiting ?? 0,
        jobs: m.jobs ?? [],
      });
      break;
    case "context_detail":
      setDetail("data", m);
      setSession("context", m.context);
      break;
    case "user":
      setItems(produce((l) => void l.push({ kind: "user", text: m.text, q: m.q })));
      break;
    case "turn_start":
      setSession({ running: true, startedAt: startedHere(m.at, m.now, Date.now()) });
      break;
    case "text":
      setItems(produce((l) => void (current(l).text += m.delta)));
      break;
    case "reasoning":
      setItems(produce((l) => void (current(l).reasoning += m.delta)));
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
    case "tool_end":
      setItems(
        produce((l) => {
          const ended = { done: true, ok: m.ok, text: m.text, cut: m.cut, status: m.status, ms: m.ms };
          const t = callOf(answers(l), m, true);
          if (t) Object.assign(t, ended);
          else current(l).tools.push({ id: m.id, name: m.name, subject: m.subject ?? "", arguments: m.arguments, ...ended });
        }),
      );
      break;
    case "job_output":
      setJobOutput(String(m.id), m.text ?? "");
      break;
    case "notice":
      // The engine's own word for a message sent meanwhile: the page shows that message already.
      if (/^› .*\(sent while it worked\)$/.test(m.text)) break;
      setItems(produce((l) => void l.push({ kind: "notice", text: m.text })));
      break;
    case "ask":
      setItems(produce((l) => void l.push({ kind: "ask", id: m.id, tool: m.tool, subject: m.subject })));
      break;
    case "answered":
      setItems(
        produce((l) => {
          const a = l.find((x) => x.kind === "ask" && x.id === m.id);
          if (a && a.kind === "ask") a.answer = m.answer;
        }),
      );
      break;
    case "queued":
      setItems(produce((l) => void l.push({ kind: "queued", text: m.text })));
      break;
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
      setItems(
        produce((l) => {
          const a = answerOf(l, m.q);
          if (a) a.rating = ratingOf(m.rating) ?? (typeof m.up === "boolean" ? { up: m.up } : undefined);
        }),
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

export function connect(): void {
  socket = new WebSocket(`ws://${location.host}/ws`);
  socket.onopen = () => {
    wait = 500;
    setSession("connected", true);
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
    setTimeout(connect, wait);
    wait = Math.min(wait * 2, 5000);
  };
}
