// The colour theme picker: every theme by name (`theme-rows.ts`), each shown on the page while it is the one marked;
// Enter or a click keeps it, as the window's picker does, and Escape goes back.
import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { themeRows } from "./theme-rows";
import { choose, follow, follows, kept, lookAt, names, setPickerOpen } from "./theme-store";

export function ThemePicker() {
  let input!: HTMLInputElement;
  let list!: HTMLUListElement;
  const [text, setText] = createSignal("");
  const rows = () => themeRows(names(), text());
  const now = (name?: string) => (name === undefined ? follows() : !follows() && name === kept());
  const [at, setAt] = createSignal(Math.max(0, rows().findIndex((r) => now(r.name))));
  const show = (i: number) => {
    setAt(i);
    lookAt(rows()[i]?.name);
    list.children[i]?.scrollIntoView({ block: "nearest" });
  };
  const close = () => setPickerOpen(false);
  const keep = (i: number) => {
    const row = rows()[i];
    if (!row) return;
    if (row.name === undefined) follow();
    else choose(row.name);
    close();
  };
  onMount(() => {
    input.focus();
    list.children[at()]?.scrollIntoView({ block: "center" });
  });
  onCleanup(() => lookAt(undefined));
  return (
    <div class="quick-back" onClick={close}>
      <div class="quick" role="dialog" aria-label="Color theme" onClick={(e) => e.stopPropagation()}>
        <input
          ref={input}
          placeholder="Select Color Theme (Up/Down Keys to Preview)"
          aria-label="Color theme"
          value={text()}
          onInput={(e) => {
            setText(e.currentTarget.value);
            show(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") close();
            else if (e.key === "ArrowDown") show(Math.min(at() + 1, rows().length - 1));
            else if (e.key === "ArrowUp") show(Math.max(at() - 1, 0));
            else if (e.key === "Enter") keep(at());
            else return;
            e.preventDefault();
          }}
        />
        <ul class="quick-list" ref={list}>
          <For each={rows()}>
            {(r, i) => (
              <li>
                <Show when={r.group && rows()[i() - 1]?.group !== r.group}>
                  <div class="quick-group">{r.group}</div>
                </Show>
                <button classList={{ at: i() === at() }} onClick={() => keep(i())}>
                  <span class="name">{r.label}</span>
                  <Show when={r.about || now(r.name)}>
                    <span class="keys">{now(r.name) ? "current" : r.about}</span>
                  </Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </div>
    </div>
  );
}
