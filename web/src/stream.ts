// The live stream to Code Arena, and the thread as the page shows it. Everything the session does arrives here as
// one JSON message at a time; the thread is a store, so a streamed token changes one text node.
import { createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { Asked, type Mode, modeOf } from "./mode";
import { listedModels } from "./models";
import { PLAN_REPLIES, planReply } from "./replies";

export type Tool = { name: string; subject: string; done: boolean; ok?: boolean; text?: string; cut?: boolean };

export type Item =
  | { kind: "user"; text: string; q?: number }
  | { kind: "assistant"; text: string; reasoning: string; tools: Tool[]; open: boolean }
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
};

type Stored = { role: string; text: string; tools: string[]; q?: number | null };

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
});

export const [items, setItems] = createStore<Item[]>([]);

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
  jobs: { id: number; command: string; running: boolean; exit?: number | null; background: boolean }[];
};

/** What the session works through: its plan, its goal and its jobs, as Code Arena last said. */
export const [tasks, setTasks] = createStore<Tasks>({ waiting: 0, jobs: [] });

let socket: WebSocket | undefined;
let wait = 500;

/** Whether it was sent: not while the page is away from the session. */
export function send(v: Record<string, unknown>): boolean {
  if (socket?.readyState !== WebSocket.OPEN) return false;
  socket.send(JSON.stringify(v));
  return true;
}

/** The answer being written: the last assistant item, made when there is none after the last message. */
function current(list: Item[]): Extract<Item, { kind: "assistant" }> {
  const last = list[list.length - 1];
  if (last?.kind === "assistant") return last;
  const made: Item = { kind: "assistant", text: "", reasoning: "", tools: [], open: false };
  list.push(made);
  return made as Extract<Item, { kind: "assistant" }>;
}

function fromStored(messages: Stored[]): Item[] {
  const out: Item[] = [];
  for (const m of messages) {
    if (m.role === "user") {
      if (m.text.startsWith("(Code Arena")) continue;
      out.push({ kind: "user", text: m.text, q: m.q ?? undefined });
    } else if (m.role === "assistant") {
      const a = current(out);
      if (m.text) a.text += (a.text ? "\n\n" : "") + m.text;
      for (const t of m.tools) a.tools.push({ name: t, subject: "", done: true, ok: true });
    }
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
      });
      setItems(fromStored(m.messages ?? []));
      asked.state();
      setWorkbenchMode(modeOf(m.workbench_mode) ?? "coding");
      if (m.view_state_problem && !lookTold) {
        lookTold = true;
        setItems(produce((l) => void l.push({ kind: "notice", text: m.view_state_problem })));
      }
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
      setSession({ model: m.model, mode: m.mode, running: m.running, thinking: m.thinking, context: m.context, branch: m.branch });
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
      setSession("running", true);
      break;
    case "text":
      setItems(produce((l) => void (current(l).text += m.delta)));
      break;
    case "reasoning":
      setItems(produce((l) => void (current(l).reasoning += m.delta)));
      break;
    case "tool_start":
      setItems(produce((l) => void current(l).tools.push({ name: m.name, subject: m.subject, done: false })));
      break;
    case "tool_end":
      setItems(
        produce((l) => {
          const a = current(l);
          const t = [...a.tools].reverse().find((x) => !x.done && x.name === m.name && x.subject === m.subject);
          if (t) Object.assign(t, { done: true, ok: m.ok, text: m.text, cut: m.cut });
          else a.tools.push({ name: m.name, subject: m.subject, done: true, ok: m.ok, text: m.text, cut: m.cut });
        }),
      );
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
    case "turn_end":
      setSession("running", false);
      // A question the turn no longer waits on (it was stopped, or ended): its card says so.
      setItems(
        produce((l) => {
          for (const x of l) if (x.kind === "ask" && !x.answer) x.answer = "gone";
        }),
      );
      if (m.ok) setSession("lastTurn", { ms: m.ms, ...m.usage });
      else if (m.stopped) setItems(produce((l) => void l.push({ kind: "notice", text: "Stopped." })));
      else setItems(produce((l) => void l.push({ kind: "error", text: m.error ?? "The turn failed." })));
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

export function connect(): void {
  socket = new WebSocket(`ws://${location.host}/ws`);
  socket.onopen = () => {
    wait = 500;
    setSession("connected", true);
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
