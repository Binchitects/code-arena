// The frame the views over the box share: a titled region with a Close button, which Escape closes from inside it.
import type { JSX } from "solid-js";
import { Glyph } from "./glyph";
import "./panels.css";
import { setPanel } from "./panel-store";

export function Frame(props: { title: string; label?: string; children: JSX.Element; actions?: JSX.Element; id?: string }) {
  return (
    <section
      class="view-panel"
      id={props.id}
      aria-label={props.label ?? props.title}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.defaultPrevented) {
          e.stopPropagation();
          setPanel(null);
        }
      }}
    >
      <header>
        <strong>{props.title}</strong>
        <span class="grow" />
        {props.actions}
        <button type="button" class="quiet small" aria-label={`Close ${props.title}`} onClick={() => setPanel(null)}>
          <Glyph c="✕" />
        </button>
      </header>
      {props.children}
    </section>
  );
}
