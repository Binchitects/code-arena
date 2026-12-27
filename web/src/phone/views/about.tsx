// What a chat works through beside its words: its plan, its goal, its sub-agents, jobs and loops; and where it is.
import { For, Show, createEffect, createSignal, on } from "solid-js";
import { Codicon } from "../../icon";
import { duration } from "../../answer";
import { modelLine, windowLine } from "../../window";
import { Prose } from "../../markdown-view";
import { send, session, tasks } from "../../stream";
import { type Agent, type Job, app, ask, beside, goTo, note, open, openQuestion, openRow, screen } from "../phone";
import { has, pcName, serves } from "../may";
import { folderName } from "../rows";
import { lasts } from "../when";
import { BESIDE, STEP, WITH } from "../signs";
import { ChatHead, title } from "./chat-head";
import { BackHead, Nothing, Round, Scroll, Section, Waits, minute } from "./parts";
import { way as reads } from "../way";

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

const JOB: Record<string, string> = { running: "Runs", waiting: "Waits for you", completed: "Done", failed: "Failed", interrupted: "Interrupted", stopped: "Stopped", working: "Works", done: "Done" };

function Fact(props: { icon: string; name: string; children: any }) {
  return <div class="ph-fact"><Codicon name={props.icon} /><span class="muted">{props.name}</span><span dir="auto">{props.children}</span></div>;
}

/** The sign of a piece of work beside the chat, by its state. */
function Stands(props: { state: string }) {
  return <span class="ph-mark" data-state={props.state}><Show when={BESIDE[props.state]} fallback={<span class="spinner" aria-hidden="true" />}>{(s) => <Codicon name={s()} />}</Show></span>;
}

export function About() {
  createEffect(on(() => [screen().at === "about", open()?.how, app.computer.away] as const, ([here]) => here && look()));
  const r = openRow;
  const live = () => open()?.how === "followed" && open()?.way === "computer" && serves(app, "tasks");
  const agents = () => beside.agents;
  const jobs = () => beside.jobs.filter((j) => j.kind !== "sub-agent" && j.kind !== "loop");
  const way = () => open()!.way ?? "computer";
  const nothing = () => !tasks.plan && !tasks.goal && !agents().length && !jobs().length && !beside.loops.length;
  return (
    <Show when={open()}>
      <ChatHead on="about" />
      <Scroll>
        <section class="ph-section">
          {/* Its head has room for a line of it. */}
          <Fact icon="comment-discussion" name="Name">{title()}</Fact>
          <Fact icon="folder" name="Folder">{open()!.folder ?? r()?.folder ?? "None: a chat in Arena"}</Fact>
          <Show when={session.branch}><Fact icon="source-control" name="Branch">{session.branch}</Fact></Show>
          <Show when={open()!.arena?.model ?? modelLine(session.context, session.model, session.running)}>{(m) => <Fact icon="sparkle" name="Model">{m()}</Fact>}</Show>
          <Show when={open()!.way !== "arena" && session.context?.size ? session.context : undefined}>
            {(c) => <Fact icon="dashboard" name="Context">{windowLine(c(), session.compact)}</Fact>}
          </Show>
          <Show when={MODES[session.mode ?? ""]}>{(m) => <Fact icon="shield" name="How it works">{m()}</Fact>}</Show>
          <Fact icon={WITH[way()]} name="Reached">{way() === "arena" ? "Through Arena" : way() === "kept" ? "Kept on this phone" : `On ${pcName(app)}`}</Fact>
        </section>
        <Show when={live()}>
          <Show when={tasks.goal}>
            {(g) => (
              <section class="ph-section">
                <Section title="Goal" />
                <p dir={reads(g().text)}>{g().text}</p>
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
                <Section own title={`Plan: ${p().title}`} count={`${p().steps.filter((s) => s.status === "done").length} of ${p().steps.length}`} />
                <ol class="ph-steps">
                  <For each={p().steps}>
                    {(s) => (
                      <li data-status={s.status}>
                        <Show when={s.status !== "working"} fallback={<span class="spinner" aria-hidden="true" />}><Codicon name={STEP[s.status] ?? STEP.todo!} /></Show>
                        <span dir={reads(s.title)}>{s.title}</span>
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
              <Section title="Sub-agents and tasks" count={agents().length} />
              <For each={agents()}>{(a) => <AgentRow a={a} />}</For>
            </section>
          </Show>
          <Show when={jobs().length}>
            <section class="ph-section">
              <Section title="Jobs" count={jobs().length} />
              <For each={jobs()}>{(j) => <JobRow j={j} />}</For>
            </section>
          </Show>
          <Show when={beside.loops.length}>
            <section class="ph-section">
              <Section title="Loops" count={beside.loops.length} />
              <For each={beside.loops}>
                {(l) => (
                  <div class="ph-item-row">
                    <span class="ph-mark"><Codicon name="sync" /></span>
                    <div class="ph-item-words"><span dir={reads(l.prompt)}>{l.prompt}</span><span class="muted ph-small">{[l.every_words, l.runs ? `${l.runs} runs` : ""].filter(Boolean).join(" · ")}</span></div>
                    <Show when={has(app, "work")}><Round class="ph-stop" label="Stop" onClick={() => does({ type: "loop_stop", id: l.id })} /></Show>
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
      <Stands state={a().status} />
      <button type="button" class="ph-item-words" onClick={() => goTo({ at: "task", row: open()!.row, id: a().id })}>
        <span dir={reads(a().title)}>{a().title}</span>
        <span class="muted ph-small" dir={reads(words())}>{words()}</span>
      </button>
      <Show when={a().status === "working" && has(app, "answer")}><Round class="ph-stop" label="Stop" onClick={() => does({ type: "agent_task_stop", id: a().id })} /></Show>
    </div>
  );
}

function JobRow(props: { j: Job }) {
  const j = () => props.j;
  const runs = () => j().state === "running" || j().state === "waiting";
  return (
    <div class="ph-item-row">
      <Stands state={j().state} />
      <div class="ph-item-words">
        <span class="path">{j().title}</span>
        <span class="muted ph-small">{[JOB[j().state] ?? j().state, runs() && j().started_ms ? lasts(j().started_ms!, minute()) : ""].filter(Boolean).join(" · ")}</span>
      </div>
      <Show when={runs() && has(app, "answer")}><Round class="ph-stop" label="Stop" onClick={() => does({ type: "job_stop", id: j().id })} /></Show>
      <Show when={j().ask && has(app, "answer")}><button type="button" class="primary ph-wide" onClick={() => openQuestion(open()!.row, j().ask)}>Open the question</button></Show>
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
                <Show when={s().prompt}><div class="user" dir={reads(s().prompt)}>{s().prompt}</div></Show>
                <Show when={steps(s()).length}><ul class="ph-work"><For each={steps(s())}>{(w) => <li dir={reads(w)}>{w}</li>}</For></ul></Show>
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
