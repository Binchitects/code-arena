import { For } from "solid-js";
import { ICONS } from "../glyphs";
import { Codicon } from "../icon";
import { PANEL_ICONS } from "../icon-names";

/** One of the panels' icons, in the 16px box and the text's colour (decorative: the words beside it carry the meaning). */
export function Icon(props: { name: string }) {
  if (import.meta.env.MODE !== "vscode") return <Codicon name={PANEL_ICONS[props.name] ?? props.name} />;
  return (
    <svg class="ico" width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
      <For each={ICONS[props.name] ?? []}>
        {(s) => <path d={s.d} fill={s.fill ? "currentColor" : "none"} stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" />}
      </For>
    </svg>
  );
}
