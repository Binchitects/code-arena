// The jobs of the folder: each with its goal, status and steps. A step's words and status are edited here and kept in the
// plan's file (the steps are the plan's, so the agent reads the change at its next `plan` call); a job is resumed (a
// session takes it up) or cancelled. `job.ts` has the logic; the driver is crates/ca-cli/src/ide_job_board.rs.
import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import "./job.css";
import { type Job, STEP_STATES, type Step, type StepStatus, canCancel, canResume, cancelMessage, jobsOf, listMessage, newMessage, progressLine, resumeMessage, stepMessage } from "./job";
import { Frame } from "./frame";
import { listen, send } from "./stream";

export function JobPanel() {
  const [heard, setHeard] = createSignal(false);
  const [jobs, setJobs] = createStore<{ items: Job[] }>({ items: [] });
  const [said, setSaid] = createSignal("");
  const [goal, setGoal] = createSignal("");
  const ask = () => send(listMessage());
  const put = (m: Record<string, unknown> | null): boolean => {
    if (!m) return false;
    setSaid("");
    if (send(m)) return true;
    setSaid("Not connected to Code Arena now: nothing was changed.");
    return false;
  };
  onMount(ask);
  onCleanup(
    listen((m) => {
      if (m.type === "job_list") {
        setJobs("items", reconcile(jobsOf(m), { key: "id" }));
        setHeard(true);
      } else if (m.type === "job_step" || m.type === "job_cancel" || m.type === "job_new" || m.type === "job_resume" || m.type === "job_attach") {
        if (m.error) setSaid(String(m.error));
        ask();
      } else if (m.type === "turn_end" || m.type === "state" || (m.type === "tool_end" && m.name === "plan")) {
        // The agent changed the plan, or another session was opened.
        ask();
      }
    }),
  );
  return (
    <Frame title="Jobs">
      <div class="jb-root">
        <Show when={said()}>
          <p class="problem" role="alert">{said()}</p>
        </Show>
        <p class="muted">A job is a goal with its steps. The steps are the agent's plan: change a step here and the agent reads it at its next plan call. Resume starts a session with the goal, the steps left and the skills in use.</p>
        <form
          class="view-form row"
          onSubmit={(e) => {
            e.preventDefault();
            if (put(newMessage(goal()))) setGoal("");
          }}
        >
          <input type="text" maxlength={4000} aria-label="New job's goal" placeholder="New job: what is it to do?" value={goal()} onInput={(e) => setGoal(e.currentTarget.value)} />
          <button type="submit" class="small" disabled={!goal().trim()}>Add</button>
        </form>
        <Show when={heard()} fallback={<p class="muted">Reading the jobs…</p>}>
          <Show when={jobs.items.length} fallback={<p class="muted">No jobs yet.</p>}>
            <ul class="plain">
              <For each={jobs.items}>{(j) => <Card job={j} put={put} />}</For>
            </ul>
          </Show>
        </Show>
      </div>
    </Frame>
  );
}

function Card(props: { job: Job; put: (m: Record<string, unknown> | null) => boolean }) {
  const j = () => props.job;
  return (
    <li class="jb-card" data-job={j().id}>
      <div class="row">
        <strong class="jb-goal">{j().goal}</strong>
        <span class={`jb-status jb-${j().status}`}>{j().status}</span>
      </div>
      <p class="muted jb-facts">
        {progressLine(j())}
        <Show when={j().skills.length}> · skills: {j().skills.join(", ")}</Show>
        <Show when={j().note}> · {j().note}</Show>
      </p>
      <ol class="plain jb-steps" aria-label={`Steps of ${j().goal}`}>
        <For each={j().steps}>{(s) => <StepRow job={j()} step={s} put={props.put} />}</For>
      </ol>
      <div class="row">
        <Show when={canResume(j())}>
          <button class="small" onClick={() => props.put(resumeMessage(j()))}>Resume</button>
        </Show>
        <Show when={canCancel(j())}>
          <button class="small quiet" onClick={() => props.put(cancelMessage(j()))}>Cancel</button>
        </Show>
      </div>
    </li>
  );
}

function StepRow(props: { job: Job; step: Step; put: (m: Record<string, unknown> | null) => boolean }) {
  const [text, setText] = createSignal<string | null>(null);
  const s = () => props.step;
  const saveText = () => {
    const t = text();
    setText(null);
    if (t !== null) props.put(stepMessage(props.job, s().number, { title: t }));
  };
  return (
    <li class="jb-step">
      <select
        aria-label={`Status of step ${s().number}`}
        value={s().status}
        onChange={(e) => {
          props.put(stepMessage(props.job, s().number, { status: e.currentTarget.value as StepStatus }));
          // Drawn as it is kept: a refused change puts it back.
          e.currentTarget.value = s().status;
        }}
      >
        <For each={STEP_STATES}>{(o) => <option value={o.status}>{o.title}</option>}</For>
      </select>
      <input
        type="text"
        class="jb-words"
        maxlength={500}
        aria-label={`Words of step ${s().number}`}
        value={text() ?? s().title}
        onInput={(e) => setText(e.currentTarget.value)}
        onBlur={saveText}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            saveText();
          } else if (e.key === "Escape") {
            setText(null);
            e.currentTarget.value = s().title;
          }
        }}
      />
    </li>
  );
}
