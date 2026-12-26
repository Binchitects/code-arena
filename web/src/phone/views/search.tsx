// Words looked for in titles, folders and the text of all chats; a hit opens at its message.
import { For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { Codicon } from "../../icon";
import { app, ask, goBack, goTo, screen } from "../phone";
import { pcName } from "../may";
import { folderName } from "../rows";
import { parted } from "../found";
import { moment } from "../when";
import { IconButton, Nothing, Scroll, Waits, minute } from "./parts";

type Hit = { row: string; title: string; folder?: string; before?: string; text: string; at?: number };
type Said = { words: string; hits: Hit[]; after?: string; error?: string; way?: string };

export function Search() {
  let input!: HTMLInputElement;
  const [words, setWords] = createSignal("");
  const [said, setSaid] = createSignal<Said>();
  const [asks, setAsks] = createSignal(false);
  let turn = 0;
  const find = (words: string, after?: string) => {
    const mine = ++turn;
    setAsks(true);
    void ask({ type: "phone_find", words, ...(after ? { after } : {}) }).then((m) => {
      if (mine !== turn) return;
      setAsks(false);
      const before = after ? (said()?.hits ?? []) : [];
      setSaid({ words, hits: [...before, ...(Array.isArray(m.hits) ? (m.hits as Hit[]) : [])], after: m.after as string | undefined, way: m.way as string, error: (m.error ?? (m.type === "app_note" ? m.text : undefined)) as string | undefined });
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
        <IconButton icon="arrow-left" label="Back" onClick={goBack} />
        <form class="ph-search" role="search" onSubmit={(e) => { e.preventDefault(); input.blur(); if (asked().length > 1) find(asked()); }}>
          <input ref={input} type="search" enterkeyhint="search" dir="auto" autocomplete="off" placeholder="Search your chats" aria-label="Search your chats" value={words()} onInput={(e) => setWords(e.currentTarget.value)} />
        </form>
      </header>
      <Scroll>
        <Show when={said()} fallback={
          <Show when={asks()} fallback={<Nothing title="Look for a word">{app.computer.known && !app.computer.away ? `In the titles, the folders and the text of all chats on ${pcName(app)}.` : "In what is kept on this phone."}</Nothing>}>
            <Waits words="Looking" />
          </Show>
        }>
          {(s) => (
            <div classList={{ "ph-stale": asks() }}>
              <Show when={s().error}><p class="ph-hint">{s().error}</p></Show>
              <For each={s().hits} fallback={<Nothing title={`Nothing was found for "${s().words}"`} />}>
                {(h) => (
                  <button type="button" class="ph-row-open ph-hit" onClick={() => goTo({ at: "chat", row: h.row, ...(h.before ? { before: h.before } : {}) })}>
                    <span class="ph-row-words">
                      <span class="ph-row-title" dir="auto">{h.title || "Chat without a title"}</span>
                      <span class="ph-row-about">{[folderName(h.folder), h.at ? moment(h.at, minute()) : ""].filter(Boolean).join(" · ")}</span>
                      <span class="ph-hit-text" dir="auto"><For each={parted(h.text, s().words)}>{(p) => (p.hit ? <mark>{p.text}</mark> : p.text)}</For></span>
                    </span>
                    <Codicon name="chevron-right" />
                  </button>
                )}
              </For>
              <Show when={s().after}>
                <div class="ph-center"><button type="button" disabled={asks()} onClick={() => find(s().words, s().after)}>{asks() ? "Looking" : "Show more"}</button></div>
              </Show>
            </div>
          )}
        </Show>
      </Scroll>
    </>
  );
}
