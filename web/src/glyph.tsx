import { For, Show } from "solid-js";
import { glyphOf } from "./glyphs";
import { Codicon } from "./icon";
import { SIGNS } from "./icon-names";

/** A sign written as text: the window's icon for it, or in the editor a 16px one of lines (decorative: the words beside
 * it carry the meaning). */
export function Glyph(props: { c: string }) {
  if (import.meta.env.MODE !== "vscode") {
    return (
      <Show when={SIGNS[props.c]} fallback={props.c}>
        {(name) => <Codicon name={name()} />}
      </Show>
    );
  }
  return (
    <Show when={glyphOf(props.c)} fallback={props.c}>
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
