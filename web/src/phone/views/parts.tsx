// What several of the app's screens are made of: their heads, a row of the list, and lists that draw only what is near.
import { For, Index, type JSX, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Codicon } from "../../icon";
import { costWords } from "../../answer";
import { send } from "../../stream";
import { app, goBack, goTo, list, openQuestion, openShell, refresh } from "../phone";
import { type Row, firstWords, folderName, openWords, saidOf, screenOfRow, stateWords, whatOf } from "../rows";
import { clock, lasts, lastsLong } from "../when";
import { has, serves, topWays } from "../may";
import { REST, STATE } from "../signs";
import { searchWords } from "../status";
import { way } from "../way";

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

/** The page's mark, as the window's. */
export const Mark = () => <img class="ph-logo" src={`${import.meta.env.BASE_URL}favicon.svg`} alt="" />;

/** A button of 36 in a place of 44: round with its sign, or a capsule with words. Its look is on the inside. */
export function Round(props: { icon?: string; label: string; onClick: () => void; class?: string; disabled?: boolean }) {
  return (
    <button type="button" class={`ph-round ${props.class ?? ""}`} aria-label={props.label} disabled={props.disabled} onClick={props.onClick}>
      <span><Show when={props.icon} fallback={<span class="ph-square" aria-hidden="true" />}>{(i) => <Codicon name={i()} />}</Show></span>
    </button>
  );
}

/** The line that is there only while something is wrong, as the engine says it, under a screen's head. */
export function Trouble() {
  const ways = createMemo(() => topWays(app));
  return (
    <Show when={app.top}>
      <div class="ph-top" role="status">
        <Codicon name="warning" />
        <span>{app.top}</span>
        <span class="ph-top-ways">
          <Show when={ways().signIn}><button type="button" class="link" onClick={() => openShell("arena")}>Sign in</button></Show>
          <Show when={ways().again}><button type="button" class="link" onClick={() => void refresh()}>Try now</button></Show>
        </span>
      </div>
    </Show>
  );
}

/** The title bar of the three screens of the bar below: the mark, the way to the search, the settings. `name` is said
 * to a screen reader; `computers`: with several, the tabs that choose one. */
export function TitleBar(props: { name: string; computers?: boolean }) {
  return (
    <>
      <header class="ph-head">
        <h1 class="sr">{props.name}</h1>
        <Mark />
        <button type="button" class="ph-pill" onClick={() => goTo({ at: "search" })}>
          <span><Codicon name="search" /> <span class="ph-cut">{searchWords(app)}</span></span>
        </button>
        <IconButton icon="settings-gear" label="Settings" onClick={() => openShell("settings")} />
      </header>
      <Show when={props.computers && app.computers.length > 1}>
        <div class="ph-computers" role="tablist" aria-label="Computer">
          <For each={app.computers}>
            {(c) => (
              <button type="button" role="tab" aria-selected={c.shown === true} onClick={() => !c.shown && send({ type: "page_computer", id: c.id })}>
                <Codicon name="vm" /> <span class="ph-cut">{c.name}</span>
              </button>
            )}
          </For>
        </div>
      </Show>
      <Trouble />
    </>
  );
}

/** The head of a screen that was opened from another: the way back, and what it is about. `bare`: what is wrong is
 * said elsewhere. */
export function BackHead(props: { title: string; sub?: JSX.Element; bare?: boolean; children?: JSX.Element }) {
  return (
    <>
      <header class="ph-head back">
        <IconButton icon="arrow-left" label="Back" onClick={goBack} />
        <div class="ph-head-words">
          <h1 dir={way(props.title)}>{props.title}</h1>
          <Show when={props.sub}><div class="ph-head-sub">{props.sub}</div></Show>
        </div>
        {props.children}
      </header>
      <Show when={!props.bare}><Trouble /></Show>
    </>
  );
}

/** The head of a part of a list. `own`: its words are the person's, not the app's. */
export function Section(props: { title: string; count?: JSX.Element; own?: boolean }) {
  return <h2 class="ph-sec" classList={{ own: props.own }} dir={props.own ? way(props.title) : undefined}>{props.title} <Show when={props.count}><span class="ph-count">{props.count}</span></Show></h2>;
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

/** The sign of a row: the ring while it works, a cloud where only Arena has it. */
function Sign(props: { row: Row }) {
  const sign = () => {
    const { state, way, kind } = props.row;
    if (state === "working") return undefined;
    return state !== "idle" ? STATE[state] : kind !== "chat" ? REST.other : way === "arena" ? REST.arena : STATE.idle;
  };
  return (
    <span class="ph-mark">
      <Show when={sign()} fallback={<span class="spinner" classList={{ still: list.old }} aria-hidden="true" />}>{(s) => <Codicon name={s()} />}</Show>
    </span>
  );
}

/** A row's line under its title: where it is, what it is, and what it does. */
function about(r: Row, cost: boolean, now: boolean): string {
  const state = r.state === "idle" || r.state === "done" ? "" : stateWords(r.state);
  const does = r.state === "working" || r.state === "waiting" ? r.now || state : state;
  return [folderName(r.folder), whatOf(r), openWords(r), now ? does : "", cost && r.cost ? costWords(r.cost, "$", r.cost_approx) : ""].filter(Boolean).join(" · ");
}

/** One row of a list. `ask`: one that waits for the person is a card of its own, with the way to its question. */
export function RowView(props: { row: Row; time: "lasts" | "clock"; ask?: boolean; cost?: boolean }) {
  const r = () => props.row;
  const since = () => r().since ?? r().updated;
  const time = () => (props.time === "lasts" ? lasts(since(), minute()) : clock(r().updated));
  const said = () => saidOf(r(), props.time === "lasts" ? lastsLong(since(), minute()) : clock(r().updated));
  const card = () => props.ask === true && r().state === "waiting";
  const first = () => (card() ? (r().now ?? "") : r().first && r().state !== "working" && r().state !== "waiting" ? firstWords(r().first!) : "");
  return (
    <div class="ph-row" classList={{ card: card() }} data-state={r().state}>
      <button type="button" class="ph-row-open" aria-label={said()} onClick={() => goTo(screenOfRow(r()))}>
        <Sign row={r()} />
        <span class="ph-row-title" dir={way(r().title)}>{r().title || "Chat without a title"}</span>
        <span class="ph-row-time">{time()}</span>
        <span class="ph-row-about">{about(r(), props.cost === true, !card())}</span>
        <Show when={r().files?.count}><Counts of={r().files!} /></Show>
        <Show when={first()}><span class="ph-row-first" dir={way(first())}>{first()}</span></Show>
      </button>
      <Show when={card() && r().ask && serves(app, "answer") && has(app, "answer")}>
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
