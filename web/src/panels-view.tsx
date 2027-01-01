// The views the driver opens with `ui_action{open}`: Tasks (plan, goal, checklist, jobs), the goal's form, Loops, and, in
// the browser (the editor has its own), Sessions and Projects. `panels.ts` has the logic and says which view each
// `ui_action` is. Everything the driver says arrives through `listen`, as the schedules do.
import { For, Match, Show, Switch, createEffect, createSignal, on } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { BacklogPanel } from "./backlog-view";
import { JobPanel } from "./job-view";
import { Frame, closePanel } from "./frame";
import { Glyph } from "./glyph";
import { type Goal, ask, listen, projectGate, send, session, setDetail, setItems, tasks, vscode } from "./stream";
import { toHost } from "./host";
import { costWords } from "./answer";
import { panel, pageKey, setPanel } from "./panel-store";
import { EVERY, type GoalForm, actionOf, blankGoal, goalButtons, goalMessage, heldRequest, loopLine, loopMessage, sessionGroups, sessionState, sessionTitle, type SessionRow } from "./panels";
import { produce } from "solid-js/store";

const MARK: Record<string, string> = { done: "✓", doing: "◐", blocked: "✗", todo: "○" };

let heard = false;

/** The driver's `ui_action`, and the replies the views wait for. Once, for the page's life. */
export function hearPanels(): void {
  if (heard) return;
  heard = true;
  listen((m) => {
    switch (m.type) {
      case "ui_action": {
        const a = actionOf(m, pageKey, vscode);
        if (a.go === "panel") setPanel({ id: a.id, text: a.text });
        else if (a.go === "context") {
          setPanel(null);
          setDetail("open", true);
          send({ type: "context" });
        } else if (a.go === "host") ask(toHost.command(a.command));
        else if (a.go === "notice") setItems(produce((l) => void l.push({ kind: "notice", text: a.text })));
        break;
      }
      case "loops":
        setLoops(reconcile(Array.isArray(m.items) ? m.items : [], { key: "id" }));
        break;
      case "goal_set":
        if (m.id === goalAsked) {
          if (m.error) setGoalSaid({ ok: false, text: String(m.error) });
          else {
            setGoalSaid({ ok: true, text: String(m.said ?? "The goal is set.") });
            if (panel()?.id === "goal") setPanel(null);
          }
        }
        break;
      case "goal_pause":
      case "goal_resume":
      case "goal_cancel":
      case "goal_drop":
        setTaskSaid(String(m.error ?? m.said ?? ""));
        break;
      case "loop_add":
      case "loop_stop":
        setLoopSaid({ ok: !m.error, text: String(m.error ?? m.said ?? "") });
        break;
      case "sessions":
        setSessions(reconcile(Array.isArray(m.items) ? m.items : [], { key: "id" }));
        break;
      case "session_found":
        setFound({ words: String(m.words ?? ""), items: Array.isArray(m.items) ? m.items : [] });
        break;
      case "projects":
        setProjects({
          items: Array.isArray(m.items) ? m.items : null,
          current: m.current ?? null,
          problem: typeof m.problem === "string" ? m.problem : "",
          canCreate: m.can_create === true,
        });
        break;
      case "notice":
        if (typeof m.of === "string" && m.of.startsWith("project_")) setProjectSaid({ ok: !m.error, text: String(m.text ?? "") });
        break;
    }
  });
}

const [taskSaid, setTaskSaid] = createSignal("");
const [goalSaid, setGoalSaid] = createSignal<{ ok: boolean; text: string } | null>(null);
let goalAsked = 0;
const [loops, setLoops] = createStore<{ id: number; every: number; every_words: string; prompt: string; edits: boolean; runs: number; skipped: number; last: string | null }[]>([]);
const [loopSaid, setLoopSaid] = createSignal<{ ok: boolean; text: string } | null>(null);
const [sessions, setSessions] = createStore<SessionRow[]>([]);
const [found, setFound] = createSignal<{ words: string; items: { id: string; seq?: number; text: string }[] } | null>(null);
const [projects, setProjects] = createStore<{ items: { id: string; name: string; description?: string; archived?: boolean; role?: string }[] | null; current: { id: string; name: string } | null; problem: string; canCreate: boolean }>({
  items: null,
  current: null,
  problem: "",
  canCreate: false,
});
const [projectSaid, setProjectSaid] = createSignal<{ ok: boolean; text: string } | null>(null);

/** The view over the box, if one is open. */
export function Panels() {
  hearPanels();
  return (
    <Show when={panel()}>
      {(p) => (
        <Switch>
          <Match when={p().id === "tasks"}>
            <TasksPanel />
          </Match>
          <Match when={p().id === "goal"}>
            <GoalPanel text={p().text ?? ""} />
          </Match>
          <Match when={p().id === "job"}>
            <JobPanel />
          </Match>
          <Match when={p().id === "backlog"}>
            <BacklogPanel />
          </Match>
          <Match when={p().id === "loops"}>
            <LoopsPanel />
          </Match>
          <Match when={p().id === "sessions"}>
            <SessionsPanel />
          </Match>
          <Match when={p().id === "projects"}>
            <ProjectsPanel />
          </Match>
        </Switch>
      )}
    </Show>
  );
}

function words(g: Goal): string {
  const parts = [`${g.status}`, `${g.turns} turn${g.turns === 1 ? "" : "s"}`];
  if (g.steps) parts.push(`${g.steps} step${g.steps === 1 ? "" : "s"}`);
  if (g.ms) parts.push(`${Math.round(g.ms / 1000)} s`);
  if (g.cost) parts.push(costWords(g.cost, g.budget?.currency ?? undefined, g.cost_approx));
  return parts.join(" · ");
}

function budgetWords(g: Goal): string {
  const b = g.budget;
  if (!b) return "";
  if (b.until_met) return "until it is met";
  const parts = [b.steps ? `${b.steps} steps` : "", b.minutes ? `${b.minutes} minutes` : "", b.tokens ? `${b.tokens} tokens` : "", b.cost ? costWords(b.cost, b.currency ?? undefined) : ""].filter(Boolean);
  return parts.join(", ");
}

/** A request that starts model work, sent unless the project rule holds it (the buttons are off then, too). */
function sendHeld(m: { type: string }): void {
  const held = heldRequest(m.type, projectGate());
  if (held) setTaskSaid(held);
  else send(m);
}

function TasksPanel() {
  const empty = () => !tasks.plan && !tasks.goal && !tasks.checklist && !(tasks.next?.length) && !tasks.jobs.length;
  return (
    <Frame title="Tasks">
      <Show when={empty()}>
        <p class="muted">Nothing is planned or running. A goal keeps the agent working on a task until it is done: set one.</p>
      </Show>
      <Show when={tasks.plan}>
        {(plan) => (
          <div class="view-block">
            <h3>Plan: {plan().title}</h3>
            <ol class="steps">
              <For each={plan().steps}>
                {(s) => (
                  <li classList={{ [s.status]: true }}>
                    <span class="mark" aria-hidden="true">
                      <Glyph c={MARK[s.status] ?? "○"} />
                    </span>{" "}
                    {s.title} <span class="sr">({s.status})</span>
                  </li>
                )}
              </For>
            </ol>
            <Show when={plan().review === "proposed"}>
              <p class="muted">This plan waits for your review: answer it in the chat.</p>
            </Show>
          </div>
        )}
      </Show>
      <Show when={tasks.checklist}>
        {(c) => (
          <div class="view-block">
            <h3>
              Checklist: {c().name} <span class="muted">{c().done} of {c().total} ticked</span>
            </h3>
            <ol class="steps">
              <For each={c().items}>
                {(i) => (
                  <li classList={{ done: i.done, todo: !i.done }}>
                    <span class="mark" aria-hidden="true">
                      <Glyph c={i.done ? MARK.done : MARK.todo} />
                    </span>{" "}
                    {i.text} <span class="sr">({i.done ? "done" : "not done"})</span>
                  </li>
                )}
              </For>
            </ol>
          </div>
        )}
      </Show>
      <div class="view-block">
        <h3>Goal</h3>
        <Show when={tasks.goal} fallback={<p class="muted">No goal is being worked on.</p>}>
          {(g) => (
            <>
              <p>{g().text}</p>
              <p class="muted">{words(g())}{budgetWords(g()) ? ` · limit: ${budgetWords(g())}` : ""}</p>
              <Show when={g().check}>
                {(c) => (
                  <p class="muted">
                    Checked by {c().kind === "command" ? "the command" : "the condition"} <code>{c().text}</code>
                  </p>
                )}
              </Show>
              <Show when={g().said || g().outcome}>
                <p class="muted">{g().said || g().outcome}</p>
              </Show>
              <div class="view-actions">
                <For each={goalButtons(g().status)}>
                  {(b) => (
                    <button type="button" class="small" disabled={heldRequest(b.type, projectGate()) !== null} onClick={() => sendHeld({ type: b.type })}>
                      {b.label}
                    </button>
                  )}
                </For>
              </div>
            </>
          )}
        </Show>
        <Show when={tasks.next?.length}>
          <p class="muted">Waiting behind it:</p>
          <ol class="steps">
            <For each={tasks.next}>
              {(g, i) => (
                <li>
                  {g.text}{" "}
                  <button type="button" class="quiet small" onClick={() => send({ type: "goal_drop", place: i() + 1 })}>
                    Drop
                  </button>
                </li>
              )}
            </For>
          </ol>
          <Show when={!tasks.goal}>
            <button type="button" class="small" disabled={projectGate().held} onClick={() => sendHeld({ type: "goal_next" })}>
              Start the first
            </button>
          </Show>
        </Show>
        <Show when={projectGate().held}>
          <p class="warn" role="status">{projectGate().text}</p>
        </Show>
        <div class="view-actions">
          <button type="button" class="small" onClick={() => setPanel({ id: "goal", text: "" })}>
            Set a goal…
          </button>
        </div>
        <Show when={taskSaid()}>
          <p class="muted" role="status">{taskSaid()}</p>
        </Show>
      </div>
      <Show when={tasks.jobs.length}>
        <div class="view-block">
          <h3>Jobs</h3>
          <ul class="plain">
            <For each={tasks.jobs}>
              {(j) => (
                <li>
                  <code class="subject">{j.command}</code>{" "}
                  <span class="muted">{j.running ? "running" : j.exit === 0 ? "done" : j.exit != null ? `exit ${j.exit}` : (j.status ?? "ended")}</span>{" "}
                  <Show when={j.running}>
                    <button type="button" class="small" onClick={() => send({ type: "stop_job", id: j.id })}>
                      Stop
                    </button>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>
    </Frame>
  );
}

function GoalPanel(props: { text: string }) {
  const [f, setF] = createStore<GoalForm>(blankGoal(props.text));
  const [error, setError] = createSignal("");
  createEffect(on(() => props.text, (t) => setF("text", t)));
  setGoalSaid(null);
  const submit = (e: Event) => {
    e.preventDefault();
    const r = goalMessage(f, ++goalAsked);
    if (!r.ok) return setError(r.error);
    setError("");
    setGoalSaid(null);
    if (!send(r.msg)) setError("Code Arena is not connected.");
  };
  return (
    <Frame title="Set a goal" label="Set a goal" focus={false}>
      <form class="view-form" onSubmit={submit}>
        <p class="muted">The agent keeps working turn after turn until the goal is met, or its limit is reached.</p>
        <Show when={projectGate().held}>
          <p class="warn" role="status">{projectGate().text}</p>
        </Show>
        <label>
          <span>What is the goal</span>
          <textarea ref={(el) => queueMicrotask(() => el.focus())} rows={3} value={f.text} onInput={(e) => setF("text", e.currentTarget.value)} />
        </label>
        <label>
          <span>How is it checked</span>
          <select value={f.check} onChange={(e) => setF("check", e.currentTarget.value as GoalForm["check"])}>
            <option value="none">The agent writes a check first</option>
            <option value="command">A command that must succeed</option>
            <option value="condition">A condition the agent judges</option>
          </select>
        </label>
        <Show when={f.check !== "none"}>
          <label>
            <span>{f.check === "command" ? "The command" : "The condition"}</span>
            <input type="text" value={f.checkText} onInput={(e) => setF("checkText", e.currentTarget.value)} spellcheck={false} />
          </label>
        </Show>
        <fieldset>
          <legend>Limit</legend>
          <label class="inline">
            <input type="checkbox" checked={f.untilMet} onChange={(e) => setF("untilMet", e.currentTarget.checked)} /> Work until it is met
          </label>
          <Show when={!f.untilMet}>
            <label class="inline">
              <span>Steps</span>
              <input type="text" inputmode="numeric" size={6} value={f.steps} onInput={(e) => setF("steps", e.currentTarget.value)} />
            </label>
            <label class="inline">
              <span>Minutes</span>
              <input type="text" inputmode="numeric" size={6} value={f.minutes} onInput={(e) => setF("minutes", e.currentTarget.value)} />
            </label>
          </Show>
        </fieldset>
        <Show when={error() || goalSaid()?.ok === false}>
          <p class="problem" role="alert">{error() || goalSaid()?.text}</p>
        </Show>
        <div class="view-actions">
          <button type="submit" class="primary small" disabled={projectGate().held || !session.connected}>
            Set goal
          </button>
          <button type="button" class="small" onClick={closePanel}>
            Cancel
          </button>
        </div>
      </form>
    </Frame>
  );
}

function LoopsPanel() {
  const [every, setEvery] = createSignal("1h");
  const [prompt, setPrompt] = createSignal("");
  const [edits, setEdits] = createSignal(false);
  const [error, setError] = createSignal("");
  createEffect(() => {
    setLoopSaid(null);
    send({ type: "loops" });
  });
  const submit = (e: Event) => {
    e.preventDefault();
    const r = loopMessage(every(), prompt(), edits());
    if (!r.ok) return setError(r.error);
    setError("");
    const held = heldRequest("loop_add", projectGate());
    if (held) return setError(held);
    if (send(r.msg)) setPrompt("");
    else setError("Code Arena is not connected.");
  };
  return (
    <Frame title="Loops">
      <Show when={loops.length} fallback={<p class="muted">No loop runs. A loop gives the agent the same task again and again, at the pace you choose.</p>}>
        <ul class="plain loops">
          <For each={loops}>
            {(l) => (
              <li>
                <div>
                  <strong>Loop {l.id}</strong> <span class="muted">{l.every_words}{l.edits ? " · may edit files" : " · reads only"}</span>
                </div>
                <div>{l.prompt}</div>
                <div class="muted">{loopLine(l)}</div>
                <button type="button" class="small" onClick={() => send({ type: "loop_stop", id: l.id })}>
                  Stop loop {l.id}
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <form class="view-form" onSubmit={submit}>
        <h3>New loop</h3>
        <label>
          <span>How often</span>
          <select value={every()} onChange={(e) => setEvery(e.currentTarget.value)}>
            <For each={EVERY}>{(o) => <option value={o.value}>{o.label}</option>}</For>
          </select>
        </label>
        <label>
          <span>What each run does</span>
          <textarea rows={2} value={prompt()} onInput={(e) => setPrompt(e.currentTarget.value)} />
        </label>
        <label class="inline">
          <input type="checkbox" checked={edits()} onChange={(e) => setEdits(e.currentTarget.checked)} /> It may change files
        </label>
        <Show when={projectGate().held}>
          <p class="warn" role="status">{projectGate().text}</p>
        </Show>
        <Show when={error() || loopSaid()}>
          <p classList={{ problem: !!error() || loopSaid()?.ok === false, muted: !error() && loopSaid()?.ok !== false }} role="status">
            {error() || loopSaid()?.text}
          </p>
        </Show>
        <div class="view-actions">
          <button type="submit" class="primary small" disabled={projectGate().held || !session.connected}>
            Start loop
          </button>
        </div>
      </form>
    </Frame>
  );
}

function SessionsPanel() {
  const [words, setWords] = createSignal("");
  createEffect(() => {
    setFound(null);
    send({ type: "sessions" });
  });
  const busy = () => session.running;
  const groups = () => sessionGroups(sessions);
  return (
    <Frame
      title="Sessions"
      actions={
        <button type="button" class="small" disabled={busy()} onClick={() => send({ type: "session_new" })}>
          New session
        </button>
      }
    >
      <form
        class="view-form row"
        role="search"
        onSubmit={(e) => {
          e.preventDefault();
          if (words().trim()) send({ type: "session_search", words: words().trim() });
          else setFound(null);
        }}
      >
        <input type="search" aria-label="Search this folder's sessions" placeholder="Search what was said" value={words()} onInput={(e) => setWords(e.currentTarget.value)} />
        <button type="submit" class="small">Search</button>
      </form>
      <Show when={busy()}>
        <p class="muted">Another session can be taken up when the answer is done.</p>
      </Show>
      <Show when={found()}>
        {(f) => (
          <div class="view-block">
            <h3>Found for “{f().words}”</h3>
            <Show when={f().items.length} fallback={<p class="muted">No session said all of those words.</p>}>
              <ul class="plain">
                <For each={f().items}>
                  {(i) => (
                    <li>
                      <button type="button" class="link" disabled={busy()} onClick={() => send({ type: "session_resume", id: i.id })}>
                        {i.text}
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </div>
        )}
      </Show>
      <For each={groups()}>
        {(g) => (
          <div class="view-block">
            <h3>{g.label}</h3>
            <ul class="plain">
              <For each={g.items}>
                {(s) => (
                  <li>
                    <button type="button" class="session" disabled={busy() || s.current} aria-current={s.current ? "true" : undefined} onClick={() => send({ type: "session_resume", id: s.id })}>
                      <span>{sessionTitle(s)}</span>
                      <span class="muted">{s.current ? "this one" : `${s.messages} message${s.messages === 1 ? "" : "s"}`}{s.unsent ? " · not all in Arena yet" : ""}{sessionState(s) ? ` · ${sessionState(s)}` : ""}</span>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </div>
        )}
      </For>
      <Show when={!sessions.length}>
        <p class="muted">No session of this folder has a message yet.</p>
      </Show>
    </Frame>
  );
}

function ProjectsPanel() {
  const [name, setName] = createSignal("");
  createEffect(() => {
    setProjectSaid(null);
    send({ type: "projects", scope: "mine" });
  });
  return (
    <Frame title="Projects">
      <Show when={projects.problem}>
        <p class="muted" role="status">{projects.problem}</p>
      </Show>
      <Show when={projects.items}>
        {(list) => (
          <>
            <p class="muted">
              This session counts to: <strong>{projects.current?.name ?? "no project"}</strong>
            </p>
            <ul class="plain">
              <For each={list().filter((p) => !p.archived)}>
                {(p) => (
                  <li>
                    <button type="button" class="session" aria-current={projects.current?.id === p.id ? "true" : undefined} disabled={projects.current?.id === p.id} onClick={() => send({ type: "project_set", id: p.id })}>
                      <span>{p.name}</span>
                      <span class="muted">{p.description ?? ""}</span>
                    </button>
                  </li>
                )}
              </For>
            </ul>
            <Show when={projects.current}>
              <button type="button" class="small" onClick={() => send({ type: "project_set", id: "none" })}>
                Put it in no project
              </button>
            </Show>
            <Show when={projects.canCreate}>
              <form
                class="view-form row"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (name().trim() && send({ type: "project_new", name: name().trim(), global: false })) setName("");
                }}
              >
                <input type="text" aria-label="New project's name" placeholder="New project" value={name()} onInput={(e) => setName(e.currentTarget.value)} />
                <button type="submit" class="small" disabled={!name().trim()}>Create</button>
              </form>
            </Show>
          </>
        )}
      </Show>
      <Show when={projectSaid()}>
        <p classList={{ problem: projectSaid()?.ok === false, muted: projectSaid()?.ok !== false }} role="status">{projectSaid()?.text}</p>
      </Show>
    </Frame>
  );
}
