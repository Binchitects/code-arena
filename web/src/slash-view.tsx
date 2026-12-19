// The `/` menu over the box: the chat's own commands, the person's and the project's commands and the skills, from the
// driver's `library`. Typing after the `/` narrows it; the arrows, Tab and Enter choose, Escape closes. `slash.ts` has
// the logic; the box (app.tsx) gives the menu its text and takes its keys first.
import { For, Show, createEffect, createMemo, createSignal, on } from "solid-js";
import "./panels.css";
import { type Entry, aside, chosen, entriesOf, filterEntries, moved, slashContext, slashKey } from "./slash";
import { listen, send } from "./stream";

const [library, setLibrary] = createSignal<Entry[]>([]);
const [loaded, setLoaded] = createSignal(false);

/** The library is asked for when the menu opens, and again when the session is read anew (skills may have changed). */
let listening = false;
function hear() {
  if (listening) return;
  listening = true;
  listen((m) => {
    if (m.type === "library") {
      setLibrary(entriesOf(m));
      setLoaded(true);
    } else if (m.type === "state") {
      send({ type: "library", key: "slash" });
    }
  });
}

type Props = {
  text: () => string;
  setText: (v: string) => void;
  area: () => HTMLTextAreaElement;
  /** Called after the box's text changes by a choice, so the box can grow. */
  changed: () => void;
};

/** The menu's state and the box's hooks for it. */
export function createSlash(p: Props) {
  hear();
  const [caret, setCaret] = createSignal(0);
  const [index, setIndex] = createSignal(0);
  // The text at which the person closed the menu: it stays closed until the text changes.
  const [closedAt, setClosedAt] = createSignal<string | null>(null);
  const ctx = createMemo(() => slashContext(p.text(), caret()));
  const rows = createMemo(() => {
    const c = ctx();
    return c ? filterEntries(library(), c.query, c.chosen) : [];
  });
  const open = () => ctx() !== null && closedAt() !== p.text();
  const shown = () => open() && (rows().length > 0 || loaded());
  const active = () => rows()[Math.min(index(), Math.max(0, rows().length - 1))];

  createEffect(
    on(open, (o) => {
      if (o) send({ type: "library", key: "slash" });
    }),
  );
  // A new query starts at its best match.
  createEffect(on(() => ctx()?.query, () => setIndex(0)));

  const choose = (e: Entry | undefined) => {
    const c = ctx();
    if (!e || !c) return;
    const r = chosen(p.text(), caret(), c, e.name);
    p.setText(r.value);
    p.changed();
    const area = p.area();
    queueMicrotask(() => {
      area.focus();
      area.setSelectionRange(r.caret, r.caret);
      setCaret(r.caret);
    });
  };

  return {
    /** The box's selection moved or its text changed. */
    track: (area: HTMLTextAreaElement) => setCaret(area.selectionStart ?? area.value.length),
    /** A key in the box: true when the menu took it. */
    key(e: KeyboardEvent): boolean {
      if (!shown() || rows().length === 0) return false;
      const typedWhole = active()?.name === ctx()?.query;
      const d = slashKey(e, typedWhole);
      if (!d) return false;
      e.preventDefault();
      if (d.act === "move") setIndex(moved(index(), rows().length, d.how));
      else if (d.act === "choose") choose(active());
      else setClosedAt(p.text());
      return true;
    },
    /** Attributes of the box while the menu is there (a combobox with a list of options). */
    aria: () => ({
      role: "combobox" as const,
      "aria-autocomplete": "list" as const,
      "aria-haspopup": "listbox" as const,
      "aria-expanded": shown() && rows().length > 0,
      "aria-controls": "slash-list",
      "aria-activedescendant": shown() && rows().length > 0 ? `slash-opt-${Math.min(index(), rows().length - 1)}` : undefined,
    }),
    menu: () => (
      <Show when={shown()}>
        <SlashList rows={rows()} index={Math.min(index(), Math.max(0, rows().length - 1))} loaded={loaded()} onPick={choose} onHover={setIndex} />
      </Show>
    ),
  };
}

function SlashList(props: { rows: Entry[]; index: number; loaded: boolean; onPick: (e: Entry) => void; onHover: (i: number) => void }) {
  let list!: HTMLUListElement;
  createEffect(() => {
    const i = props.index;
    const el = list?.children[i] as HTMLElement | undefined;
    el?.scrollIntoView?.({ block: "nearest" });
  });
  return (
    <div class="slash-menu">
      <Show when={props.rows.length} fallback={<p class="slash-empty muted" role="status">No command or skill matches.</p>}>
        <ul id="slash-list" class="slash-list" role="listbox" aria-label="Commands and skills" ref={list}>
          <For each={props.rows}>
            {(e, i) => (
              <li
                id={`slash-opt-${i()}`}
                role="option"
                aria-selected={i() === props.index}
                classList={{ on: i() === props.index }}
                // The box keeps its focus: the pointer chooses without taking it.
                onMouseDown={(ev) => {
                  ev.preventDefault();
                  props.onPick(e);
                }}
                onMouseMove={() => i() !== props.index && props.onHover(i())}
              >
                <span class="slash-name">/{e.name}</span>
                <Show when={aside(e)}>
                  <span class="slash-hint muted">{aside(e)}</span>
                </Show>
                <span class="slash-kind muted">{e.kind === "builtin" ? "" : e.kind}</span>
                <Show when={e.description}>
                  <span class="slash-about muted">{e.description}</span>
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}
