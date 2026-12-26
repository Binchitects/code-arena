// One chat, or one run that is followed: its head with how it stands, the thread, and the box under it.
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { produce, unwrap } from "solid-js/store";
import { Codicon } from "../../icon";
import { Glyph } from "../../glyph";
import { Prose } from "../../markdown-view";
import { QuestionItem } from "../../question-view";
import { duration, runningWords } from "../../answer";
import { type Tool, lineOf, liveLine, pinned, stateOf, summary } from "../../calls";
import { follows } from "../../follow";
import { type Item, items, session, setItems } from "../../stream";
import { lastOfTurn } from "../../thread";
import { app, beside, earlier, goInstead, goTo, loadEarlier, open, openQuestion, openRow, readOtherWay, screen } from "../phone";
import { has, pcName, serves, stateLine } from "../may";
import { folderName } from "../rows";
import { clock, moment } from "../when";
import { BoxView } from "./box";
import { BackHead, Counts, Nothing, Waits, minute } from "./parts";

/** Seconds, while something on the screen counts them. */
const [second, setSecond] = createSignal(Date.now());

/** The list hears of a new name first. One that has none yet goes by its first words, as it will. */
export const title = () => {
  const first = items.find((x) => x.kind === "user" && !x.note);
  return openRow()?.title || open()?.title || (!earlier.before && first?.kind === "user" && first.text.trim().split("\n", 1)[0]!.slice(0, 80)) || beside.agents.at(-1)?.title || "Chat";
};

/** A question that the thread has no card of: a sub-agent's, a job's. */
const asksBeside = () => {
  const r = openRow();
  return r?.state === "waiting" && !!r.ask && open()?.lost === undefined && serves(app, "answer") && !items.some((x) => (x.kind === "ask" && (!x.answer || (x.id as unknown) === r.ask)) || (x.kind === "question" && !x.closed));
};

export function Chat() {
  const waits = () => asksBeside() || items.some((x) => (x.kind === "ask" && !x.answer) || (x.kind === "question" && !x.closed));
  createEffect(() => {
    if (!session.running) return;
    setSecond(Date.now());
    const t = setInterval(() => setSecond(Date.now()), 1000);
    onCleanup(() => clearInterval(t));
  });
  const state = () => stateLine(openRow(), open()!, { running: session.running, words: session.startedAt === undefined ? "" : runningWords(session.startedAt, second()), waits: waits() });
  const where = () => folderName(open()?.folder ?? openRow()?.folder);
  const past = () => screen().at === "chat" && "before" in screen();
  return (
    <Show when={open()}>
      <BackHead title={title()} onWords={() => goTo({ at: "about", row: open()!.row })} sub={<><span dir="auto">{where()}</span><Show when={state()}><span class="ph-dot">·</span><span classList={{ "ph-live": session.running && !open()!.lost, "ph-asks": waits() }} role="status">{state()}</span></Show></>}>
        <button type="button" class="ph-icon" aria-label="About this chat" onClick={() => goTo({ at: "about", row: open()!.row })}>
          <Codicon name="info" />
        </button>
      </BackHead>
      <Thread />
      <Show when={!past()} fallback={
        <div class="ph-box plain">
          <button type="button" onClick={() => goInstead({ at: "chat", row: open()!.row })}>Go to the end of this chat</button>
        </div>
      }>
        <BoxView />
      </Show>
    </Show>
  );
}

// ---- the thread ----

function Thread() {
  let box!: HTMLDivElement;
  let inner!: HTMLDivElement;
  let [follow, put] = [true, 0];
  // A finger is on the thread, or moved it since it was last at its end: then only where it stands counts. What comes
  // near the screen gets its height then, and that must not pass for words that came.
  let [down, moved] = [false, false];
  const [below, setBelow] = createSignal(false);
  /** How far down the thread goes. What waits, unfolded under it, moves its end as words that come do. */
  const reach = () => box.scrollHeight - box.clientHeight;
  const ends = () => {
    box.scrollTop = put = reach();
  };
  const toEnd = () => {
    follow = true;
    moved = false;
    setBelow(false);
    ends();
  };
  // A hit of the search is read from where it stands: at the end of its page.
  const grew = () => {
    if (!box.offsetParent) return;
    if (follow) {
      ends();
    }
  };
  onMount(() => {
    const size = new ResizeObserver(grew);
    size.observe(inner);
    size.observe(box);
    onCleanup(() => size.disconnect());
  });
  /** What stands last, and how much of it: other words under what is read, not older ones above it. */
  const last = createMemo(
    () => {
      const x = items[items.length - 1];
      return [x && unwrap(x), x && "text" in x ? x.text.length : 0, x?.kind === "assistant" ? x.tools.length : 0] as const;
    },
    undefined,
    { equals: (a, b) => a.every((x, i) => x === b[i]) },
  );
  createEffect(on(last, () => queueMicrotask(() => !follow && setBelow(true)), { defer: true }));

  /** Older messages put above leave what is read where it is. */
  let held: { at: Element; y: number } | undefined;
  function older() {
    if (!earlier.before || earlier.loading) return;
    const y = box.getBoundingClientRect().top;
    const at = [...inner.querySelectorAll(":scope > .ph-item")].find((e) => e.getBoundingClientRect().bottom > y);
    held = at && { at, y: at.getBoundingClientRect().top };
    loadEarlier();
  }
  createEffect(
    on(() => earlier.loading, (loading, was) => {
      if (loading || !was || !held) return;
      const { at, y } = held;
      held = undefined;
      const back = () => at.isConnected && (box.scrollTop += at.getBoundingClientRect().top - y);
      back();
      requestAnimationFrame(back);
    }),
  );

  const o = () => open()!;
  const files = () => openRow()?.files;
  return (
    <div class="ph-thread-wrap">
      <div
        ref={box}
        class="ph-scroll ph-thread"
        onTouchStart={() => (down = true)}
        onTouchMove={() => (moved = true)}
        onTouchEnd={() => (down = false)}
        onTouchCancel={() => (down = false)}
        onWheel={() => (moved = true)}
        onScroll={() => {
          if (!box.offsetParent) return;
          follow = follows(follow && !moved, reach() - box.scrollTop, put, reach());
          if (follow && !down) moved = false;
          if (follow) setBelow(false);
          // Read upwards, what was before comes by itself.
          else if (box.scrollTop < 300) older();
        }}
      >
        <div ref={inner} class="ph-thread-in" classList={{ "ph-grey": o().way === "kept" && o().how === "read" }}>
          <Show when={earlier.before}>
            <div class="ph-center"><button type="button" class="quiet" disabled={earlier.loading} onClick={older}>{earlier.loading ? "Looking for earlier messages" : "Earlier messages"}</button></div>
          </Show>
          <Show when={o().how === "read" && o().way === "kept" && o().at}>
            {(at) => <p class="ph-kept">Kept on this phone, from {moment(at(), minute())}</p>}
          </Show>
          <For each={items}>{(item, i) => <div class="ph-item"><One item={item} index={i()} /></div>}</For>
          <Show when={!items.length}>
            <Show when={o().how === "asked"} fallback={<Nothing title={o().error ?? o().why ?? "Nothing was said here yet"} />}>
              <Waits words="Opening the chat" />
            </Show>
          </Show>
          <Show when={o().lost !== undefined}>
            <div class="card">
              <p>{first(pcName(app))} is away since {clock(o().lost!)}. The work goes on there, and what comes of it is shown here when it is back.</p>
              <Show when={openRow()?.way === "arena"}>
                <div class="buttons"><button type="button" onClick={readOtherWay}>Show this chat through Arena</button></div>
              </Show>
            </div>
          </Show>
          <Show when={asksBeside()}>
            <div class="card ask ph-ask" role="group" aria-label="A question waits for you">
              <strong class="ask-title">A question waits for you</strong>
              <p class="muted" dir="auto">{openRow()!.now}</p>
              <div class="buttons"><button type="button" class="primary" onClick={() => openQuestion(o().row, openRow()!.ask)}>Open the question</button></div>
            </div>
          </Show>
          <Show when={session.running && o().lost === undefined && !speaks()}>
            <div class="working" role="status"><span class="spinner" aria-hidden="true" /> Working</div>
          </Show>
          <Show when={!session.running && files()?.count && serves(app, "changes") && o().how === "followed" && o().way === "computer"}>
            <button type="button" class="ph-link-row card" onClick={() => goTo({ at: "changes", row: o().row })}>
              <Codicon name="diff" />
              <span>{files()!.count === 1 ? "1 file changed" : `${files()!.count} files changed`} <Counts of={files()!} /></span>
              <Codicon name="chevron-right" />
            </button>
          </Show>
          <Show when={items.length && o().error && o().how !== "asked"}><p class="notice">{o().error}</p></Show>
        </div>
      </div>
      <Show when={below()}>
        <button type="button" class="ph-below" onClick={toEnd}><Codicon name="chevron-down" /> New below</button>
      </Show>
    </div>
  );
}

const first = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** Whether what runs shows itself already: words that grow, a call, or a question, which words sent since may stand under. */
const speaks = () => items[items.length - 1]?.kind === "assistant" || items.some((x) => (x.kind === "ask" && !x.answer) || (x.kind === "question" && !x.closed));

function One(props: { item: Item; index: number }) {
  const x = <K extends Item["kind"]>(kind: K) => (props.item.kind === kind ? (props.item as Extract<Item, { kind: K }>) : undefined);
  return (
    <Switch>
      <Match when={x("user")}>{(u) => <User text={u().text} note={u().note === true} files={u().attachments?.length ?? 0} />}</Match>
      <Match when={x("assistant")}>{(a) => <Answer item={a()} index={props.index} />}</Match>
      <Match when={x("ask")}>{(a) => <Ask item={a()} />}</Match>
      <Match when={x("question")}>
        {(q) => (
          <div inert={!q().closed && !(app.computer.away !== true && has(app, "answer") && serves(app, "answer"))}>
            <QuestionItem item={q()} takesFocus={() => false} />
          </div>
        )}
      </Match>
      <Match when={x("queued")}>
        {(q) => (
          <div class="user queued" dir="auto">
            {q().text}
            <span class="tag" dir="ltr">{!q().waits ? "Read by this run" : q().later ? "Waits for the end of this turn" : "Waits for the next step"}</span>
          </div>
        )}
      </Match>
      <Match when={x("notice")}>{(n) => <div class="notice" dir="auto">{n().text}</div>}</Match>
      <Match when={x("error")}>{(e) => <div class="error" dir="auto">{e().text}</div>}</Match>
    </Switch>
  );
}

/** How much of the person's own words is shown before they are folded. */
const LONG = 900;

function User(props: { text: string; note: boolean; files: number }) {
  const [whole, setWhole] = createSignal(false);
  const long = () => props.text.length > LONG || props.text.split("\n", 16).length > 15;
  const shown = () => (long() && !whole() ? `${props.text.split("\n").slice(0, 12).join("\n").slice(0, LONG).trimEnd()}…` : props.text);
  return (
    <div class="user" classList={{ note: props.note }}>
      <div dir="auto">{shown()}</div>
      <Show when={long()}>
        <button type="button" class="link" onClick={() => setWhole(!whole())}>{whole() ? "Show less" : "Show all"}</button>
      </Show>
      <Show when={props.files}><span class="tag">{props.files === 1 ? "With 1 file" : `With ${props.files} files`}</span></Show>
    </div>
  );
}

function Call(props: { tool: Tool; open: boolean }) {
  const state = () => stateOf(props.tool, session.running);
  const mark = () => ({ done: "✓", failed: "✗", denied: "⊘", interrupted: "⊘", waiting: "?", running: "" })[state()];
  const changed = () => (props.tool.change ? [{ ...props.tool.change, from: undefined }] : (props.tool.several?.files ?? []));
  return (
    <li class="ph-call" classList={{ failed: state() === "failed" || state() === "denied" }}>
      <div class="ph-call-head">
        <Show when={state() === "running"} fallback={<span class="mark" aria-hidden="true"><Glyph c={mark()} /></span>}>
          <span class="spinner" aria-hidden="true" />
        </Show>
        <span dir="auto">{lineOf(props.tool, session.running)}</span>
      </div>
      <Show when={props.open}>
        <For each={changed()}>
          {(f) => (
            <button type="button" class="ph-file" disabled={!serves(app, "changes") || open()?.way !== "computer"} onClick={() => goTo({ at: "change", row: open()!.row, path: f.path })}>
              <span class="path">{f.path}</span>
              <Counts of={f} />
            </button>
          )}
        </For>
        <Show when={props.tool.text && !changed().length}><pre class="result" dir="auto">{props.tool.text}{props.tool.cut ? "\n…" : ""}</pre></Show>
        <Show when={props.tool.by}><div class="muted ph-small">Decided by: {props.tool.by}</div></Show>
      </Show>
    </li>
  );
}

function Answer(props: { item: Extract<Item, { kind: "assistant" }>; index: number }) {
  // A call that waits for a yes is said by its question's card.
  const line = () => props.item.tools.filter((t) => stateOf(t, session.running) !== "waiting");
  const unfolded = () => props.item.open === true;
  const pins = () => (unfolded() || line().length === 1 ? [] : pinned(line(), session.running).map((i) => line()[i]!));
  const took = () => (lastOfTurn(items, props.index) ? props.item.usage : undefined);
  const id = `calls-${props.index}`;
  return (
    <div class="assistant">
      <Show when={line().length}>
        <button type="button" class="tools-line" aria-expanded={unfolded()} aria-controls={id} onClick={() => setItems(props.index, produce((x) => void (x.kind === "assistant" && (x.open = !unfolded()))))}>
          <span class="chevron"><Glyph c={unfolded() ? "▾" : "▸"} /></span>
          <span class="ph-tools-words">
            <Show when={liveLine(line(), session.running, session.running ? performance.now() + 0 * second() : 0)} fallback={summary(line(), session.running)}>
              {(l) => <span class="live"><span class="spinner" aria-hidden="true" /> <span class="live-words">{l()}</span></span>}
            </Show>
          </span>
        </button>
        <Show when={unfolded()}>
          <ul class="ph-calls" id={id}><For each={line()}>{(t) => <Call tool={t} open />}</For></ul>
        </Show>
        <Show when={pins().length}>
          <ul class="ph-calls" aria-label="What failed"><For each={pins()}>{(t) => <Call tool={t} open={false} />}</For></ul>
        </Show>
      </Show>
      <Show when={props.item.text}><Prose text={props.item.text} /></Show>
      <Show when={took()}>{(u) => <div class="ph-took">{[u().ms ? duration(u().ms!) : "", u().model ?? ""].filter(Boolean).join(" · ")}</div>}</Show>
    </div>
  );
}

/** How a question ended that its call does not say itself: one that was allowed goes on, one that was not says so. */
const ANSWERS: Record<string, string> = { mode: "Settled on the computer", gone: "Not asked any more" };

/** A call that waits for a yes. Here it is only said: its whole words and the two answers are on the app's own sheet. */
function Ask(props: { item: Extract<Item, { kind: "ask" }> }) {
  const a = () => props.item;
  const may = () => has(app, "answer") && serves(app, "answer");
  return (
    <Show when={a().answer} fallback={
      <div class="card ask ph-ask" role="group" aria-label="A question waits for you">
        <strong class="ask-title" dir="auto">{a().title || "May this be done?"}</strong>
        <Show when={a().subject}><code class="ask-subject">{a().subject}</code></Show>
        <Show when={may()} fallback={<p class="muted">{app.computer.away ? `${first(pcName(app))} is away: it cannot be answered now.` : `It can be answered on ${pcName(app)}.`}</p>}>
          <div class="buttons"><button type="button" class="primary" onClick={() => openQuestion(open()!.row, a().id)}>Open the question</button></div>
        </Show>
      </div>
    }>
      {(answer) => (
        <Show when={ANSWERS[answer()]}>
          {(said) => (
            <div class="answered ph-answered">
              <Glyph c="ℹ" />
              <span class="said">{said()}</span>
              <code class="subject">{a().subject || a().title}</code>
            </div>
          )}
        </Show>
      )}
    </Show>
  );
}

/** Sub-agents and jobs that work beside the chat. */
export const runsBeside = () => beside.agents.filter((a) => a.status === "working").length + beside.jobs.filter((j) => j.state === "running" || j.state === "waiting").length;
