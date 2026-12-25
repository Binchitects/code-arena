// Schedules in the status line: a button that opens the list (each schedule with its next run, Run now, Pause, Edit and
// History), the form that makes or changes one (no JSON: plain words for when, rows for triggers and actions), and a
// schedule's history. The driver does the work (`schedule_*` messages, see crates/ca-cli/src/ide_automation.rs);
// `schedules.ts` has the logic. VS Code shows this same page.
import { For, Show, createSignal, onCleanup } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import "./schedules.css";
import {
  ACTION_KINDS,
  MODES,
  TRIGGER_KINDS,
  WHEN_LABEL,
  type ActionRow,
  type Form,
  type KeptRun,
  type Past,
  type Schedule,
  type Time,
  type Trend,
  type TriggerRow,
  blank,
  formOf,
  keptOf,
  keptStop,
  lateness,
  messageOf,
  pastLine,
  previewOf,
  problem,
  stateLine,
  trendLine,
} from "./schedules";
import { listen, send, session } from "./stream";

type View = "list" | "form" | "history";

const [state, setState] = createStore<{
  schedules: Schedule[];
  /** The runs of `-p --keep-going`, and the output of the one opened. */
  kept: KeptRun[];
  keptLog: { id: string; text: string };
  resident: boolean;
  /** The driver knows what 2.1 added to a schedule (a 2.0 one would drop those fields without a word). */
  has21: boolean;
  error: string;
  notice: string;
  preview: { ok: boolean; words: string; cron: string; error: string; next: Time[] };
  history: { name: string; runs: Past[]; trend: Trend | null; error: string };
  log: { run: string; text: string; error: string };
}>({
  schedules: [],
  kept: [],
  keptLog: { id: "", text: "" },
  resident: false,
  has21: false,
  error: "",
  notice: "",
  preview: { ok: false, words: "", cron: "", error: "", next: [] },
  history: { name: "", runs: [], trend: null, error: "" },
  log: { run: "", text: "", error: "" },
});

const [open, setOpen] = createSignal(false);
const [view, setView] = createSignal<View>("list");

/** Whether the page listens to the driver's schedule messages already (once, for the page's life). */
let listening = false;

function hear() {
  if (listening) return;
  listening = true;
  listen((m) => {
    switch (m.type) {
      case "automation":
        setState("schedules", reconcile((m.schedules ?? []) as Schedule[], { key: "name" }));
        setState("resident", m.resident === true);
        setState("has21", m.schedule_2_1 === true);
        setState("error", typeof m.error === "string" ? m.error : "");
        break;
      case "kept_runs":
        setState("kept", reconcile(keptOf(m), { key: "id" }));
        break;
      case "kept_log":
        if (m.id === state.keptLog.id) setState("keptLog", "text", m.error ?? m.text ?? "");
        break;
      case "schedule_words":
        setState("preview", { ok: m.ok === true, words: m.words ?? "", cron: m.cron ?? "", error: m.error ?? "", next: m.next ?? [] });
        break;
      case "schedule_history":
        setState("history", { name: m.name ?? "", runs: m.error ? [] : (m.runs ?? []), trend: m.error ? null : (m.trend ?? null), error: m.error ?? "" });
        break;
      case "schedule_log":
        setState("log", { run: m.run ?? "", text: m.text ?? "", error: m.error ?? "" });
        break;
      case "notice":
        if (typeof m.of === "string" && m.of.startsWith("schedule_")) {
          setState("notice", m.text ?? "");
          // A change that was made closes its form; one that was refused leaves it as it is.
          if (m.of === "schedule_save" && m.error !== true) setView("list");
        }
        break;
    }
  });
}

export function openSchedules() {
  hear();
  setOpen(true);
  setView("list");
  setState("notice", "");
  setState("keptLog", { id: "", text: "" });
  send({ type: "automation" });
  send({ type: "kept_runs" });
}

export function SchedulesButton() {
  return (
    <>
      <button class="quiet small" title="Schedules: prompts Code Arena runs on its own" onClick={openSchedules}>
        Schedules
      </button>
      <Show when={open()}>
        <Panel />
      </Show>
    </>
  );
}

function Panel() {
  const [form, setForm] = createStore<Form>(blank(session.folder));
  const close = () => setOpen(false);
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      if (view() === "list") close();
      else setView("list");
    }
  };
  document.addEventListener("keydown", onKey);
  onCleanup(() => document.removeEventListener("keydown", onKey));
  const names = () => state.schedules.map((s) => s.name);
  return (
    <div class="sched-back" onClick={close}>
      <div class="sched" role="dialog" aria-label="Schedules" onClick={(e) => e.stopPropagation()}>
        <header class="sched-head">
          <Show when={view() !== "list"}>
            <button class="quiet small" onClick={() => setView("list")}>
              Back
            </button>
          </Show>
          <h2>{view() === "form" ? (form.editing ? `Change ${form.name}` : "New schedule") : view() === "history" ? `History of ${state.history.name}` : "Schedules"}</h2>
          <span class="grow" />
          <Show when={view() === "list"}>
            <button
              class="small"
              onClick={() => {
                setForm(blank(session.folder));
                setView("form");
                preview(blank(session.folder));
              }}
            >
              New schedule
            </button>
          </Show>
          <button class="quiet small" aria-label="Close" onClick={close}>
            Close
          </button>
        </header>
        <Show when={state.notice}>
          <p class="sched-notice" role="status">{state.notice}</p>
        </Show>
        <Show when={view() === "list"}>
          <List
            edit={(s) => {
              setForm(formOf(s));
              setView("form");
              preview(formOf(s));
            }}
            history={(s) => {
              setState("history", { name: s.name, runs: [], trend: null, error: "" });
              setState("log", { run: "", text: "", error: "" });
              setView("history");
              send({ type: "schedule_history", name: s.name });
            }}
          />
        </Show>
        <Show when={view() === "form"}>
          <FormView form={form} set={setForm} others={names()} />
        </Show>
        <Show when={view() === "history"}>
          <HistoryView />
        </Show>
        <p class="sched-late muted">{lateness(state.resident)}</p>
      </div>
    </div>
  );
}

function List(props: { edit: (s: Schedule) => void; history: (s: Schedule) => void }) {
  return (
    <>
      <Show when={state.error}>
        <p class="sched-error" role="alert">{state.error}</p>
      </Show>
      <Show when={state.schedules.length === 0 && !state.error}>
        <p class="muted">No schedules yet. A schedule is a prompt Code Arena runs by itself, in a folder, at a time or when something happens.</p>
      </Show>
      <ul class="sched-list">
        <For each={state.schedules}>
          {(s) => (
            <li class="sched-row" classList={{ off: !s.on }}>
              <div class="sched-main">
                <strong>{s.name}</strong>
                <span class="muted">{s.cron_words ?? s.timing}</span>
                <span class="sched-state">{stateLine(s)}</span>
                <Show when={s.last_status}>
                  <span class="muted">last: {s.last_status}{s.last_words ? ` at ${s.last_words}` : ""}</span>
                </Show>
                <Show when={s.last_summary}>
                  <span class="muted sched-summary">“{s.last_summary}”</span>
                </Show>
                <Show when={s.not_run}>
                  <span class="muted">last time not run: {s.not_run}</span>
                </Show>
                <Show when={s.last_question}>
                  <span class="sched-error">{s.last_question}</span>
                </Show>
                <Show when={s.next_times.length > 1}>
                  <span class="muted">then {s.next_times.slice(1).map((t) => t.words).join(", ")}</span>
                </Show>
                <Show when={s.notes.length}>
                  <span class="muted">{s.notes.join(" · ")}</span>
                </Show>
              </div>
              <div class="sched-acts">
                <Show when={!s.running}>
                  <button class="small" onClick={() => send({ type: "schedule_run", name: s.name })}>Run now</button>
                </Show>
                <Show when={s.running}>
                  <button class="small" onClick={() => send({ type: "schedule_stop", name: s.name })}>Stop</button>
                </Show>
                <Show when={s.held}>
                  <button class="small" onClick={() => send({ type: "schedule_confirm", name: s.name })}>Confirm</button>
                </Show>
                <Show when={s.triggers.some((t) => t.text === "signal")}>
                  <button class="small" onClick={() => send({ type: "schedule_trigger", name: s.name })}>Signal</button>
                </Show>
                <button class="small" onClick={() => send({ type: "schedule_on", name: s.name, on: !s.on })}>
                  {s.on ? "Pause" : "Resume"}
                </button>
                <button class="small" onClick={() => props.edit(s)}>Edit</button>
                <button class="small" onClick={() => props.history(s)}>History</button>
              </div>
            </li>
          )}
        </For>
      </ul>
      <Kept />
    </>
  );
}

/** The runs a terminal started with --keep-going: they work on when it closes, so they are seen and stopped here. */
function Kept() {
  const openLog = (r: KeptRun) => {
    if (state.keptLog.id === r.id) return setState("keptLog", { id: "", text: "" });
    setState("keptLog", { id: r.id, text: "Reading its output…" });
    send({ type: "kept_log", id: r.id });
  };
  return (
    <Show when={state.kept.length}>
      <h3 class="sched-kept">Kept going</h3>
      <ul class="sched-list">
        <For each={state.kept}>
          {(r) => (
            <li class="sched-row">
              <div class="sched-main">
                <strong>{r.prompt || r.id}</strong>
                <span class="muted">{r.folder}</span>
                <span class="sched-state">{r.state}</span>
                <Show when={state.keptLog.id === r.id}>
                  <pre class="sched-log">{state.keptLog.text}</pre>
                </Show>
              </div>
              <div class="sched-acts">
                <button class="small" aria-expanded={state.keptLog.id === r.id} onClick={() => openLog(r)}>Output</button>
                <button class="small" onClick={() => send({ type: "kept_stop", id: r.id })}>{keptStop(r)}</button>
              </div>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}

let previewTimer: ReturnType<typeof setTimeout> | undefined;

/** Asks what the timing means, a moment after the person stops typing. */
function preview(f: Form) {
  clearTimeout(previewTimer);
  const m = previewOf(f);
  if (!m) {
    setState("preview", { ok: false, words: "", cron: "", error: "", next: [] });
    return;
  }
  previewTimer = setTimeout(() => send(m), 250);
}

function FormView(props: { form: Form; set: (...a: any[]) => void; others: string[] }) {
  const f = () => props.form;
  const set = <K extends keyof Form>(k: K, v: Form[K]) => {
    props.set(k, v);
    if (k === "timing" || k === "words" || k === "every" || k === "at" || k === "cron") preview(f());
  };
  const mistake = () => problem(f());
  const save = () => {
    if (!mistake()) send(messageOf(f()));
  };
  const text = (label: string, k: "name" | "folder" | "model" | "guard" | "hours" | "retries" | "retryDelay" | "timeout" | "every" | "idle" | "holidays", opts: { hint?: string; disabled?: boolean } = {}) => (
    <label class="sched-field">
      <span>{label}</span>
      <input value={f()[k]} placeholder={opts.hint} disabled={opts.disabled} onInput={(e) => set(k, e.currentTarget.value)} />
    </label>
  );
  return (
    <form class="sched-form" onSubmit={(e) => { e.preventDefault(); save(); }}>
      {text("Name", "name", { disabled: f().editing })}
      <label class="sched-field">
        <span>What it does</span>
        <textarea rows={4} value={f().prompt} placeholder="Look at yesterday's commits and say what needs attention." onInput={(e) => set("prompt", e.currentTarget.value)} />
      </label>
      {text("Folder", "folder")}
      <label class="sched-field">
        <span>Mode</span>
        <select value={f().mode} onChange={(e) => set("mode", e.currentTarget.value)}>
          <For each={MODES}>{(m) => <option value={m}>{m}</option>}</For>
        </select>
      </label>

      <fieldset>
        <legend>When</legend>
        <div class="sched-seg" role="radiogroup" aria-label="How the time is said">
          <For each={[["words", "In words"], ["every", "Every so often"], ["cron", "Cron"], ["triggers", "Only on triggers"]] as const}>
            {([k, label]) => (
              <button type="button" role="radio" aria-checked={f().timing === k} classList={{ on: f().timing === k }} onClick={() => set("timing", k)}>
                {label}
              </button>
            )}
          </For>
        </div>
        <Show when={f().timing === "words"}>
          <label class="sched-field">
            <span>Say it</span>
            <input value={f().words} placeholder="every weekday at 9" onInput={(e) => set("words", e.currentTarget.value)} />
          </label>
          <p class="muted">Like: every weekday at 9 · every monday and friday at 18:30 · every 15 minutes · on the 1st at 8</p>
        </Show>
        <Show when={f().timing === "every"}>
          {text("Every", "every", { hint: "30m, 2h or 1d" })}
          <label class="sched-field">
            <span>At (a day or more)</span>
            <input value={f().at} placeholder="09:00" onInput={(e) => set("at", e.currentTarget.value)} />
          </label>
        </Show>
        <Show when={f().timing === "cron"}>
          <label class="sched-field">
            <span>Cron</span>
            <input value={f().cron} placeholder="0 9 * * 1-5" onInput={(e) => set("cron", e.currentTarget.value)} />
          </label>
          <p class="muted">Five fields in local time: minute, hour, day of the month, month, weekday.</p>
        </Show>
        <Show when={f().timing === "triggers"}>
          <p class="muted">It has no time of its own: only the triggers below start it.</p>
        </Show>
        <Show when={f().timing !== "triggers"}>
          <div class="sched-preview" aria-live="polite">
            <Show when={state.preview.ok}>
              <strong>{state.preview.words}</strong>
              <Show when={f().timing === "words"}>
                <span class="muted"> (cron {state.preview.cron})</span>
              </Show>
              <For each={state.preview.next}>{(t) => <div>{t.words}</div>}</For>
            </Show>
            <Show when={!state.preview.ok && state.preview.error}>
              <span class="sched-error">{state.preview.error}</span>
            </Show>
          </div>
        </Show>
      </fieldset>

      <fieldset>
        <legend>Only run when</legend>
        {text("A command succeeds", "guard", { hint: "test -f build.lock  (a cheap check; no model is asked)" })}
        <label class="sched-check">
          <input type="checkbox" checked={f().onlyIfChanges} onChange={(e) => set("onlyIfChanges", e.currentTarget.checked)} />
          <span>the folder has changes (git)</span>
        </label>
        {text("The time of day is within", "hours", { hint: "09:00-17:30" })}
        <Show when={!state.has21}>
          <p class="muted">The Code Arena on this computer is older than 2.1: its calendar, power, idle and tool-list settings are not offered, since it would drop them. Update it to use them.</p>
        </Show>
        <Show when={state.has21}>
        <label class="sched-field">
          <span>The day and hour are in one of these windows (a line each)</span>
          <textarea rows={2} value={f().windows} placeholder={"mon-fri 09:00-17:30\nsat"} onInput={(e) => set("windows", e.currentTarget.value)} />
        </label>
        {text("It is none of these days off", "holidays", { hint: "2026-12-25, 03-21, 2027-03-20..2027-03-24" })}
        <label class="sched-field">
          <span>The computer is</span>
          <select value={f().power} onChange={(e) => set("power", e.currentTarget.value as Form["power"])}>
            <option value="any">on any power</option>
            <option value="ac">plugged in</option>
            <option value="battery">on battery</option>
          </select>
        </label>
        {text("The keyboard and mouse were idle for", "idle", { hint: "10m (where the system tells it; else when its load is low)" })}
        <label class="sched-field">
          <span>When the computer is not as asked, or that is not known</span>
          <select value={f().ifUnmet} onChange={(e) => set("ifUnmet", e.currentTarget.value as Form["ifUnmet"])}>
            <option value="skip">skip that run</option>
            <option value="wait">wait, and look again</option>
          </select>
        </label>
        <p class="muted">A calendar is not fetched: days off are the dates written here. A run never starts silently when power or idleness cannot be read.</p>
        </Show>
      </fieldset>

      <Show when={state.has21}>
      <fieldset>
        <legend>Tools its runs may use</legend>
        <label class="sched-field">
          <span>Only these tools (names, * for any characters; empty: no limit)</span>
          <textarea rows={2} value={f().tools} placeholder="read_file, grep, list_dir, mcp__docs__*" onInput={(e) => set("tools", e.currentTarget.value)} />
        </label>
        <p class="muted">Any other tool is refused in the run, in every mode, with a message that names this list.</p>
      </fieldset>
      </Show>

      <fieldset>
        <legend>Also start it when</legend>
        <Rows
          rows={f().triggers}
          add={() => set("triggers", [...f().triggers, { kind: "files", arg: "" }])}
          remove={(i) => set("triggers", f().triggers.filter((_, j) => j !== i))}
          addLabel="Add a trigger"
        >
          {(r: TriggerRow, i: number) => (
            <>
              <select value={r.kind} aria-label="Trigger" onChange={(e) => set("triggers", f().triggers.map((x, j) => (j === i ? { kind: e.currentTarget.value as TriggerRow["kind"], arg: "" } : x)))}>
                <For each={TRIGGER_KINDS}>{(k) => <option value={k.kind}>{k.label}</option>}</For>
              </select>
              <Show when={TRIGGER_KINDS.find((k) => k.kind === r.kind)?.needs}>
                {(need) => (
                  <input
                    aria-label={need()}
                    value={r.arg}
                    placeholder={TRIGGER_KINDS.find((k) => k.kind === r.kind)?.hint}
                    list={r.kind === "after" ? "sched-names" : undefined}
                    onInput={(e) => set("triggers", f().triggers.map((x, j) => (j === i ? { ...x, arg: e.currentTarget.value } : x)))}
                  />
                )}
              </Show>
            </>
          )}
        </Rows>
        <datalist id="sched-names">
          <For each={props.others}>{(n) => <option value={n} />}</For>
        </datalist>
      </fieldset>

      <fieldset>
        <legend>After a run</legend>
        <Rows
          rows={f().actions}
          add={() => set("actions", [...f().actions, { on: "success", kind: "notify", arg: "" }])}
          remove={(i) => set("actions", f().actions.filter((_, j) => j !== i))}
          addLabel="Add an action"
        >
          {(r: ActionRow, i: number) => (
            <>
              <select value={r.on} aria-label="When" onChange={(e) => set("actions", f().actions.map((x, j) => (j === i ? { ...x, on: e.currentTarget.value as ActionRow["on"] } : x)))}>
                <For each={Object.entries(WHEN_LABEL)}>{([k, label]) => <option value={k}>{label}</option>}</For>
              </select>
              <select value={r.kind} aria-label="Action" onChange={(e) => set("actions", f().actions.map((x, j) => (j === i ? { ...x, kind: e.currentTarget.value as ActionRow["kind"], arg: "" } : x)))}>
                <For each={ACTION_KINDS}>{(k) => <option value={k.kind}>{k.label}</option>}</For>
              </select>
              <Show when={ACTION_KINDS.find((k) => k.kind === r.kind)?.needs}>
                {(need) => (
                  <input
                    aria-label={need()}
                    value={r.arg}
                    placeholder={ACTION_KINDS.find((k) => k.kind === r.kind)?.hint}
                    list={r.kind === "run" ? "sched-names" : undefined}
                    onInput={(e) => set("actions", f().actions.map((x, j) => (j === i ? { ...x, arg: e.currentTarget.value } : x)))}
                  />
                )}
              </Show>
            </>
          )}
        </Rows>
        <p class="muted">A web address is posted to only when your permission rules allow its host (web_fetch(domain:…)): nobody is there to ask.</p>
      </fieldset>

      <fieldset>
        <legend>If it goes wrong or overlaps</legend>
        {text("Tries again", "retries", { hint: "0" })}
        {text("Wait between tries", "retryDelay", { hint: "5m" })}
        {text("Stop a run after", "timeout", { hint: "30m" })}
        <label class="sched-field">
          <span>A time comes while it runs</span>
          <select value={f().overlap} onChange={(e) => set("overlap", e.currentTarget.value as Form["overlap"])}>
            <option value="skip">skip that run</option>
            <option value="queue">wait for it, then run</option>
          </select>
        </label>
        <label class="sched-field">
          <span>Its time passed while nothing ran it</span>
          <select value={f().catchUp} onChange={(e) => set("catchUp", e.currentTarget.value as Form["catchUp"])}>
            <option value="once">run once, late</option>
            <option value="skip">do not run it</option>
          </select>
        </label>
        <label class="sched-check">
          <input type="checkbox" checked={f().dryFirst} onChange={(e) => set("dryFirst", e.currentTarget.checked)} />
          <span>Its first run is a dry run (plan mode) that I confirm</span>
        </label>
      </fieldset>

      <Show when={mistake()}>
        <p class="sched-error" role="alert">{mistake()}</p>
      </Show>
      <div class="sched-foot">
        <button type="submit" disabled={mistake() !== null}>{f().editing ? "Save the change" : "Add the schedule"}</button>
        <Show when={f().editing}>
          <button type="button" class="danger" onClick={() => { send({ type: "schedule_remove", name: f().name }); setView("list"); }}>
            Remove it
          </button>
        </Show>
      </div>
    </form>
  );
}

function Rows<T>(props: { rows: T[]; add: () => void; remove: (i: number) => void; addLabel: string; children: (r: T, i: number) => any }) {
  return (
    <>
      <For each={props.rows}>
        {(r, i) => (
          <div class="sched-rowline">
            {props.children(r, i())}
            <button type="button" class="small quiet" aria-label="Remove this row" onClick={() => props.remove(i())}>
              Remove
            </button>
          </div>
        )}
      </For>
      <button type="button" class="small" onClick={props.add}>
        {props.addLabel}
      </button>
    </>
  );
}

function HistoryView() {
  return (
    <>
      <Show when={state.history.error}>
        <p class="sched-error">{state.history.error}</p>
      </Show>
      <Show when={!state.history.error && state.history.runs.length === 0}>
        <p class="muted">It has not run yet.</p>
      </Show>
      <ul class="sched-list">
        <For each={[...state.history.runs].reverse()}>
          {(p) => (
            <li class="sched-row">
              <div class="sched-main">
                <span>
                  <strong>{p.started_words}</strong> {p.outcome}
                  <Show when={p.dry}> · dry run</Show>
                </span>
                <Show when={pastLine(p)}>
                  <span class="muted">{pastLine(p)}</span>
                </Show>
                <Show when={p.summary}>
                  <span class="sched-summary">“{p.summary}”</span>
                </Show>
                <For each={p.then}>{(t) => <span class="muted">then: {t}</span>}</For>
                <Show when={state.log.run === p.id}>
                  <pre class="sched-log">{state.log.error || state.log.text || "(no output)"}</pre>
                </Show>
              </div>
              <div class="sched-acts">
                <button class="small" onClick={() => send({ type: "schedule_log", name: state.history.name, run: p.id })}>
                  Output
                </button>
              </div>
            </li>
          )}
        </For>
      </ul>
      <Show when={state.history.trend}>
        {(t) => <p class="muted">{trendLine(t())}</p>}
      </Show>
    </>
  );
}
