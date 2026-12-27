// Words looked for in titles, folders and the text of all chats; a hit opens at its message.
import { For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { Codicon } from "../../icon";
import { app, ask, goBack, goTo, screen } from "../phone";
import { pcName } from "../may";
import { folderName } from "../rows";
import { type Found, foundOf, parted } from "../found";
import { moment } from "../when";
import { searchWords } from "../status";
import { IconButton, Nothing, Scroll, Section, Trouble, Waits, minute } from "./parts";
import { way } from "../way";

/** How many chats the hits are in. */
const chats = (hits: Found["hits"]) => {
  const n = new Set(hits.map((h) => h.row)).size;
  return n === 1 ? "1 chat" : `${n} chats`;
};

export function Search() {
  let input!: HTMLInputElement;
  const [words, setWords] = createSignal("");
  const [said, setSaid] = createSignal<Found>();
  const [asks, setAsks] = createSignal(false);
  let turn = 0;
  const find = (words: string, after?: string) => {
    const mine = ++turn;
    setAsks(true);
    void ask({ type: "phone_find", words, ...(after ? { after } : {}) }).then((m) => {
      if (mine !== turn) return;
      setAsks(false);
      setSaid(foundOf(m, words, after ? (said()?.hits ?? []) : []));
    });
  };
  const asked = createMemo(() => words().trim().slice(0, 200));
  createEffect(on(asked, (w) => {
    turn++;
    if (w.length < 2) return void (setSaid(undefined), setAsks(false));
    const t = setTimeout(() => find(w), 350);
    onCleanup(() => clearTimeout(t));
  }));
  createEffect(on(() => screen().at === "search", (here) => here && !words() && setTimeout(() => input.focus())));
  return (
    <>
      <header class="ph-head back">
        <h1 class="sr">Search</h1>
        <IconButton icon="arrow-left" label="Back" onClick={goBack} />
        <form class="ph-search" role="search" onSubmit={(e) => { e.preventDefault(); input.blur(); if (asked().length > 1) find(asked()); }}>
          <Codicon name="search" />
          <input ref={input} type="search" enterkeyhint="search" dir="auto" autocomplete="off" placeholder={searchWords(app)} aria-label="Search your chats" value={words()} onInput={(e) => setWords(e.currentTarget.value)} />
          <Show when={words()}><IconButton icon="close" label="Clear" onClick={() => (setWords(""), input.focus())} /></Show>
        </form>
      </header>
      <Trouble />
      <Scroll>
        <Show when={said()} fallback={
          <Show when={asks()} fallback={<Nothing title="Look for a word">{app.computer.known && !app.computer.away ? `In the titles, the folders and the text of all chats on ${pcName(app)}.` : "In what is kept on this phone."}</Nothing>}>
            <Waits words="Looking" />
          </Show>
        }>
          {(s) => (
            <div class="ph-found">
              <Show when={s().hits.length}><Section title="Found" count={`${chats(s().hits)}${s().after ? " so far" : ""}`} /></Show>
              <Show when={s().error}><p class="ph-hint">{s().error}</p></Show>
              <For each={s().hits} fallback={<Show when={s().none}><Nothing title={`Nothing was found for "${s().words}"`} /></Show>}>
                {(h) => (
                  <div class="ph-row">
                    <button type="button" class="ph-row-open ph-hit" onClick={() => goTo({ at: "chat", row: h.row, ...(h.before ? { before: h.before } : {}) })}>
                      <span class="ph-row-title" dir={way(h.title)}>{h.title || "Chat without a title"}</span>
                      <span class="ph-row-time">{h.at ? moment(h.at, minute()) : ""}</span>
                      <span class="ph-row-about">{folderName(h.folder)}</span>
                      <span class="ph-hit-text" dir={way(h.text)}><For each={parted(h.text, s().words)}>{(p) => (p.hit ? <mark>{p.text}</mark> : p.text)}</For></span>
                    </button>
                  </div>
                )}
              </For>
              <Show when={s().after}>
                <div class="ph-center"><button type="button" class="ph-wide" disabled={asks()} onClick={() => find(s().words, s().after)}>{asks() ? "Looking" : "Show more"}</button></div>
              </Show>
            </div>
          )}
        </Show>
      </Scroll>
    </>
  );
}
