// The box under a chat: the words, the ways they go, Stop, what waits, and how a chat through Arena stands.
import { For, type JSX, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Codicon } from "../../icon";
import { type Row as Waiting, moveOf, rowsOf } from "../../queue";
import { send, session } from "../../stream";
import { modelLine } from "../../window";
import { tooLong } from "../box";
import { app, boxFor, goTo, keepDrafts, open, openRow, queue, sendTo, setQueue, stop, stopping, turn, write } from "../phone";
import { boxOf, pcName, saidToo } from "../may";
import { saysOf, wordsOf } from "../waits";
import { IconButton, Round } from "./parts";
import { way } from "../way";

/** Words of the person's: as tall as they are, up to some lines; 16 px, so that no phone zooms into it. */
export function Words(props: { value: string; label: string; hint: string; locked?: boolean; onInput: (text: string) => void; rows?: number; focus?: boolean }) {
  let area!: HTMLTextAreaElement;
  const fit = () => {
    // What the browser does by itself where it can (`field-sizing`), asked for once an input elsewhere.
    if (CSS.supports("field-sizing", "content")) return;
    area.style.height = "auto";
    area.style.height = `${area.scrollHeight}px`;
  };
  createEffect(on(() => props.value, (v) => {
    if (area.value !== v) area.value = v;
    fit();
  }));
  onMount(() => props.focus && area.focus());
  return (
    <textarea
      ref={area}
      dir="auto"
      rows={props.rows ?? 1}
      placeholder={props.hint}
      aria-label={props.label}
      readOnly={props.locked}
      onInput={(e) => props.onInput(e.currentTarget.value)}
      onBlur={keepDrafts}
    />
  );
}

export function BoxView() {
  const may = createMemo(() => boxOf(app, openRow(), open(), session.mode));
  const row = () => open()!.row;
  const box = () => boxFor(row());
  const words = () => box().text.trim() !== "";
  const arena = () => (open()!.way === "arena" ? open()!.arena : undefined);
  const running = () => session.running && open()!.lost === undefined;
  /** Words of before stand where none can be written now: they are not hidden with the box. */
  const left = () => !may().there && words();
  const on_ = () => box().sent !== undefined;
  const ready = () => may().goes && words() && !on_() && !tooLong(box().text);
  const queues = () => may().queue && running();
  /** The way the setting on the computer names stands last, as the button. */
  const steers = () => !queues() || app.whileWorking === "steer";
  const send_ = (when: "now" | "after") => sendTo(row(), when);
  const hint = () => (!may().goes ? "Write, to send it later" : running() ? "Write to it while it works" : "Write a message");
  const way = (label: string, when: "now" | "after", main: boolean): JSX.Element => (
    <button type="button" class="ph-capsule" classList={{ primary: main }} disabled={!ready()} onClick={() => send_(when)}>
      <span><Show when={when === "after"}><Codicon name="list-ordered" /></Show>{label}<Show when={when === "now"}><Codicon name="arrow-up" /></Show></span>
    </button>
  );
  /** What is told of the session under the words: how it works, and with what. Neither is chosen here. */
  const mode = () => MODE[session.mode ?? ""];
  const stops = () => turn() === undefined || stopping() === turn();
  const stopWords = () => (stopping() !== undefined && stopping() === turn() ? "Stopping" : "Stop");
  /** Nothing can be written: Stop stands alone, with its word. */
  const alone = () => !may().there && !left();
  return (
    <div class="ph-box">
      <Show when={may().queue || may().waits}><Waits only={!may().queue} /></Show>
      <Show when={may().says ?? (left() ? "This cannot be sent from here. What you wrote is kept." : undefined)}>
        {(says) => <p class="ph-says" classList={{ strong: !!arena()?.again || !!arena()?.keep }} role="status">{says()}</p>}
      </Show>
      <Show when={arena()?.again || arena()?.keep}>
        <div class="buttons ph-again">
          <Show when={arena()?.keep}><button type="button" onClick={() => send({ type: "arena_keep", row: row() })}>Keep this part</button></Show>
          <Show when={arena()?.again}><button type="button" class="primary" onClick={() => send({ type: "arena_again", row: row() })}>{again(arena()!.state)}</button></Show>
        </div>
      </Show>
      <Show when={saidToo(may().says, box().said)}>{(said) => <p class="ph-says danger" role="alert">{said()}</p>}</Show>
      <Show when={may().there || left() || (may().stop && running())}>
        <div class="ph-write" classList={{ sent: on_(), bare: alone() }}>
          <Show when={!alone()}>
            <Words value={box().text} label="Message" hint={hint()} locked={on_() || left()} onInput={(t) => write(row(), t)} />
          </Show>
          <div class="ph-ways">
            <Show when={!alone()}>
              <Show when={arena()} fallback={
                <span class="ph-told">
                  <Show when={mode()}><span><Codicon name="shield" /> {mode()}</span></Show>
                  <Show when={session.model}><span class="ph-cut">{modelLine(session.context, session.model, session.running)}</span></Show>
                </span>
              }>
                <span class="ph-told">
                  <button type="button" class="ph-model" disabled={running()} onClick={() => goTo({ at: "models", of: row() })}>
                    <span class="ph-cut">{arena()!.model ?? session.model ?? "Model"}</span> <Codicon name="chevron-down" />
                  </button>
                </span>
              </Show>
            </Show>
            <span class="ph-go">
              <Show when={on_()}><span class="muted ph-small" role="status">Sending</span></Show>
              <Show when={running() && may().stop}>
                <Show when={alone()} fallback={<Round class="ph-stop" label={stopWords()} disabled={stops()} onClick={stop} />}>
                  <button type="button" class="ph-capsule ph-stop" disabled={stops()} onClick={stop}><span><span class="ph-square" aria-hidden="true" />{stopWords()}</span></button>
                </Show>
              </Show>
              <Show when={may().there && running() && words()}>
                <Show when={open()!.way !== "arena"} fallback={way("Queue", "after", true)}>
                  <Show when={queues()} fallback={way("Into this run", "now", true)}>
                    <Show when={steers()} fallback={<>{way("Into this run", "now", false)}{way("Queue", "after", true)}</>}>
                      {way("Queue", "after", false)}{way("Into this run", "now", true)}
                    </Show>
                  </Show>
                </Show>
              </Show>
              <Show when={may().there && !running()}><Round class="primary" icon="arrow-up" label="Send" disabled={!ready()} onClick={() => send_("now")} /></Show>
            </span>
          </div>
        </div>
      </Show>
    </div>
  );
}

/** How the session works, as the window's own pill says it. */
const MODE: Record<string, string> = { ask: "Ask", "auto-edit": "Auto-edit", plan: "Plan", yolo: "Yolo" };
const again = (state: string) => (state === "not_sent" ? "Send it again" : state === "beside" ? "Add it to Arena" : "Ask again");

/** What waits, each a turn of its own once the work is over: in order, with what can be done with it. `only`: it is
 * only told here, as the computer takes no word of this phone's on it. */
function Waits(props: { only: boolean }) {
  const rows = createMemo(() => rowsOf(queue.items));
  const [unfolded, setUnfolded] = createSignal(false);
  const [chosen, setChosen] = createSignal<number>();
  const many = () => (rows().length === 1 ? "1 message waits" : `${rows().length} messages wait`);
  // A word on what could not be done stands until the next thing is tried.
  const say = (m: Record<string, unknown>) => {
    setQueue("error", undefined);
    send(m);
  };
  createEffect(on(() => open()?.row, () => (setUnfolded(false), setChosen(undefined)), { defer: true }));
  const [sure, setSure] = createSignal(false);
  createEffect(() => {
    if (!sure()) return;
    const t = setTimeout(() => setSure(false), 4000);
    onCleanup(() => clearTimeout(t));
  });
  return (
    <Show when={rows().length}>
      <div class="ph-queue">
        <div class="ph-queue-head">
          <button type="button" class="ph-queue-open" aria-expanded={unfolded()} onClick={() => setUnfolded(!unfolded())}>
            <Codicon name={unfolded() ? "chevron-down" : "chevron-right"} />
            <span class="ph-queue-words" classList={{ whole: unfolded() }}>
              <strong>{many()}</strong>
              <span class="muted ph-small" dir="auto">{saysOf(queue, props.only, pcName(app)) ?? (unfolded() ? "" : rows()[0]!.text)}</span>
            </span>
          </button>
          <Show when={!props.only}>
            <Show when={queue.held} fallback={<button type="button" class="link" onClick={() => say({ type: "queue_hold" })}>Hold</button>}>
              <button type="button" class="link" onClick={() => say({ type: "queue_continue" })}>Continue</button>
            </Show>
          </Show>
        </div>
        <Show when={queue.error}><p class="ph-says danger" role="alert">{queue.error}</p></Show>
        <Show when={unfolded()}>
          <ol>
            <For each={rows().map((r) => r.id)}>
              {(id) => (
                <Show when={rows().find((r) => r.id === id)}>
                  {(r) => <OneWaits row={r()} rows={rows()} only={props.only} chosen={chosen() === id} choose={() => setChosen(chosen() === id ? undefined : id)} say={say} />}
                </Show>
              )}
            </For>
          </ol>
          <Show when={rows().length > 1 && !props.only}>
            <div class="ph-queue-foot">
              <button type="button" class="link" classList={{ danger: sure() }} onClick={() => (sure() ? (setSure(false), say({ type: "queue_clear", only: "after" })) : setSure(true))}>
                {sure() ? "Really remove them all?" : "Remove all"}
              </button>
            </div>
          </Show>
        </Show>
      </div>
    </Show>
  );
}

function OneWaits(props: { row: Waiting; rows: Waiting[]; only: boolean; chosen: boolean; choose: () => void; say: (m: Record<string, unknown>) => void }) {
  const [text, setText] = createSignal<string>();
  const id = () => props.row.id;
  const notes = () => wordsOf(props.row, queue.items.find((i) => i.id === id()), open()?.way === "arena" ? undefined : pcName(app));
  const move = (up: boolean) => {
    const m = moveOf(props.rows, id(), up);
    // Last: said without a `before`.
    if (m) props.say({ type: "queue_move", id: m.id, ...(m.before === null ? {} : { before: m.before }) });
  };
  const save = () => {
    const now = text()!;
    if (!now.trim() || tooLong(now)) return;
    props.say({ type: "queue_edit", id: id(), text: now });
    setText(undefined);
    props.choose();
  };
  return (
    <li classList={{ chosen: props.chosen }}>
      <Show when={text() !== undefined} fallback={
        <button type="button" class="ph-wait" aria-expanded={props.chosen} onClick={props.choose}>
          <span class="ph-wait-words" classList={{ whole: props.chosen }} dir={way(props.row.text)}>{props.row.text}</span>
          <Show when={notes()}><span class="muted ph-small ph-wait-of" dir={way(notes())}>{notes()}</span></Show>
        </button>
      }>
        <div class="ph-write">
          <Words value={text()!} label="The waiting message" hint="" onInput={setText} focus />
          <Show when={tooLong(text()!)}>{(s) => <p class="ph-says danger" role="alert">{s()}</p>}</Show>
          <div class="ph-ways">
            <span class="ph-go">
              <button type="button" onClick={() => setText(undefined)}>Cancel</button>
              <button type="button" class="primary" disabled={!text()!.trim() || !!tooLong(text()!)} onClick={save}>Save</button>
            </span>
          </div>
        </div>
      </Show>
      <Show when={props.chosen && !props.only && text() === undefined}>
        <div class="ph-wait-tools">
          <button type="button" onClick={() => props.say({ type: "queue_now", id: id() })}>{session.running ? (open()?.way === "arena" ? "Next" : "Into this run") : "Send now"}</button>
          <span class="ph-tools">
          <IconButton icon="edit" label="Change" onClick={() => setText(props.row.text)} />
          <IconButton icon="chevron-up" label="Up" disabled={!moveOf(props.rows, id(), true)} onClick={() => move(true)} />
          <IconButton icon="chevron-down" label="Down" disabled={!moveOf(props.rows, id(), false)} onClick={() => move(false)} />
          <IconButton icon="trash" label="Remove" onClick={() => props.say({ type: "queue_cancel", id: id() })} />
          </span>
        </div>
      </Show>
    </li>
  );
}
