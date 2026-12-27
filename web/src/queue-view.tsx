// The queue over the box, the two ways to send while the agent works, and a message that waits for the running answer
// in the thread. `queue.ts` has the rules; the session has the one queue all its faces show.
import { For, Show, createEffect, createMemo, createSignal, onMount, untrack } from "solid-js";
import { Glyph } from "./glyph";
import { SentFiles } from "./attach-view";
import { INTO, QUEUE, RUNS_WITH, type Row, askMeanwhile, givenBack, knowsOf, moveOf, notesOf, otherKey, rowsOf, waitingOf, whenOf } from "./queue.ts";
import { listen, send, session } from "./stream";
import type { Item } from "./thread.ts";
import "./queue.css";

const [rows, setRows] = createSignal<Row[]>([]);
const [stands, setStands] = createSignal({ says: "", held: false });
const [queues, setQueues] = createSignal(false);
/** Whether the program has a queue (the installed one may be older than this page's extension). */
const [knows, setKnows] = createSignal(false);
const [folded, setFolded] = createSignal(false);
const [failed, setFailed] = createSignal<{ id: number; why: string } | undefined>();
/** The message whose words are being changed. */
const [changing, setChanging] = createSignal<number | undefined>();

const KEY = otherKey(typeof navigator === "undefined" ? "" : navigator.platform);

/** The words of the messages sent while the agent worked, by their keys, until the session took or refused them. */
const sent = new Map<string, string>();
const stamp = Math.random().toString(36).slice(2);
let next = 0;
let giveBack: (change: (box: string) => string) => void = () => {};

// Heard from the start: the first `state` may come before the box is drawn.
listen((m) => {
  setKnows((was) => knowsOf(was, m));
  if (typeof m.while_working === "string") setQueues(m.while_working === "queue");
  switch (m.type) {
    case "state":
    case "queue": {
      const now = rowsOf(waitingOf(m.type === "state" ? m.queued : m.items));
      const how = m.type === "state" ? m.queue : m;
      setRows(now);
      setStands({ says: String(how?.says ?? ""), held: typeof how?.held === "string" });
      if (m.type === "state" || m.id === failed()?.id) setFailed(undefined);
      break;
    }
    case "queue_error":
      setFailed({ id: m.id, why: String(m.reason ?? "The message could not be changed.") });
      break;
    case "user":
    case "took":
    case "queued":
      sent.delete(m.key);
      break;
    case "refused": {
      const words = m.of === "send" ? sent.get(m.key) : undefined;
      sent.delete(m.key);
      if (words) giveBack((box) => givenBack(box, words));
      break;
    }
  }
});

/** Which way the box's message goes now (`when`), and its key when the session is to say what became of it. `page`: the
 * mark of this page, for a command that is run now: the view it opens is opened here, and not by another face. */
export function way(other: boolean, words: string, page?: string): { when?: "now" | "after"; key?: string } {
  const when = whenOf({ knows: knows(), running: session.running, queues: queues(), any: rows().length > 0 }, other);
  if (page && when !== "after") return when ? { when, key: page } : { key: page };
  if (!when) return {};
  const key = `${stamp}-q${++next}`;
  sent.set(key, words);
  return { when, key };
}

/** Whether a message sent now joins the running turn, unless the other key is pressed. */
export const joins = () => whenOf({ knows: knows(), running: session.running, queues: queues(), any: false }, false) === "now";

/** How a message refused gives its words back to the box. */
export const onGivenBack = (f: typeof giveBack) => void (giveBack = f);

/** What the empty box says while the agent works. */
export const meanwhile = () => askMeanwhile(queues(), KEY, knows());

/** Whether a key pressed in the box sends the way Enter does not. */
export const sendsOther = (e: KeyboardEvent) => e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey;

/** The two ways to send while the agent works: each says what it does; the one Enter does is the last. */
export function Ways(props: { ready: boolean; submit: (other: boolean) => void }) {
  const one = (other: boolean) => {
    const queue = () => queues() !== other;
    const what = () => (queue() ? "a turn of its own, once this work is over" : "read at the next step");
    return (
      <button
        type={other ? "button" : "submit"}
        classList={{ primary: !other }}
        disabled={!props.ready}
        title={`${queue() ? QUEUE : INTO} (${other ? KEY : "Enter"}): ${what()}`}
        onClick={other ? () => props.submit(true) : undefined}
      >
        {queue() ? QUEUE : INTO}
      </button>
    );
  };
  return (
    <span class="ways">
      <Show when={knows()}>{one(true)}</Show>
      {one(false)}
    </span>
  );
}

/** The words of a waiting message being changed: Enter has the session keep them, Escape leaves them as they were. */
function Changing(props: { id: number; text: string }) {
  let area!: HTMLTextAreaElement;
  // The words as the change began: another face that changes the same message meanwhile does not write over what is
  // being typed here (the session keeps the change that comes last, as it does for the window).
  const began = untrack(() => props.text);
  onMount(() => {
    area.focus();
    area.setSelectionRange(area.value.length, area.value.length);
  });
  return (
    <textarea
      ref={area}
      class="q-change"
      dir="auto"
      rows={Math.min(4, began.split("\n").length)}
      aria-label="Change the message: Enter keeps it, Escape leaves it as it was"
      value={began}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
          e.preventDefault();
          const text = area.value.trim();
          if (text) send({ type: "queue_edit", id: props.id, text });
          leave(props.id);
        } else if (e.key === "Escape") {
          e.stopPropagation();
          leave(props.id);
        }
      }}
    />
  );
}

/** The change is over: the keyboard goes back to where it began. */
function leave(id: number) {
  setChanging(undefined);
  queueMicrotask(() => document.querySelector<HTMLElement>(`[data-waits="${id}"] [data-do="change"]`)?.focus());
}

/** A message that waits for the running answer: in the thread, changed or removed until it is read. */
export function QueuedMessage(props: { item: Item & { kind: "queued" } }) {
  const q = () => props.item;
  const can = () => q().waits === true && q().id !== undefined;
  return (
    <div class="user queued" data-waits={q().id}>
      <Show when={can() && changing() === q().id} fallback={<span dir="auto">{q().text}</span>}>
        <Changing id={q().id!} text={q().text} />
      </Show>
      <Show when={q().attachments}>{(f) => <SentFiles files={f()} />}</Show>
      <Show when={can()} fallback={<span class="tag">Sent while it worked</span>}>
        <span class="tag">
          {q().later ? "Waits for the answer to end" : "Read at the next step"}
          {" · "}
          <button type="button" class="link" data-do="change" onClick={() => setChanging(q().id)}>
            Change
          </button>
          {" · "}
          <button type="button" class="link" onClick={() => send({ type: "queue_cancel", id: q().id })}>
            Remove
          </button>
        </span>
        <Show when={failed()?.id === q().id}>
          <span class="tag q-error" role="alert">{failed()!.why}</span>
        </Show>
      </Show>
    </div>
  );
}

/** The queue, over the box. */
export function QueueBar() {
  let list: HTMLOListElement | undefined;
  // Rows are kept by their numbers: one changed or moved is not drawn anew.
  const ids = createMemo(() => rows().map((r) => r.id), undefined, { equals: (a, b) => a.length === b.length && a.every((n, i) => n === b[i]) });
  const byId = createMemo(() => new Map(rows().map((r) => [r.id, r])));
  // A row moved is taken out and put in again by the page, and loses the keyboard; one removed takes it along: the
  // button pressed has it again, or the one of the row that came in its place, or the box.
  let after: { id: number; what: string; at: number } | undefined;
  createEffect(() => {
    const now = ids();
    const go = after;
    if (!go) return;
    after = undefined;
    queueMicrotask(() => {
      const id = now.includes(go.id) ? go.id : now[Math.min(go.at, now.length - 1)];
      const row = list?.querySelector(`[data-waits="${id}"]`);
      const button = row?.querySelector<HTMLButtonElement>(`[data-do="${go.what}"]`);
      const to = button && !button.disabled ? button : row?.querySelector<HTMLButtonElement>("button:not(:disabled)");
      (to ?? document.querySelector<HTMLElement>(".box textarea"))?.focus();
    });
  });
  const ask = (m: Record<string, unknown>, id: number, what: string) => {
    after = { id, what, at: ids().indexOf(id) };
    setFailed(undefined);
    send(m);
  };
  const move = (id: number, up: boolean) => {
    const to = moveOf(rows(), id, up);
    if (to) ask({ type: "queue_move", ...to }, id, up ? "up" : "down");
  };
  return (
    <Show when={rows().length}>
      <section class="bar q" aria-label="Queue">
        <div class="bar-line static">
          <button type="button" class="q-name" aria-expanded={!folded()} title={RUNS_WITH} onClick={() => setFolded(!folded())}>
            <span class="chevron"><Glyph c={folded() ? "▸" : "▾"} /></span>
            <strong>{QUEUE}</strong>
            <span class="muted"> · {rows().length} message{rows().length === 1 ? "" : "s"}</span>
          </button>
          <span class="grow" />
          <button
            type="button"
            class="small"
            classList={{ primary: stands().held }}
            title={stands().held ? "The queue goes on" : "Nothing of the queue starts until you continue it"}
            onClick={() => send({ type: stands().held ? "queue_continue" : "queue_hold" })}
          >
            {stands().held ? "Continue" : "Hold"}
          </button>
          <button type="button" class="small" onClick={() => send({ type: "queue_clear", only: "after" })}>
            Clear all
          </button>
        </div>
        <p class="q-says muted" role="status">{stands().says}</p>
        <Show when={!folded()}>
          <ol class="q-list" ref={list}>
            <For each={ids()}>
              {(id, i) => {
                // As it is now; as it was last while its row goes.
                const r = createMemo<Row>((was) => byId().get(id) ?? was, byId().get(id)!);
                const tool = (what: string, sign: string, name: string, run: () => void, off = () => false) => (
                  <button type="button" class="quiet q-tool" data-do={what} disabled={off()} title={name} aria-label={`${name}: ${r().text}`} onClick={run}>
                    <Glyph c={sign} />
                  </button>
                );
                return (
                  <li data-waits={id}>
                    <span class="q-place muted" aria-hidden="true">{i() + 1}</span>
                    <Show
                      when={changing() === id}
                      fallback={
                        <>
                          <span class="q-text" dir="auto" title={r().text}>{r().text}</span>
                          <Show when={notesOf(r())}>{(n) => <span class="q-notes muted" classList={{ gone: r().filesGone }} title={n()}>{n()}</span>}</Show>
                          <span class="q-tools">
                            {tool("up", "↑", "Move up", () => move(id, true), () => i() === 0)}
                            {tool("down", "↓", "Move down", () => move(id, false), () => i() === rows().length - 1)}
                            <button type="button" class="quiet q-tool" data-do="now" title={session.running ? "Send into this run now" : "Run this one now"} aria-label={`${session.running ? "Send into this run now" : "Run this one now"}: ${r().text}`} onClick={() => ask({ type: "queue_now", id }, id, "now")}>
                              <Glyph c="▷" />
                            </button>
                            {tool("change", "✎", "Change", () => setChanging(id))}
                            {tool("remove", "✕", "Remove", () => ask({ type: "queue_cancel", id }, id, "remove"))}
                          </span>
                        </>
                      }
                    >
                      <Changing id={id} text={r().text} />
                    </Show>
                    <Show when={failed()?.id === id}>
                      <span class="q-error" role="alert">{failed()!.why}</span>
                    </Show>
                  </li>
                );
              }}
            </For>
          </ol>
        </Show>
      </section>
    </Show>
  );
}
