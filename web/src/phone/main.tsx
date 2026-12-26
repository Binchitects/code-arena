// The Android app's screens. Its own way in, apart from src/main.tsx, so that nothing of the browser's page (Monaco, the
// terminal, the panels) is in the app. `phone.ts` holds what is known, `views/` draws it, and nothing is kept in the
// browser's own storage: it is off in the app.
import { For, type JSX, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { render } from "solid-js/web";
import { Codicon } from "../icon";
import { UNTOLD, cssVars } from "../themes";
import { NOTHING_ASKED } from "../window-colors";
import { app, goTab, keepDrafts, list, note, notes, open, openShell, opened, refresh, screen, start, there, unnote } from "./phone";
import type { Tab } from "./nav";
import { topWays } from "./may";
import { groups } from "./rows";
import { About, Task } from "./views/about";
import { Change, Changes } from "./views/changes";
import { Chat } from "./views/chat";
import { History } from "./views/history";
import { Folders, Models, New } from "./views/new";
import { Waits, minute } from "./views/parts";
import { Log, Schedules } from "./views/schedules";
import { Search } from "./views/search";
import { Work } from "./views/work";
import "../style.css";
import "./phone.css";

const root = document.documentElement;
root.dataset.host = "phone";

// The two looks of the window, by the phone's own: dark or light, and stronger where it asks for that.
const [dark, contrast] = [matchMedia("(prefers-color-scheme: dark)"), matchMedia("(prefers-contrast: more)")];
function wear(): void {
  const theme = dark.matches ? UNTOLD.dark : UNTOLD.light;
  for (const [k, v] of Object.entries(cssVars(theme, { ...NOTHING_ASKED, contrast: contrast.matches }))) root.style.setProperty(k, v);
  // Green and amber words on white: darker than the window's, which a phone in the sun would lose.
  if (theme.type === "light") for (const k of ["--ok", "--warning"]) root.style.setProperty(k, `color-mix(in srgb, ${root.style.getPropertyValue(k)} 78%, black)`);
  root.style.colorScheme = theme.type;
  root.dataset.themeKind = theme.type;
}
dark.addEventListener("change", wear);
contrast.addEventListener("change", wear);
wear();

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

const TABS: [Tab, string, string][] = [["work", "Work", "checklist"], ["history", "History", "history"], ["new", "New", "add"]];

function Bar() {
  const waits = createMemo(() => (list.old ? 0 : groups(list.rows, minute()).needs.length));
  return (
    <nav class="ph-bar" aria-label="Screens">
      <For each={TABS}>
        {([at, name, icon]) => (
          <button type="button" aria-current={screen().at === at ? "page" : undefined} onClick={() => goTab(at)}>
            <span class="ph-bar-icon"><Codicon name={icon} /><Show when={at === "work" && waits()}><span class="ph-badge">{waits()}<span class="sr"> need you</span></span></Show></span>
            {name}
          </button>
        )}
      </For>
    </nav>
  );
}

/** The line at the top: there only while something is wrong, and as the engine says it. */
function Top() {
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

/** Sentences that belong to nothing on the screen. */
function Notes() {
  return (
    <div class="ph-notes" classList={{ up: screen().at === "chat" }} role="status" aria-live="polite">
      <For each={notes()}>{(n) => <button type="button" onClick={() => unnote(n.id)}><span dir="auto">{n.text}</span><Codicon name="close" /></button>}</For>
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
      <div class="ph-leads" role="dialog" aria-label="Where this link leads">
        <p class="muted ph-small">This link leads to</p>
        <span ref={words} class="path">{to()}</span>
        <div class="buttons"><button type="button" class="primary" onClick={copy}>Copy the address</button><button type="button" onClick={() => setTo(undefined)}>Close</button></div>
      </div>
    </Show>
  );
}

/** Nothing is set up yet: what this app is for, and the two ways to begin. */
function First() {
  return (
    <main class="ph-screen ph-first">
      <div class="ph-scroll">
        <h1>Code Arena</h1>
        <p>See what your coding agent does on your computer, answer its questions and give it work, from here.</p>
        <section class="card">
          <h2>With your computer</h2>
          <ol>
            <li>Open Code Arena on the computer.</li>
            <li>Go to Settings, then Phones, and press Add a Phone. It shows a code of black and white squares.</li>
            <li>Press the button below, and point this phone at the squares.</li>
          </ol>
          <button type="button" class="primary ph-wide" onClick={() => openShell("pair")}>Connect a computer</button>
        </section>
        <section class="card">
          <h2>Or with Arena alone</h2>
          <p>Your chats are there though the computer is off, and you can go on with them.</p>
          <button type="button" class="ph-wide" onClick={() => openShell("arena")}>Sign in to Arena</button>
        </section>
        <div class="ph-center"><button type="button" class="link" onClick={() => openShell("settings")}>Settings</button><button type="button" class="link" onClick={() => openShell("about")}>About this app</button></div>
      </div>
    </main>
  );
}

function Phone() {
  const at = () => screen().at;
  const nobody = () => !app.computer.known && !app.arena.known;
  const tabs = () => TABS.some(([t]) => t === at());
  return (
    <div class="ph">
      <Switch>
        <Match when={!there()}><main class="ph-screen ph-first"><Waits words="Starting" /></main></Match>
        <Match when={nobody()}><Top /><First /></Match>
        <Match when={true}>
          <Top />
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
          </div>
          <Show when={tabs()}><Bar /></Show>
        </Match>
      </Switch>
      <Notes />
      <Link />
    </div>
  );
}

render(() => <Phone />, document.getElementById("root")!);
