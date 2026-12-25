// A scene of the season in an empty page: beside the words of the empty editor, or under the empty chat's box (scene.ts
// says where, docs/scenes.md the rest). The driver is asked for the scene of this browser's day, time zone and languages,
// once an empty place is there, and again when the day or a setting is another. In the editor extension there is none.
import { For, Index, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import "./scene.css";
import { type Box, HOVER, PRESS, REST, type Run, type Scene as Said, type Strip, TICK, UNKNOWN, type Wants, address, askedFor, asking, dots, left, moved, next, offset, quietOn, same, sceneOf, shows, stripIn, ticked, wantsOf } from "./scene";
import { listen, send, session, vscode } from "./stream";
import { current } from "./theme-store";

/** Where a scene stands: the editor's place with no file open, or the chat's with nothing said yet. */
export type ScenePlace = "editor" | "chat";

const [said, setSaid] = createSignal<Said>();
/** The day the person wants none, `told`: none until they say, or empty. */
const [not, setNot] = createSignal("");
const [asked, setAsked] = createSignal<Wants>(UNKNOWN);
/** Whether the empty editor has room for a scene: the empty chat then has none. */
const [editorHas, setEditorHas] = createSignal(false);
const [step, setStep] = createSignal<{ id: string; at: number; fresh: number[] }>({ id: "", at: 0, fresh: [] });
/** The empty places on the page. */
let places = 0;
/** What the driver was asked for last (`askedFor`), and the settings as they were said last; none: not yet. */
let last = "";
let values: any;

/** The driver is asked for this hour's scene, unless it was asked for the same already. While the page is put away
 * nothing is asked, and nothing is taken for asked: it is when the page is back. */
function ask() {
  if (!places || !values || !session.connected || document.hidden) return;
  const m = asking(new Date(), Intl.DateTimeFormat().resolvedOptions().timeZone ?? "", navigator.languages ?? []);
  const key = askedFor(m, not(), values);
  if (key === last) return;
  last = key;
  send(m);
}

if (!vscode) {
  listen((m) => {
    if (m.type === "state") {
      // (An older driver says nothing of it: what was said before stays.)
      if (typeof m.scenes?.not === "string") setNot(m.scenes.not);
      ask();
    } else if (m.type === "scene_quiet") {
      setNot(typeof m.not === "string" ? m.not : "");
      ask();
    } else if (m.type === "settings") {
      values = m.values ?? {};
      setAsked(wantsOf(m));
      ask();
    } else if (m.type === "scene") {
      const now = sceneOf(m);
      // The same one said again stays as it is, moving or at its step.
      if (!same(said(), now)) setSaid(now);
    }
  });
}

const media = (query: string) => {
  const list = window.matchMedia(query);
  const [matches, setMatches] = createSignal(list.matches);
  const heard = () => setMatches(list.matches);
  list.addEventListener("change", heard);
  onCleanup(() => list.removeEventListener("change", heard));
  return matches;
};

/** The place's scene, drawn inside a box that fills the place, is under its words and is hidden from screen readers. */
export function Scene(props: { place: ScenePlace }) {
  return vscode ? null : <Stage place={props.place} />;
}

function Stage(props: { place: ScenePlace }) {
  const still = media("(prefers-reduced-motion: reduce)");
  const contrast = media("(prefers-contrast: more)");
  const forced = media("(forced-colors: active)");
  const wants = createMemo<Wants>(() => ({ less: asked().less || still(), plain: asked().plain || contrast() || forced() || current().type.startsWith("hc") }));
  const [strip, setStrip] = createSignal<Strip>();
  const [run, setRun] = createSignal<Run>(REST);
  const [menu, setMenu] = createSignal<{ x: number; y: number }>();
  let root!: HTMLDivElement;
  let timer: ReturnType<typeof setTimeout> | undefined;

  /** Whether the person wants none now: so at once in this page, before the driver has answered again. */
  const quiet = () => quietOn(not(), asking(new Date(), "", []).day);
  const scene = createMemo(() => {
    const s = said();
    return strip() && (props.place === "editor" || !editorHas()) && shows(s, wants(), quiet()) ? s : undefined;
  });
  const id = createMemo(() => scene()?.id);
  const at = () => (step().id === scene()?.id ? step().at : (scene()?.art.still ?? 0));

  /** What the words leave of the place, each time either is another size. */
  function measure() {
    const place = root.parentElement;
    const words = place?.nextElementSibling;
    if (!place) return;
    const a = place.getBoundingClientRect();
    const b = words?.getBoundingClientRect();
    const box: Box | undefined = b && { x: b.x - a.x, y: b.y - a.y, width: b.width, height: b.height };
    const now = stripIn(a.width, a.height, box);
    const had = strip();
    if (now?.x !== had?.x || now?.y !== had?.y || now?.share !== had?.share) setStrip(now);
    if (props.place === "editor") setEditorHas(!!now);
  }

  const rest = () => {
    clearTimeout(timer);
    timer = undefined;
    if (run() !== REST) setRun(REST);
  };
  const tick = () => {
    timer = undefined;
    setRun(ticked(run()));
    if (run().left > 0) timer = setTimeout(tick, TICK);
  };
  const go = (ticks: number, press: boolean) => {
    setRun(moved(run(), ticks, press));
    timer ??= setTimeout(tick, TICK);
  };
  const play = () => {
    const s = scene();
    if (!s?.toy) return;
    const to = next(s.art, at());
    setStep({ id: s.id, at: to.step, fresh: to.fresh });
    if (wants().less) rest();
    else go(PRESS, true);
  };
  const noScene = (until?: "told" | "now") => {
    setMenu(undefined);
    send({ type: "scene_not_today", day: asking(new Date(), "", []).day, id: said()?.id, ...(until ? { until } : {}) });
  };

  onMount(() => {
    places++;
    ask();
    const seen = new ResizeObserver(measure);
    const place = root.parentElement!;
    seen.observe(place);
    if (place.nextElementSibling) seen.observe(place.nextElementSibling);
    measure();
    // A key pressed anywhere, or the page put away: what moves stops.
    const hidden = () => (document.hidden ? rest() : ask());
    const front = () => ask();
    // The scene is put away: a right click on the empty place brings it back.
    const back = (e: MouseEvent) => {
      if (scene() || !quiet()) return;
      e.preventDefault();
      setMenu({ x: e.clientX, y: e.clientY });
    };
    window.addEventListener("keydown", rest, true);
    window.addEventListener("blur", rest);
    window.addEventListener("focus", front);
    document.addEventListener("visibilitychange", hidden);
    place.addEventListener("contextmenu", back);
    onCleanup(() => {
      places--;
      seen.disconnect();
      clearTimeout(timer);
      if (props.place === "editor") setEditorHas(false);
      window.removeEventListener("keydown", rest, true);
      window.removeEventListener("blur", rest);
      window.removeEventListener("focus", front);
      document.removeEventListener("visibilitychange", hidden);
      place.removeEventListener("contextmenu", back);
    });
  });
  // Another scene begins still.
  createEffect(on(id, rest));

  const px = (n: number) => `${n}px`;
  return (
    <div class="scene" ref={root}>
      <Show when={scene()}>
        {(s) => {
          const k = () => strip()?.share ?? 1;
          const color = () => s().art.move.color ?? "currentColor";
          return (
            <div
              class="scene-strip"
              classList={{ toy: s().toy }}
              title={s().name}
              style={{ left: px(strip()?.x ?? 0), top: px(strip()?.y ?? 0), width: px(s().art.canvas.width * k()), height: px(s().art.canvas.height * k()) }}
              onPointerEnter={() => s().toy && !wants().less && !document.hidden && document.hasFocus() && go(HOVER, false)}
              onPointerLeave={() => {
                setRun(left(run()));
                if (run().left === 0) rest();
              }}
              // The box keeps the keys it has.
              onMouseDown={(e) => e.preventDefault()}
              onClick={play}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                rest();
                setMenu({ x: e.clientX, y: e.clientY });
              }}
            >
              <For each={s().art.steps[at()]}>
                {(n) => {
                  const p = s().art.pieces[n]!;
                  const style = () => {
                    const [x, y] = offset(s().art, n, run(), step().fresh);
                    const move = x || y ? `translate(${Math.round(x * k())}px, ${Math.round(y * k())}px)` : "none";
                    return { left: px(p.x * k()), top: px(p.y * k()), width: px(p.w * k()), height: px(p.h * k()), transform: move };
                  };
                  return p.tint ? (
                    <span class="scene-tinted" style={{ ...style(), "mask-image": `url("${address(p.svg)}")`, "-webkit-mask-image": `url("${address(p.svg)}")` }} />
                  ) : (
                    <img src={address(p.svg)} alt="" draggable={false} style={style()} />
                  );
                }}
              </For>
              <Index each={dots(s().art, run())}>
                {(d) => (
                  <i style={{ left: px((d().x - d().radius) * k()), top: px((d().y - d().radius) * k()), width: px(d().radius * 2 * k()), height: px(d().radius * 2 * k()), opacity: d().seen, background: color() }} />
                )}
              </Index>
            </div>
          );
        }}
      </Show>
      <Show when={menu()}>
        {(m) => (
          <Portal>
            <Menu at={m()} close={() => setMenu(undefined)}>
              <Show
                when={!quiet()}
                fallback={
                  <button type="button" role="menuitem" onClick={() => noScene("now")}>
                    Show Scenes Again
                  </button>
                }
              >
                <button type="button" role="menuitem" disabled={!scene()?.toy} onClick={() => (setMenu(undefined), play())}>
                  Play a Step
                </button>
                <button type="button" role="menuitem" onClick={() => noScene()}>
                  Not Today
                </button>
                <button type="button" role="menuitem" title="A right click on the empty place brings them back" onClick={() => noScene("told")}>
                  Not Until I Say
                </button>
                <button
                  type="button"
                  role="menuitem"
                  title="codeArena.scenes.show in the settings turns them on again"
                  onClick={() => {
                    setMenu(undefined);
                    send({ type: "set_setting", key: "codeArena.scenes.show", value: "off" });
                  }}
                >
                  Scenes Off
                </button>
              </Show>
            </Menu>
          </Portal>
        )}
      </Show>
    </div>
  );
}

/** A small menu at the pointer: a press beside it or Escape closes it, the arrow keys go through it. */
function Menu(props: { at: { x: number; y: number }; close: () => void; children: any }) {
  let box!: HTMLDivElement;
  const had = document.activeElement;
  onMount(() => {
    const r = box.getBoundingClientRect();
    box.style.left = `${Math.max(4, Math.min(props.at.x, window.innerWidth - r.width - 4))}px`;
    box.style.top = `${Math.max(4, Math.min(props.at.y, window.innerHeight - r.height - 4))}px`;
    box.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  });
  onCleanup(() => had instanceof HTMLElement && had.focus());
  return (
    <>
      <div class="scene-menu-back" onPointerDown={props.close} onContextMenu={(e) => (e.preventDefault(), props.close())} />
      <div
        class="scene-menu"
        role="menu"
        aria-label="The scene"
        ref={box}
        onKeyDown={(e) => {
          const all = [...box.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
          const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
          if (by) all[(all.indexOf(document.activeElement as HTMLButtonElement) + by + all.length) % all.length]?.focus();
          else if (e.key === "Escape" || e.key === "Tab") props.close();
          else return;
          e.preventDefault();
          e.stopPropagation();
        }}
      >
        {props.children}
      </div>
    </>
  );
}
