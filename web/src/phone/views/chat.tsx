// One chat, or one run that is followed: its head with how it stands, the thread, and the box under it.
import { For, type JSX, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { produce, unwrap } from "solid-js/store";
import { Codicon } from "../../icon";
import { Prose } from "../../markdown-view";
import { QuestionItem } from "../../question-view";
import { duration } from "../../answer";
import { type Tool, liveLine, pinned, stateOf, summary } from "../../calls";
import { follows } from "../../follow";
import { type Item, items, session, setItems } from "../../stream";
import { lastOfTurn } from "../../thread";
import { app, earlier, goFace, goInstead, goTo, loadEarlier, open, openQuestion, openRow, readOtherWay, screen } from "../phone";
import { has, pcName, serves } from "../may";
import { stepOf } from "../steps";
import { clock, moment } from "../when";
import { BoxView } from "./box";
import { ChatHead, asksBeside, second } from "./chat-head";
import { Counts, Nothing, Waits, minute } from "./parts";
import { way } from "../way";

export function Chat() {
  const past = () => screen().at === "chat" && "before" in screen();
  return (
    <Show when={open()}>
      <ChatHead on="chat" />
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
            <Asks title="A question waits for you" open={() => openQuestion(o().row, openRow()!.ask)}><p dir={way(openRow()!.now)}>{openRow()!.now}</p></Asks>
          </Show>
          <Show when={session.running && o().lost === undefined && !speaks()}>
            <div class="working" role="status"><span class="spinner" aria-hidden="true" /> Working</div>
          </Show>
          <Show when={!session.running && files()?.count && serves(app, "changes") && o().how === "followed" && o().way === "computer"}>
            <button type="button" class="ph-link-row card" onClick={() => goFace("changes")}>
              <Codicon name="diff-multiple" />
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
      <Match when={x("notice")}>{(n) => <div class="notice" dir={way(n().text)}>{n().text}</div>}</Match>
      <Match when={x("error")}>{(e) => <div class="error" dir={way(e().text)}>{e().text}</div>}</Match>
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
      <div dir={way(shown())}>{shown()}</div>
      <Show when={long()}>
        <button type="button" class="link" onClick={() => setWhole(!whole())}>{whole() ? "Show less" : "Show all"}</button>
      </Show>
      <Show when={props.files}><span class="tag">{props.files === 1 ? "With 1 file" : `With ${props.files} files`}</span></Show>
    </div>
  );
}

/** One call. What it wrote is under it, a press away; of one that failed it is there at once, in an opened step. */
function Call(props: { tool: Tool; open: boolean }) {
  const step = createMemo(() => stepOf(props.tool, session.running));
  const changed = () => (props.tool.change ? [{ ...props.tool.change, from: undefined }] : (props.tool.several?.files ?? []));
  const leads = () => serves(app, "changes") && open()?.way === "computer";
  const see = (path: string) => goTo({ at: "change", row: open()!.row, path });
  const wrote = () => !!props.tool.text && !changed().length;
  const [asked, setAsked] = createSignal<boolean>();
  const shown = () => wrote() && (asked() ?? (props.open && step().state === "failed"));
  const words = () => (
    <>
      <Show when={step().state === "running"} fallback={<Codicon name={step().sign} />}><span class="spinner" aria-hidden="true" /></Show>
      <span class="ph-step-words" dir="auto">{step().before}<Show when={step().about}> <code class="inline">{step().about}</code></Show><Show when={step().after}> <span>{step().after}</span></Show></span>
    </>
  );
  return (
    <li class="ph-call" data-state={step().state}>
      <Switch fallback={<div class="ph-step">{words()}</div>}>
        <Match when={props.tool.change}>
          {(f) => <button type="button" class="ph-step" disabled={!leads()} onClick={() => see(f().path)}>{words()}<Counts of={f()} /><Show when={leads()}><Codicon name="chevron-right" /></Show></button>}
        </Match>
        <Match when={wrote()}>
          <button type="button" class="ph-step" aria-expanded={shown()} onClick={() => setAsked(!shown())}>{words()}<Codicon name={shown() ? "chevron-down" : "chevron-right"} /></button>
        </Match>
      </Switch>
      <Show when={props.open && !props.tool.change}>
        <For each={changed()}>
          {(f) => (
            <button type="button" class="ph-step" disabled={!leads()} onClick={() => see(f.path)}>
              <span class="ph-step-words"><code class="inline">{f.path}</code></span>
              <Counts of={f} /><Show when={leads()}><Codicon name="chevron-right" /></Show>
            </button>
          )}
        </For>
      </Show>
      <Show when={shown()}><pre class="result" dir="auto">{props.tool.text}{props.tool.cut ? "\n…" : ""}</pre></Show>
      <Show when={props.open && props.tool.by}><div class="ph-by">Decided by: {props.tool.by}</div></Show>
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
          <Codicon name={unfolded() ? "chevron-down" : "chevron-right"} />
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

/** The card of a question. It is only said here: its whole words and the two answers are on the app's own sheet. */
function Asks(props: { title: string; open?: () => void; children?: JSX.Element; why?: string }) {
  return (
    <div class="card ask ph-ask" role="group" aria-label="A question waits for you">
      <strong class="ask-title"><Codicon name="question" /> <span dir={way(props.title)}>{props.title}</span></strong>
      {props.children}
      <Show when={props.open} fallback={<p class="muted">{props.why}</p>}>
        {(open) => (
          <>
            <button type="button" class="primary ph-wide" onClick={() => open()()}>Open the question</button>
            <p class="muted ph-small">You allow or deny it on the next screen.</p>
          </>
        )}
      </Show>
    </div>
  );
}

/** A call that waits for a yes. */
function Ask(props: { item: Extract<Item, { kind: "ask" }> }) {
  const a = () => props.item;
  const may = () => has(app, "answer") && serves(app, "answer");
  return (
    <Show when={a().answer} fallback={
      <Asks
        title={a().title || "May this be done?"}
        open={may() ? () => openQuestion(open()!.row, a().id) : undefined}
        why={app.computer.away ? `${first(pcName(app))} is away: it cannot be answered now.` : `It can be answered on ${pcName(app)}.`}
      >
        <Show when={a().subject}><code class="ask-subject">{a().subject}</code></Show>
      </Asks>
    }>
      {(answer) => (
        <Show when={ANSWERS[answer()]}>
          {(said) => (
            <div class="answered ph-answered">
              <Codicon name="info" />
              <span class="said">{said()}</span>
              <code class="subject">{a().subject || a().title}</code>
            </div>
          )}
        </Show>
      )}
    </Show>
  );
}
