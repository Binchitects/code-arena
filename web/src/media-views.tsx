// The places the chat draws something the viewer opens: a drawing or a diagram an answer wrote (a picture to click),
// and the pictures, sounds, clips and files a tool's result names (a chip to click). Each opens the one modal viewer.
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { type Item, type Ref, isSvgBlock, mediaIn, svgPicture } from "./media";
import { dataItem, drawDiagram, svgUrl } from "./media-load";
import { openMade, openPath } from "./media-modal";

// The theme's kind, as the page has put it on its root (`data-theme-kind`); a diagram is drawn in its colours.
const kindNow = () => document.documentElement.dataset.themeKind ?? "dark";
const [kind, setKind] = createSignal(typeof document === "undefined" ? "dark" : kindNow());
if (typeof MutationObserver !== "undefined" && typeof document !== "undefined") {
  new MutationObserver(() => setKind(kindNow())).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme-kind"] });
}
const isDark = () => kind() === "dark" || kind() === "hc";

/** A picture from SVG text, as an `<img>` (whatever the text holds, it runs nothing there); a click opens it large. The
 * blob it shows is made again only when the text changes, and given back when it goes. */
function Drawing(props: { svg: string; name: string; label: string }) {
  const url = createMemo<string | undefined>((was) => {
    if (was) URL.revokeObjectURL(was);
    return svgUrl(props.svg);
  });
  onCleanup(() => url() && URL.revokeObjectURL(url()!));
  return (
    <Show when={url()}>
      {(src) => (
        <figure class="md-figure" data-media-group>
          <img
            src={src()}
            alt={props.label}
            title="Click to open large"
            on:click={(e) => {
              e.preventDefault();
              // The viewer gets a blob of its own: this one is given back when the answer is redrawn.
              const clean = svgPicture(props.svg);
              const own = clean ? svgUrl(clean) : undefined;
              if (own) openMade({ src: own, name: props.name, kind: "image" });
            }}
          />
        </figure>
      )}
    </Show>
  );
}

/** A code block that is a whole SVG drawing: the picture of it (the code stays under it). */
export function SvgBlock(props: { lang: string; text: string }) {
  return (
    <Show when={isSvgBlock(props.lang, props.text)}>
      <Drawing svg={props.text} name="drawing.svg" label="SVG drawing" />
    </Show>
  );
}

/** A Mermaid block: drawn by the driver once its source has stopped growing, the picture above the code; the words of
 * why not where it could not be drawn (the code is shown either way). */
export function DiagramBlock(props: { text: string }) {
  const [state, setState] = createSignal<{ svg: string } | { error: string } | undefined>();
  createEffect(() => {
    const source = props.text;
    const dark = isDark();
    if (!source.trim()) return setState(undefined);
    let alive = true;
    const timer = setTimeout(() => {
      drawDiagram(source, dark).then((d) => alive && setState(d));
    }, 700);
    onCleanup(() => {
      alive = false;
      clearTimeout(timer);
    });
  });
  const drawn = () => {
    const s = state();
    return s && "svg" in s ? s.svg : undefined;
  };
  return (
    <>
      <Show when={drawn()}>{(svg) => <Drawing svg={svg()} name="diagram.svg" label="Diagram" />}</Show>
      <Show when={(() => { const s = state(); return s && "error" in s ? s.error : undefined; })()}>
        {(why) => <p class="md-figure-note" data-no-media>The diagram could not be drawn: {why()}</p>}
      </Show>
    </>
  );
}

/** Opens one thing a text names in the viewer: a file of the project's through the driver, data as it is. */
export function openRef(r: Ref): void {
  if (r.how === "path") openPath(r.ref);
  else if (r.how === "data") openMade(dataItem(r.ref, r.name) as Item);
}

const GLYPH: Record<string, string> = { image: "Picture", video: "Clip", audio: "Sound", pdf: "PDF", model: "3D" };

/** What a tool's result names that the viewer can open: a chip each, under the result. */
export function MediaChips(props: { text: string | undefined }) {
  const refs = createMemo(() => (props.text ? mediaIn(props.text) : []));
  return (
    <Show when={refs().length}>
      <div class="media-chips" data-no-media>
        <For each={refs()}>
          {(r) =>
            r.how === "web" ? (
              <a class="media-chip" href={r.ref} target="_blank" rel="noopener noreferrer" title={r.ref}>
                {GLYPH[r.kind]} · {r.name} ↗
              </a>
            ) : (
              <button type="button" class="media-chip" title={r.how === "path" ? r.ref : r.name} onClick={() => openRef(r)}>
                {GLYPH[r.kind]} · {r.name}
              </button>
            )
          }
        </For>
      </div>
    </Show>
  );
}
