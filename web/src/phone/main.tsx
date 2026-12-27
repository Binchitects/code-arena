// The Android app's screens. Its own way in, apart from src/main.tsx, so that nothing of the browser's page (Monaco, the
// terminal, the panels) is in the app. `phone.ts` holds what is known, `views/` draws it, and nothing is kept in the
// browser's own storage: it is off in the app.
import { For, type JSX, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { render } from "solid-js/web";
import { Codicon } from "../icon";
import { tokens } from "../answer";
import { session } from "../stream";
import { app, goTab, keepDrafts, list, note, notes, open, openShell, opened, screen, start, there, unnote } from "./phone";
import type { Tab } from "./nav";
import { groups } from "./rows";
import { TAB } from "./signs";
import { cellOf, countsOf, insteadArena } from "./status";
import { About, Task } from "./views/about";
import { Change, Changes } from "./views/changes";
import { Chat } from "./views/chat";
import { History } from "./views/history";
import { Folders, Models, New } from "./views/new";
import { Mark, Trouble, Waits, minute } from "./views/parts";
import { Log, Schedules } from "./views/schedules";
import { Search } from "./views/search";
import { Work } from "./views/work";
import "../style.css";
import "./phone.css";
import { way } from "./way";

/** The keyboard is up: what frames the words gives way to them. A web view says it by its height alone: it is little, or
 * less than it was at this width, while somewhere is written. A press beside the words takes the focus from them before
 * it is a press: what stands under the finger may not move by that, so the frame comes back a moment later. */
let [width, tallest, later] = [0, 0, 0];
function keys(e?: Event): void {
  clearTimeout(later);
  const writes = document.activeElement?.matches("textarea, input:not([type=checkbox], [type=radio])") === true;
  if (!writes && e?.type.startsWith("focus")) return void (later = window.setTimeout(keys, 300));
  if (innerWidth !== width) [width, tallest] = [innerWidth, 0];
  tallest = Math.max(tallest, innerHeight);
  document.documentElement.toggleAttribute("data-keys", writes && (innerHeight < tallest - 120 || innerHeight <= 460));
}
for (const e of ["resize", "focusin", "focusout"]) addEventListener(e, keys);
keys();

const nav = start(history, location.hash);
addEventListener("popstate", () => nav.moved(location.hash));
// The app goes behind, and may be ended there with no other word.
document.addEventListener("visibilitychange", () => document.hidden && keepDrafts());

/** A screen that stays as it is while another is before it: its place in a long list, what was opened in it. */
function Keep(props: { when: boolean; children: JSX.Element }) {
  const [was, setWas] = createSignal(false);
  let place: [Element, number] | undefined;
  const is = () => {
    if (props.when) {
      setWas(true);
      queueMicrotask(() => place && (place[0].scrollTop = place[1]));
    }
    return props.when;
  };
  return (
    <Show when={is() || was()}>
      <main class="ph-screen" hidden={!props.when} on:scroll={{
        capture: true, passive: true,
        handleEvent: (e: Event) => {
          const at = e.target as Element;
          if (props.when && at.classList?.contains("ph-scroll")) place = [at, at.scrollTop];
        },
      }}>
        {props.children}
      </main>
    </Show>
  );
}

const TABS: [Tab, string][] = [["work", "Work"], ["history", "History"], ["new", "New"]];

function Bar() {
  const waits = createMemo(() => (list.old || app.computer.away ? 0 : groups(list.rows, minute()).needs.length));
  return (
    <nav class="ph-bar" role="tablist" aria-label="Screens">
      <For each={TABS}>
        {([at, name]) => (
          <button type="button" role="tab" aria-selected={screen().at === at} onClick={() => goTab(at)}>
            <span class="ph-bar-icon"><Codicon name={TAB[at]} /><Show when={at === "work" && waits()}><span class="ph-badge" aria-hidden="true">{waits()}</span></Show></span>
            <span>{name}</span>
            <Show when={at === "work" && waits()}><span class="sr">, {waits()} need you</span></Show>
          </button>
        )}
      </For>
    </nav>
  );
}

/** The screens whose status bar is the open chat's. */
const OF_A_CHAT: readonly string[] = ["chat", "changes", "change", "about"];

/** The window's status bar: whom the phone is with, and what was told of the work or of the open chat. What does not
 * fit is left out from its end, whole; the first cell stays. */
function Status() {
  const cell = createMemo(() => cellOf(app));
  const counts = createMemo(() => countsOf(app, list));
  const chat = () => OF_A_CHAT.includes(screen().at) && open();
  // As long as it is the window of the model named beside it: a chat Arena answers has a model of its own.
  const room = () => (session.context?.size && open()?.way !== "arena" ? `${tokens(session.context.used)} of ${tokens(session.context.size)}` : "");
  return (
    <div class="ph-status" classList={{ away: cell().away }}>
      <div class="ph-cell" role="status"><Codicon name={cell().sign} /> <span class="ph-cut">{cell().words}</span></div>
      <div class="ph-status-more">
        <Show when={chat()} fallback={
          <>
            <Show when={insteadArena(app)}><span><Codicon name="cloud" /> Arena</span></Show>
            <Show when={counts().running}>{(n) => <span><Codicon name="sync" /> {n()} running</span>}</Show>
            <Show when={counts().waits}>{(n) => <span><Codicon name="question" /> {n() === 1 ? "1 waits" : `${n()} wait`}</span>}</Show>
            <Show when={app.version}><span class="far">{app.version}</span></Show>
          </>
        }>
          {(o) => (
            <>
              <Show when={o().way === "arena" && app.computer.known}><span><Codicon name="cloud" /> Arena</span></Show>
              <Show when={session.branch}><span><Codicon name="source-control" /> <span class="ph-cut">{session.branch}</span></span></Show>
              <Show when={room()}><span class="far">{room()}</span></Show>
            </>
          )}
        </Show>
      </div>
    </div>
  );
}

/** Sentences that belong to nothing on the screen. */
function Notes() {
  return (
    <div class="ph-notes" classList={{ up: ["chat", "new"].includes(screen().at) }} role="status" aria-live="polite">
      <For each={notes()}>{(n) => <button type="button" onClick={() => unnote(n.id)}><span dir={way(n.text)}>{n.text}</span><Codicon name="close" /></button>}</For>
    </div>
  );
}

/** Where a link of a chat's leads. Nothing of a chat's text opens anything in the app: its address is shown whole. */
function Link() {
  const [to, setTo] = createSignal<string>();
  const press = (e: MouseEvent) => {
    const a = (e.target as Element).closest?.("a[href]");
    if (!a) return;
    e.preventDefault();
    setTo((a as HTMLAnchorElement).href);
  };
  onMount(() => document.addEventListener("click", press));
  onCleanup(() => document.removeEventListener("click", press));
  createEffect(on(screen, () => setTo(undefined), { defer: true }));
  let words!: HTMLSpanElement;
  const copy = () => {
    getSelection()?.selectAllChildren(words);
    if (document.execCommand("copy")) {
      getSelection()?.removeAllRanges();
      setTo(undefined);
      note("The address is copied. Paste it into your browser.");
    }
  };
  return (
    <Show when={to()}>
      <div class="ph-scrim" onClick={(e) => e.target === e.currentTarget && setTo(undefined)}>
        <div class="ph-leads" role="dialog" aria-modal="true" aria-label="Where this link leads">
          <p>This link leads to</p>
          <span ref={words} class="path">{to()}</span>
          <div class="ph-two"><button type="button" onClick={() => setTo(undefined)}>Close</button><button type="button" class="primary" onClick={copy}>Copy the address</button></div>
        </div>
      </div>
    </Show>
  );
}

/** Nothing is set up yet: what this app is for, and the two ways to begin. */
function First() {
  return (
    <main class="ph-screen ph-first">
      <div class="ph-scroll ph-bare">
        <div class="ph-empty">
          <Mark />
          <h1>Code Arena</h1>
          <p>See what your coding agent does on your computer, answer its questions and give it work, from here.</p>
          <button type="button" class="primary" onClick={() => openShell("pair")}>Connect a computer</button>
          <p class="ph-small">Both in the same network.</p>
          <button type="button" onClick={() => openShell("arena")}>Sign in to Arena</button>
          <p class="ph-small">Your chats, also while the computer is off.</p>
        </div>
        <div class="ph-center"><button type="button" class="link" onClick={() => openShell("settings")}>Settings</button><button type="button" class="link" onClick={() => openShell("about")}>About this app</button></div>
      </div>
    </main>
  );
}

/** Whoever does not see the screen is told which one came: its name has the focus, unless something in it has already. */
function tellScreen(): void {
  setTimeout(() => {
    const now = document.querySelector(".ph-screen:not([hidden])");
    if (!now || now.contains(document.activeElement)) return;
    const name = now.querySelector("h1");
    name?.setAttribute("tabindex", "-1");
    name?.focus({ preventScroll: true });
  });
}

function Phone() {
  const at = () => screen().at;
  const nobody = () => !app.computer.known && !app.arena.known;
  const tabs = () => TABS.some(([t]) => t === at());
  createEffect(on(screen, tellScreen, { defer: true }));
  return (
    <div class="ph">
      <Switch>
        <Match when={!there()}><main class="ph-screen ph-first"><Waits words="Starting" /></main></Match>
        <Match when={nobody()}><Trouble /><First /></Match>
        <Match when={true}>
          <div class="ph-screens">
            <Keep when={at() === "work"}><Work /></Keep>
            <Keep when={at() === "history"}><History /></Keep>
            <Keep when={at() === "new"}><New /></Keep>
            <Keep when={at() === "search"}><Search /></Keep>
            <Show when={open() && opened()} keyed>
              {(_row) => (
                <>
                  <Keep when={at() === "chat"}><Chat /></Keep>
                  <Keep when={at() === "changes"}><Changes /></Keep>
                </>
              )}
            </Show>
            <Show when={at() === "change"}><main class="ph-screen"><Change /></main></Show>
            <Show when={at() === "about"}><main class="ph-screen"><About /></main></Show>
            <Show when={at() === "task"}><main class="ph-screen"><Task /></main></Show>
            <Show when={at() === "schedules"}><main class="ph-screen"><Schedules /></main></Show>
            <Show when={at() === "log"}><main class="ph-screen"><Log /></main></Show>
            <Show when={at() === "folders"}><main class="ph-screen"><Folders /></main></Show>
            <Show when={at() === "models"}><main class="ph-screen"><Models /></main></Show>
            <Notes />
          </div>
          <Show when={tabs()}><Bar /></Show>
          <Status />
        </Match>
      </Switch>
      <Show when={!there() || nobody()}><Notes /></Show>
      <Link />
    </div>
  );
}

render(() => <Phone />, document.getElementById("root")!);
