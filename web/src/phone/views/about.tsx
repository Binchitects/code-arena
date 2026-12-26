// What a chat works through beside its words: its plan, its goal, its sub-agents, jobs and loops; and where it is.
import { For, Show, createEffect, createSignal, on } from "solid-js";
import { Codicon } from "../../icon";
import { duration } from "../../answer";
import { Prose } from "../../markdown-view";
import { send, session, tasks } from "../../stream";
import { type Agent, type Job, app, ask, beside, goTo, note, open, openQuestion, openRow, screen } from "../phone";
import { has, pcName, serves } from "../may";
import { folderName } from "../rows";
import { lasts } from "../when";
import { BackHead, Nothing, Scroll, Waits, minute } from "./parts";
import { title } from "./chat";

const MODES: Record<string, string> = {
  ask: "Asks before it changes a file or runs a command",
  "auto-edit": "Changes files by itself, asks before it runs a command",
  plan: "Only looks and plans, changes nothing",
  yolo: "Does everything without asking",
  chat: "Only talks: no files, no commands",
};

/** Asks for something of the open chat's, and says in words what came of it. */
export const does = (m: Record<string, unknown>) =>
  void ask({ ...m, row: open()?.row }).then((a) => {
    const said = a.error ?? a.said ?? (a.type === "app_note" || a.type !== "jobs" ? a.text : undefined);
    if (typeof said === "string" && said) note(said);
    look();
  });

/** The lists that no message tells by itself. */
function look(): void {
  if (!serves(app, "tasks") || open()?.how !== "followed" || open()?.way !== "computer") return;
  for (const type of ["jobs", "agent_tasks", "loops"]) send({ type });
}

const STEP: Record<string, string> = { done: "check", working: "play", failed: "warning", skipped: "circle-slash" };
const JOB: Record<string, string> = { running: "Runs", waiting: "Waits for you", completed: "Done", failed: "Failed", interrupted: "Interrupted", stopped: "Stopped", working: "Works", done: "Done" };

function Line(props: { name: string; children: any }) {
  return <div class="ph-fact"><span class="muted">{props.name}</span><span dir="auto">{props.children}</span></div>;
}

export function About() {
  createEffect(on(() => [screen().at === "about", open()?.how, app.computer.away] as const, ([here]) => here && look()));
  const r = openRow;
  const live = () => open()?.how === "followed" && open()?.way === "computer" && serves(app, "tasks");
  const agents = () => beside.agents;
  const jobs = () => beside.jobs.filter((j) => j.kind !== "sub-agent" && j.kind !== "loop");
  const nothing = () => !tasks.plan && !tasks.goal && !agents().length && !jobs().length && !beside.loops.length;
  return (
    <Show when={open()}>
      <BackHead title={title()} sub="About this chat" whole />
      <Scroll>
        <section class="ph-section">
          <Line name="Folder">{open()!.folder ?? r()?.folder ?? "None: a chat in Arena"}</Line>
          <Show when={session.branch}><Line name="Branch">{session.branch}</Line></Show>
          <Show when={open()!.arena?.model ?? session.model}>{(m) => <Line name="Model">{m()}</Line>}</Show>
          <Show when={MODES[session.mode ?? ""]}>{(m) => <Line name="How it works">{m()}</Line>}</Show>
          <Line name="Reached">{open()!.way === "arena" ? "Through Arena" : open()!.way === "kept" ? "Kept on this phone" : `On ${pcName(app)}`}</Line>
        </section>
        <Show when={live()}>
          <Show when={tasks.goal}>
            {(g) => (
              <section class="ph-section">
                <h2>Goal</h2>
                <p dir="auto">{g().text}</p>
                <p class="muted ph-small">{[`${g().turns === 1 ? "1 turn" : `${g().turns} turns`} so far`, JOB[g().status] ?? g().status].join(" · ")}</p>
                <Show when={has(app, "work") && g().status !== "done"}>
                  <div class="buttons">
                    <button type="button" onClick={() => does({ type: "goal_pause" })}>Pause</button>
                    <button type="button" onClick={() => does({ type: "goal_cancel" })}>Give up</button>
                  </div>
                </Show>
              </section>
            )}
          </Show>
          <Show when={tasks.plan}>
            {(p) => (
              <section class="ph-section">
                <h2 dir="auto">Plan: {p().title}</h2>
                <ol class="ph-steps">
                  <For each={p().steps}>
                    {(s) => (
                      <li data-status={s.status}>
                        <Codicon name={STEP[s.status] ?? "circle-large"} /> <span dir="auto">{s.title}</span>
                        <span class="sr">{s.status}</span>
                      </li>
                    )}
                  </For>
                </ol>
              </section>
            )}
          </Show>
          <Show when={agents().length}>
            <section class="ph-section">
              <h2>Sub-agents and tasks</h2>
              <For each={agents()}>{(a) => <AgentRow a={a} />}</For>
            </section>
          </Show>
          <Show when={jobs().length}>
            <section class="ph-section">
              <h2>Jobs</h2>
              <For each={jobs()}>{(j) => <JobRow j={j} />}</For>
            </section>
          </Show>
          <Show when={beside.loops.length}>
            <section class="ph-section">
              <h2>Loops</h2>
              <For each={beside.loops}>
                {(l) => (
                  <div class="ph-item-row">
                    <div class="ph-item-words"><span dir="auto">{l.prompt}</span><span class="muted ph-small">{[l.every_words, l.runs ? `${l.runs} runs` : ""].filter(Boolean).join(" · ")}</span></div>
                    <Show when={has(app, "work")}><button type="button" onClick={() => does({ type: "loop_stop", id: l.id })}>Stop</button></Show>
                  </div>
                )}
              </For>
            </section>
          </Show>
          <Show when={nothing()}><p class="ph-hint">No plan, no goal and no other work belongs to this chat now.</p></Show>
        </Show>
      </Scroll>
    </Show>
  );
}

function AgentRow(props: { a: Agent }) {
  const a = () => props.a;
  const words = () => [JOB[a().status] ?? a().status, a().status === "working" ? a().now : a().ms ? duration(a().ms!) : "", a().edits ? "may change files" : ""].filter(Boolean).join(" · ");
  return (
    <div class="ph-item-row">
      <button type="button" class="ph-item-words" onClick={() => goTo({ at: "task", row: open()!.row, id: a().id })}>
        <span dir="auto">{a().title}</span>
        <span class="muted ph-small" dir="auto">{words()}</span>
      </button>
      <Show when={a().status === "working" && has(app, "answer")}><button type="button" onClick={() => does({ type: "agent_task_stop", id: a().id })}>Stop</button></Show>
    </div>
  );
}

function JobRow(props: { j: Job }) {
  const j = () => props.j;
  const runs = () => j().state === "running" || j().state === "waiting";
  return (
    <div class="ph-item-row">
      <div class="ph-item-words">
        <span class="path">{j().title}</span>
        <span class="muted ph-small">{[JOB[j().state] ?? j().state, runs() && j().started_ms ? lasts(j().started_ms!, minute()) : ""].filter(Boolean).join(" · ")}</span>
      </div>
      <Show when={j().ask && has(app, "answer")}><button type="button" class="primary" onClick={() => openQuestion(open()!.row, j().ask)}>Open the question</button></Show>
      <Show when={runs() && has(app, "answer")}><button type="button" onClick={() => does({ type: "job_stop", id: j().id })}>Stop</button></Show>
    </div>
  );
}

/** One sub-agent's or background task's own report. */
export function Task() {
  type Said = { title?: string; prompt?: string; report?: string; work?: string[]; error?: string; text?: string };
  const [said, setSaid] = createSignal<Said>();
  // Its last words are the report itself.
  const flat = (t: string) => t.replace(/\s+/g, " ").trim();
  const steps = (s: Said) => (s.work ?? []).filter((w, i, all) => i < all.length - 1 || !flat(s.report ?? "").startsWith(flat(w).replace(/…$/, "")));
  const id = () => { const s = screen(); return s.at === "task" ? s.id : undefined; };
  const of = () => beside.agents.find((a) => a.id === id());
  // One that has a row of its own is asked for by it: its session need not be followed.
  const own = () => (openRow()?.kind === "sub-agent" ? openRow() : undefined);
  const there = () => (own() ? own()!.way : open()?.how === "followed" ? "followed" : undefined);
  // Asked for anew as it goes on: at each step of its work, and when it ends.
  const stands = () => [own()?.state, of()?.status, of()?.calls].join(" ");
  createEffect(on(() => [id(), there(), stands()] as const, ([now, there], before) => {
    if (now === undefined || !there) return;
    if (now !== before?.[0]) setSaid(undefined);
    void ask({ type: "agent_task", row: open()!.row, id: now }).then((m) => {
      // What was read stays, and what the list says of its end is there when its session is not open any more.
      if (now !== id() || (said()?.report && m.type !== "agent_task")) return;
      const first = own()?.first;
      setSaid(m.type !== "agent_task" && first ? { title: own()!.title, report: first } : (m as Said));
    });
  }));
  return (
    <>
      <BackHead title={said()?.title ?? own()?.title ?? "Task"} sub={folderName(open()?.folder ?? own()?.folder)} />
      <Scroll class="ph-thread">
        <Show when={said()} fallback={<Waits words="Looking at the task" />}>
          {(s) => (
            <Show when={!s().error && (s().prompt || s().report || s().work)} fallback={<Nothing title={s().error ?? s().text ?? "Nothing is known of this task"} />}>
              <div class="ph-thread-in">
                <Show when={s().prompt}><div class="user" dir="auto">{s().prompt}</div></Show>
                <Show when={steps(s()).length}><ul class="ph-work"><For each={steps(s())}>{(w) => <li dir="auto">{w}</li>}</For></ul></Show>
                <Show when={s().report} fallback={<p class="notice">It has not reported yet.</p>}>{(r) => <Prose text={r()} />}</Show>
                <Show when={own()?.ask && has(app, "answer")}>
                  <div class="buttons"><button type="button" class="primary" onClick={() => openQuestion(own()!.row, own()!.ask)}>Open the question</button></div>
                </Show>
              </div>
            </Show>
          )}
        </Show>
      </Scroll>
    </>
  );
}
