import { For, Show } from "solid-js";
import { glyphOf } from "./glyphs";
import { vscode } from "./stream";

/** A sign written as text; in the editor, the 16px icon for it (decorative: the words beside it carry the meaning). */
export function Glyph(props: { c: string }) {
  return (
    <Show when={vscode && glyphOf(props.c)} fallback={props.c}>
      {(shapes) => (
        <svg class="ico" width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <For each={shapes()}>
            {(s) => <path d={s.d} fill={s.fill ? "currentColor" : "none"} stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" />}
          </For>
        </svg>
      )}
    </Show>
  );
}
