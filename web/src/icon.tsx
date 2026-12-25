// The icons of the page in a browser: the window's own, from the same font by the same names (`generated/icons.json`).
// The editor extension's chat draws its few signs as lines instead (`glyphs.ts`) and has none of this.
import chars from "./generated/icons.json" with { type: "json" };

/** An icon by its name, 16px, in the text's colour. Decorative: the words beside it, or the button's name, say it. */
export function Codicon(props: { name: string }) {
  return (
    <span class="icon" aria-hidden="true">
      {String.fromCodePoint((chars as Record<string, number>)[props.name] ?? 0x20)}
    </span>
  );
}
