// The computer's schedules and Arena's agents: when each runs next, what its last runs did, run now, stop. Nothing is
// made or changed here.
import { For, Show, createEffect, createSignal, on, onCleanup } from "solid-js";
import { Codicon } from "../../icon";
import { app, ask, goTo, note, openQuestion, screen } from "../phone";
import { has, pcName, serves } from "../may";
import { folderName } from "../rows";
import { moment } from "../when";
import { BackHead, Nothing, Scroll, Waits, minute } from "./parts";
import { way } from "../way";

type Run = { run: string; state: string; started?: number; ended?: number; row?: string; ask?: string };
type Flow = { id: string; kind: "schedule" | "arena"; name: string; folder?: string; when?: string; next?: number; on: boolean; running: boolean; runs?: Run[] };

const RUN: Record<string, string> = { running: "Runs", working: "Runs", waiting: "Waits for you", ok: "Done", done: "Done", completed: "Done", failed: "Failed", stopped: "Stopped", interrupted: "Interrupted", skipped: "Left out", denied: "Not allowed" };
function lastWords(r: Run): string {
  const [state, at] = [RUN[r.state] ?? r.state, r.started ? moment(r.started, minute()) : ""];
  if (state === "Runs") return at ? `Runs since ${at}` : "Runs now";
  return `Last run: ${[at, state.toLowerCase()].filter(Boolean).join(", ")}`;
}
const said = (m: Record<string, unknown>, none: string) => String(m.error ?? m.said ?? (m.type === "app_note" ? m.text : "") ?? "") || none;

const [flows, setFlows] = createSignal<{ flows: Flow[]; error?: string }>();
const look = () => ask({ type: "phone_flows" }).then((m) => void setFlows((was) => ({ flows: m.type === "phone_flows" ? ((m.flows as Flow[]) ?? []) : (was?.flows ?? []), error: (m.error ?? (m.type === "app_note" ? m.text : undefined)) as string | undefined })));

export function Schedules() {
  // Nothing tells of them by itself: asked for while the screen is there.
  createEffect(on(() => screen().at === "schedules" && serves(app, "flows"), (here) => {
    if (!here) return;
    void look();
    const t = setInterval(look, 15_000);
    onCleanup(() => clearInterval(t));
  }));
  return (
    <>
      <BackHead title="Schedules" sub={app.computer.name} />
      <Scroll>
        <Show when={serves(app, "flows")} fallback={<Nothing title="The schedules are on the computer, and it cannot be asked now" />}>
          <Show when={flows()} fallback={<Waits words="Looking for your schedules" />}>
            {(f) => (
              <>
                <Show when={f().error}><p class="ph-hint">{f().error}</p></Show>
                <For each={f().flows} fallback={<Show when={!f().error}><Nothing title="There are no schedules yet">They are made on {pcName(app)}, under Automation.</Nothing></Show>}>
                  {(w) => <FlowCard flow={w} />}
                </For>
              </>
            )}
          </Show>
        </Show>
      </Scroll>
    </>
  );
}

const [unfolded, setUnfolded] = createSignal<string>();

function FlowCard(props: { flow: Flow }) {
  const f = () => props.flow;
  const last = () => f().runs?.[0];
  const open = () => unfolded() === f().id;
  const [busy, setBusy] = createSignal(false);
  const act = (m: Record<string, unknown>, well: string) => {
    setBusy(true);
    void ask(m).then((a) => {
      setBusy(false);
      note(said(a, well));
      void look();
    });
  };
  const next = () => (!f().on ? "Switched off" : f().next ? `Next: ${moment(f().next!, minute()).replace("Tomorrow", "tomorrow")}` : "");
  return (
    <section class="ph-section ph-flow">
      <div class="ph-item-row">
        <div class="ph-item-words">
          <strong dir={way(f().name)}>{f().name}</strong>
          <span class="muted ph-small">{[f().kind === "arena" ? "Arena agent" : folderName(f().folder), f().when].filter(Boolean).join(" · ")}</span>
          <Show when={next()}><span class="muted ph-small">{next()}</span></Show>
          <Show when={last()}>{(l) => <span class="muted ph-small">{lastWords(l())}</span>}</Show>
        </div>
        <Show when={f().running} fallback={
          <Show when={has(app, "work")}><button type="button" disabled={busy()} onClick={() => act({ type: "phone_flow_run", id: f().id }, `${f().name} runs now.`)}>Run now</button></Show>
        }>
          <Show when={f().kind === "schedule" && has(app, "answer")}><button type="button" disabled={busy()} onClick={() => act({ type: "phone_flow_stop", id: f().id }, `${f().name} was stopped.`)}>Stop</button></Show>
        </Show>
      </div>
      <Show when={last()?.ask && has(app, "answer") && last()!.row}>
        <button type="button" class="primary ph-wide" onClick={() => openQuestion(last()!.row!, last()!.ask)}>Open the question</button>
      </Show>
      <Show when={f().runs?.length}>
        <button type="button" class="ph-fold" aria-expanded={open()} onClick={() => setUnfolded(open() ? undefined : f().id)}>
          <Codicon name={open() ? "chevron-down" : "chevron-right"} /> {f().runs!.length === 1 ? "Its last run" : `Its last ${f().runs!.length} runs`}
        </button>
        <Show when={open()}>
          <For each={f().runs}>
            {(r) => (
              <div class="ph-item-row run">
                <div class="ph-item-words"><span>{RUN[r.state] ?? r.state}</span><Show when={r.started}><span class="muted ph-small">{moment(r.started!, minute())}</span></Show></div>
                <span class="ph-go">
                <Show when={r.row}><button type="button" class="link" onClick={() => goTo({ at: "chat", row: r.row! })}>Chat</button></Show>
                <Show when={f().kind === "schedule"}><button type="button" class="link" onClick={() => goTo({ at: "log", id: f().id, run: r.run })}>Output</button></Show>
                </span>
              </div>
            )}
          </For>
        </Show>
      </Show>
    </section>
  );
}

/** What a run wrote, followed while it runs. */
export function Log() {
  const at = () => { const s = screen(); return s.at === "log" ? s : undefined; };
  const [text, setText] = createSignal("");
  const [end, setEnd] = createSignal<{ ended?: boolean; error?: string; cut?: boolean }>();
  createEffect(on(() => at() && `${at()!.id} ${at()!.run}`, (key) => {
    const s = at();
    if (!key || !s) return;
    let [over, from, timer] = [false, 0, 0 as unknown as ReturnType<typeof setTimeout>];
    setText("");
    setEnd(undefined);
    const next = () => void ask({ type: "phone_log", id: s.id, run: s.run, ...(from ? { after: from } : {}) }).then((m) => {
      if (over) return;
      if (typeof m.text === "string" && m.type === "phone_log") setText((t) => (m.cut ? m.text as string : t + m.text));
      if (typeof m.at === "number") from = m.at;
      const error = (m.error ?? (m.type === "app_note" ? m.text : undefined)) as string | undefined;
      setEnd((was) => ({ ended: m.ended === true, error, cut: was?.cut || m.cut === true }));
      if (m.ended !== true && !error) timer = setTimeout(next, 2000);
    });
    next();
    onCleanup(() => ((over = true), clearTimeout(timer)));
  }));
  return (
    <>
      <BackHead title="Output" sub={at()?.id.replace(/^schedule:/, "")} />
      <Scroll>
        <Show when={end()} fallback={<Waits words="Looking for the output" />}>
          <Show when={end()!.cut}><p class="ph-hint">Its beginning is left out: only the end is shown.</p></Show>
          <Show when={text()} fallback={<Nothing title={end()!.error ?? (end()!.ended ? "It wrote nothing" : "It has written nothing yet")} />}><pre class="ph-log" dir={way(text())}>{text()}</pre></Show>
          <Show when={!end()!.ended && !end()!.error}><div class="working ph-pad"><span class="spinner" aria-hidden="true" /> It still runs</div></Show>
          <Show when={text() && end()!.error}><p class="ph-hint">{end()!.error}</p></Show>
        </Show>
      </Scroll>
    </>
  );
}
