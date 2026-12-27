// The model's button in the status line and the popover it opens: the models, one row each, "More models" past five,
// and the model's levels of thinking under a divider. The rows are made by `model-menu.ts`; this draws them and takes
// the keys (up, down, Enter, Escape; Right opens More models, Left closes it).
import { For, Show, createMemo, createSignal } from "solid-js";
import { type Row, SEARCH_ABOVE, build, found, levelsOf, modelsOf, remember } from "./model-menu";
import { Glyph } from "./glyph";
import { send, session } from "./stream";
import { modelLine } from "./window.ts";

const KEY = "codeArena.recentModels";

function readRecent(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

const [recent, setRecent] = createSignal<string[]>(readRecent());

export function ModelMenu() {
  const [open, setOpen] = createSignal(false);
  const [flyout, setFlyout] = createSignal(false);
  const [at, setAt] = createSignal(0);
  const [typed, setTyped] = createSignal("");
  let button!: HTMLButtonElement;
  let list!: HTMLDivElement;

  const models = createMemo(() => modelsOf(session.models, session.model, session.modelInfo));
  const menu = createMemo(() => build(models(), session.model, recent(), levelsOf(session.model, session.modelInfo, session.thinkingLevels, session.thinking)));
  const searching = () => models().length > SEARCH_ABOVE && typed().trim() !== "";
  const top = createMemo(() => (searching() ? found(models(), session.model, recent(), typed()) : menu().top));
  const rows = () => (flyout() ? menu().more : top());
  /** The rows that can be moved to with the arrows. */
  const stops = () => rows().flatMap((r, i) => (r.kind === "model" ? (r.enabled ? [i] : []) : r.kind === "level" || r.kind === "more" ? [i] : []));

  const close = () => {
    setOpen(false);
    setFlyout(false);
    setTyped("");
    button.focus();
  };
  const choose = (r: Row) => {
    if (r.kind === "model" && r.enabled) {
      if (r.id !== session.model) {
        setRecent(remember(recent(), r.id));
        try {
          localStorage.setItem(KEY, JSON.stringify(recent()));
        } catch {}
        send({ type: "model", model: r.id });
      }
      close();
    } else if (r.kind === "level") {
      if (!r.checked) send({ type: "thinking", level: r.value });
      close();
    } else if (r.kind === "more") {
      setFlyout(true);
      setAt(0);
    }
  };
  const step = (by: number) => {
    const s = stops();
    if (s.length === 0) return;
    const now = s.indexOf(at());
    setAt(s[(now + by + s.length * 2) % s.length] ?? s[0]);
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      if (flyout()) {
        setFlyout(false);
        setAt(top().findIndex((r) => r.kind === "more"));
      } else close();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      step(e.key === "ArrowDown" ? 1 : -1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const r = rows()[at()];
      if (r) choose(r);
    } else if (e.key === "ArrowRight" && rows()[at()]?.kind === "more") {
      e.preventDefault();
      choose(rows()[at()]);
    } else if (e.key === "ArrowLeft" && flyout()) {
      e.preventDefault();
      setFlyout(false);
      setAt(top().findIndex((r) => r.kind === "more"));
    } else if (e.key === "Tab") {
      close();
    }
  };
  const begin = () => {
    if (open()) return close();
    const first = top().findIndex((r) => r.kind === "model" && r.checked);
    setAt(first < 0 ? (stops()[0] ?? 0) : first);
    setOpen(true);
    // They are looked at: their server may say something else of them by now.
    send({ type: "models" });
    queueMicrotask(() => (list?.querySelector<HTMLInputElement>("input") ?? list)?.focus());
  };

  const Item = (p: { r: Row; n: number; fly?: boolean }) => {
    const r = p.r;
    if (r.kind === "line") return <div class="mm-line" role="separator" />;
    if (r.kind === "heading") return <div class="mm-heading">{r.text}</div>;
    if (r.kind === "empty") return <div class="mm-empty">{r.text}</div>;
    if (r.kind === "search") return null;
    const checked = r.kind === "more" ? false : r.checked;
    const enabled = r.kind === "model" ? r.enabled : true;
    const name = r.kind === "more" ? "More models" : r.name;
    const note = r.kind === "more" ? "" : r.note;
    return (
      <div
        class="mm-row"
        classList={{ lit: at() === p.n && flyout() === !!p.fly, off: !enabled }}
        role={r.kind === "more" ? "menuitem" : "menuitemradio"}
        aria-checked={r.kind === "more" ? undefined : checked}
        aria-disabled={!enabled}
        aria-haspopup={r.kind === "more" ? "menu" : undefined}
        title={r.kind === "model" ? r.tip || undefined : undefined}
        onPointerEnter={() => {
          if (!p.fly && r.kind !== "more" && flyout()) setFlyout(false);
          if (enabled) setAt(p.n);
          if (r.kind === "more" && !flyout()) setFlyout(true);
        }}
        onPointerDown={(e) => {
          e.preventDefault();
          choose(r);
        }}
      >
        <span class="mm-check" aria-hidden="true">{checked ? <Glyph c="✓" /> : ""}</span>
        <span class="mm-text">
          <span class="mm-name">{name}</span>
          <Show when={note}>
            <span class="mm-note">{note}</span>
          </Show>
        </span>
        <Show when={r.kind === "more"}>
          <span class="mm-chevron" aria-hidden="true"><Glyph c="›" /></span>
        </Show>
      </div>
    );
  };

  return (
    <span class="mm">
      <button
        ref={button}
        type="button"
        class="mm-button"
        title="The model"
        aria-haspopup="menu"
        aria-expanded={open()}
        disabled={session.running}
        onClick={begin}
      >
        <span class="mm-button-name">{modelLine(session.context, session.model, session.running) || "Model"}</span>
        <svg width="10" height="10" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M3 6l5 5 5-5" fill="none" stroke="currentColor" stroke-width="1.6" />
        </svg>
      </button>
      <Show when={open()}>
        <div class="mm-back" onPointerDown={close} />
        <div class="mm-menu" role="menu" aria-label="Models" ref={list} tabindex="-1" onKeyDown={onKey}>
          <Show when={models().length > SEARCH_ABOVE}>
            <input
              class="mm-search"
              type="search"
              placeholder="Search models"
              aria-label="Search models"
              value={typed()}
              onInput={(e) => {
                setTyped(e.currentTarget.value);
                setFlyout(false);
                setAt(stops()[0] ?? 0);
              }}
            />
          </Show>
          <div class="mm-rows">
            <For each={top()}>{(r, n) => <Item r={r} n={n()} />}</For>
          </div>
          <Show when={flyout()}>
            <div class="mm-fly" role="menu" aria-label="More models">
              <For each={menu().more}>{(r, n) => <Item r={r} n={n()} fly />}</For>
            </div>
          </Show>
        </div>
      </Show>
    </span>
  );
}
