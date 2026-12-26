// What several of the app's screens are made of: their heads, a row of the list, and lists that draw only what is near.
import { For, Index, type JSX, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Codicon } from "../../icon";
import { costWords } from "../../answer";
import { app, goBack, goTo, list, openQuestion, refresh } from "../phone";
import { type Row, firstWords, folderName, kindWords, openWords, screenOfRow, stateWords } from "../rows";
import { clock, lasts } from "../when";
import { has, serves } from "../may";

/** The time, told anew twice a minute: for "12 min". */
export const [minute, setMinute] = createSignal(Date.now());
setInterval(() => setMinute(Date.now()), 30_000);

export function IconButton(props: { icon: string; label: string; onClick: () => void; class?: string; disabled?: boolean }) {
  return (
    <button type="button" class={`ph-icon ${props.class ?? ""}`} aria-label={props.label} disabled={props.disabled} onClick={props.onClick}>
      <Codicon name={props.icon} />
    </button>
  );
}

/** The head of one of the bar's screens. */
export function Head(props: { title: string; children?: JSX.Element }) {
  return (
    <header class="ph-head">
      <h1>{props.title}</h1>
      {props.children}
    </header>
  );
}

/** The head of a screen that was opened from another: the way back, and what it is about. */
export function BackHead(props: { title: string; sub?: JSX.Element; whole?: boolean; onWords?: () => void; children?: JSX.Element }) {
  return (
    <header class="ph-head back">
      <IconButton icon="arrow-left" label="Back" onClick={goBack} />
      <div class="ph-head-words" classList={{ whole: props.whole }} onClick={() => props.onWords?.()}>
        <h1 dir="auto">{props.title}</h1>
        <Show when={props.sub}><div class="ph-head-sub">{props.sub}</div></Show>
      </div>
      {props.children}
    </header>
  );
}

/** How many lines came and went; one that is none is not said. */
export function Counts(props: { of: { added?: number; removed?: number } }) {
  return (
    <span class="ph-counts">
      <Show when={props.of.added}><span class="in">+{props.of.added}</span></Show>
      <Show when={props.of.added && props.of.removed}>{" "}</Show>
      <Show when={props.of.removed}><span class="out">−{props.of.removed}</span></Show>
    </span>
  );
}

const MARKS: Record<Row["state"], string> = { waiting: "question", working: "", failed: "warning", interrupted: "warning", stopped: "circle-slash", done: "check", idle: "comment-discussion" };

/** A row's line under its title: where it is, what it is, and what it does. */
function about(r: Row, cost: boolean): string {
  const state = r.state === "idle" || r.state === "done" ? "" : stateWords(r.state);
  const now = r.state === "working" || r.state === "waiting" ? r.now || state : state;
  return [folderName(r.folder), kindWords(r.kind), openWords(r), now, cost && r.cost ? costWords(r.cost, "$", r.cost_approx) : ""].filter(Boolean).join(" · ");
}

export function RowView(props: { row: Row; time: "lasts" | "clock"; ask?: boolean; cost?: boolean }) {
  const r = () => props.row;
  const time = () => (props.time === "lasts" ? lasts(r().since ?? r().updated, minute()) : clock(r().updated));
  const files = () => (r().files?.count ? r().files : undefined);
  return (
    <div class="ph-row" data-state={r().state}>
      <button type="button" class="ph-row-open" onClick={() => goTo(screenOfRow(r()))}>
        <span class="ph-mark">
          <Show when={MARKS[r().state]} fallback={<span class="spinner" classList={{ still: list.old }} aria-hidden="true" />}>
            {(m) => <Codicon name={r().kind !== "chat" && r().state === "idle" ? "history" : m()} />}
          </Show>
        </span>
        <span class="ph-row-words">
          <span class="ph-row-title" dir="auto">{r().title || "Chat without a title"}</span>
          <span class="ph-row-about">{about(r(), props.cost === true)}</span>
          <Show when={r().first && r().state !== "working" && r().state !== "waiting"}>
            <span class="ph-row-first" dir="auto">{firstWords(r().first!)}</span>
          </Show>
          <Show when={files()}>
            {(f) => <span class="ph-row-about">{f().count === 1 ? "1 file" : `${f().count} files`} <Counts of={f()} /></span>}
          </Show>
        </span>
        <span class="ph-row-time">{time()}</span>
      </button>
      <Show when={props.ask && r().ask && serves(app, "answer") && has(app, "answer")}>
        <button type="button" class="primary ph-row-ask" onClick={() => openQuestion(r().row, r().ask)}>Open the question</button>
      </Show>
    </div>
  );
}

const CHUNK = 20;

/** A long list: only the pieces near the screen are drawn, the others keep their height. `end` is called when its end
 * comes near. Items are names, so that one that stays is not drawn anew. */
export function Long(props: { of: string[]; row: (name: string) => JSX.Element; tall: number; end?: () => void }) {
  const chunks = createMemo(() => {
    const out: string[][] = [];
    for (let i = 0; i < props.of.length; i += CHUNK) out.push(props.of.slice(i, i + CHUNK));
    return out;
  });
  return (
    <Index each={chunks()}>
      {(chunk, i) => <Piece of={chunk()} at={i} row={props.row} tall={props.tall} near={i === chunks().length - 1 ? props.end : undefined} />}
    </Index>
  );
}

function Piece(props: { of: string[]; at: number; row: (name: string) => JSX.Element; tall: number; near?: () => void }) {
  let box!: HTMLDivElement;
  const [near, setNear] = createSignal(props.at < 2);
  const [height, setHeight] = createSignal<number>();
  onMount(() => {
    const seen = new IntersectionObserver(
      ([e]) => {
        // A screen that is not shown has no size: its list stays as it is.
        if (!e || !box.offsetParent) return;
        if (!e.isIntersecting && near()) setHeight(box.offsetHeight);
        setNear(e.isIntersecting);
      },
      { root: box.closest(".ph-scroll"), rootMargin: "900px 0px" },
    );
    seen.observe(box);
    onCleanup(() => seen.disconnect());
  });
  createEffect(on([near, () => props.of.length], () => near() && props.near?.()));
  return (
    <div ref={box} class="ph-piece" style={near() ? undefined : { height: `${height() ?? props.of.length * props.tall}px` }}>
      <Show when={near()}>
        <For each={props.of}>{(name) => props.row(name)}</For>
      </Show>
    </div>
  );
}

/** A screen's part that scrolls. Pulled down at its beginning, the list is asked for once more. */
export function Scroll(props: { children: JSX.Element; pulls?: boolean; class?: string }) {
  let from: number | undefined;
  const [pull, setPull] = createSignal(0);
  const [asks, setAsks] = createSignal(false);
  let box!: HTMLDivElement;
  const end = () => {
    if (pull() >= FAR && !asks()) {
      setAsks(true);
      const least = new Promise((f) => setTimeout(f, 400));
      void Promise.all([refresh(), least]).then(() => setAsks(false));
    }
    from = undefined;
    setPull(0);
  };
  const FAR = 70;
  return (
    <div
      ref={box}
      class={`ph-scroll ${props.class ?? ""}`}
      onTouchStart={(e) => (from = props.pulls && box.scrollTop <= 0 ? e.touches[0]!.clientY : undefined)}
      onTouchMove={(e) => {
        if (from === undefined) return;
        const by = e.touches[0]!.clientY - from;
        if (box.scrollTop > 0) from = undefined;
        setPull(from === undefined ? 0 : Math.max(0, Math.min(by / 2, FAR + 20)));
      }}
      onTouchEnd={end}
      onTouchCancel={() => ((from = undefined), setPull(0))}
    >
      <Show when={props.pulls && (pull() > 8 || asks())}>
        <div class="ph-pull" style={{ height: `${asks() ? 44 : pull()}px` }} role="status">
          <span class="spinner" classList={{ still: !asks() }} aria-hidden="true" />
          <span>{asks() ? "Asking again" : pull() >= FAR ? "Let go to ask again" : "Pull to ask again"}</span>
        </div>
      </Show>
      {props.children}
    </div>
  );
}

/** What a screen says that has nothing to show. */
export function Nothing(props: { title: string; children?: JSX.Element }) {
  return (
    <div class="ph-nothing">
      <h2>{props.title}</h2>
      <Show when={props.children}><p>{props.children}</p></Show>
    </div>
  );
}

export function Waits(props: { words: string }) {
  // A short wait is not worth a word: the line would only flash.
  const [late, setLate] = createSignal(false);
  const t = setTimeout(() => setLate(true), 350);
  onCleanup(() => clearTimeout(t));
  return <Show when={late()}><p class="ph-waits" role="status"><span class="spinner" aria-hidden="true" /> {props.words}</p></Show>;
}
