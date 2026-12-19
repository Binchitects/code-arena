// The frame the views over the box share: a titled region with a Close button, which Escape closes from inside it.
import { type JSX, onMount } from "solid-js";
import { Glyph } from "./glyph";
import "./panels.css";
import { setPanel } from "./panel-store";

/** The panel closed, and the box given the focus back. */
export function closePanel(): void {
  setPanel(null);
  document.querySelector<HTMLTextAreaElement>(".box textarea")?.focus();
}

export function Frame(props: { title: string; label?: string; children: JSX.Element; actions?: JSX.Element; id?: string; focus?: boolean }) {
  let el!: HTMLElement;
  // A panel opened takes the focus (a form inside it takes it from here), so the keyboard goes to what was asked for.
  onMount(() => {
    if (props.focus !== false) el.focus();
  });
  return (
    <section
      ref={el}
      tabindex="-1"
      class="view-panel"
      id={props.id}
      aria-label={props.label ?? props.title}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.defaultPrevented) {
          e.stopPropagation();
          closePanel();
        }
      }}
    >
      <header>
        <strong>{props.title}</strong>
        <span class="grow" />
        {props.actions}
        <button type="button" class="quiet small" aria-label={`Close ${props.title}`} onClick={closePanel}>
          <Glyph c="✕" />
        </button>
      </header>
      {props.children}
    </section>
  );
}
