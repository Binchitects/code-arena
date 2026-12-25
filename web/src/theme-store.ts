// The theme in force: the one the driver says the window has (`look`), or the one being looked at in the picker.
// Applied to the page's colours at once; the editor and the terminals follow it. The last one applied is kept in this
// browser, so a reload paints in it before the driver answers. The driver is told how this browser's system is (dark
// or light, more contrast), says which theme that makes, and says it again when a setting changes it.
import { createMemo, createRoot, createSignal } from "solid-js";
import { listen, send } from "./stream";
import { type Accessible, NOTHING_ASKED } from "./window-colors";
import { type Theme, UNTOLD, cssVars } from "./themes";

const CACHE = "code-arena.look";

/** A theme there is to choose. */
export type Named = { name: string; kind: Theme["type"]; from?: string };

type Look = { theme: Theme; names: Named[]; follows: boolean; accessible: Accessible };

const asks = (query: string, changed: (on: boolean) => void) => {
  const media = window.matchMedia(query);
  media.addEventListener("change", () => changed(media.matches));
  return () => media.matches;
};
const [systemDark, setSystemDark] = createSignal(true);
const [stillSystem, setStillSystem] = createSignal(false);
const dark = asks("(prefers-color-scheme: dark)", (on) => (setSystemDark(on), askLook()));
const contrast = asks("(prefers-contrast: more)", () => askLook());
const still = asks("(prefers-reduced-motion: reduce)", setStillSystem);
setSystemDark(dark());
setStillSystem(still());

const [look, setLook] = createSignal<Look | undefined>(undefined);
/** The theme looked at in the picker: its name as asked, and the theme once it came. */
const [looked, setLooked] = createSignal<{ name: string; theme?: Theme } | undefined>(undefined);
export const [pickerOpen, setPickerOpen] = createSignal(false);

/** Every theme there is, by name. */
export const names = () => look()?.names ?? [];
/** Whether the theme goes with the system's dark and light. */
export const follows = () => look()?.follows ?? false;
/** The theme the settings give, by its name (not the one looked at). */
export const kept = () => look()?.theme.name;
/** Less motion: the setting asks for it (`workbench.reduceMotion`), or the system does. */
export const lessMotion = () => stillSystem() || (look()?.accessible.motion ?? false);

function cached(): Look | undefined {
  try {
    const t = localStorage.getItem(CACHE);
    return t ? ({ names: [], follows: false, ...JSON.parse(t) } as Look) : undefined;
  } catch {
    return undefined;
  }
}

/** What the last run of the page in this browser showed. */
const before = cached();

export const current = createRoot(() => createMemo<Theme>(() => looked()?.theme ?? look()?.theme ?? before?.theme ?? (systemDark() ? UNTOLD.dark : UNTOLD.light)));

/** The page takes its look from the driver (not in the editor, whose own colours it wears). */
let heard = false;

/** What the driver is asked, at every `state` (the page's first, and the ones after a reconnect) and when the system is
 * another. */
export function askLook(): void {
  if (!heard) return;
  send({ type: "look_ask", dark: dark(), high_contrast: contrast() });
}

/** Shows a theme by its name until another is shown, or none (`undefined`: the one in force). Nothing is kept. */
export function lookAt(name: string | undefined): void {
  if (name === undefined) setLooked(undefined);
  else if (looked()?.name !== name) {
    // The one before stays until this one comes.
    setLooked({ name, theme: looked()?.theme });
    send({ type: "look_ask", dark: dark(), preview: name });
  }
}

/** Keeps a theme, as the window's picker does. The one looked at stays on the page until the driver says it. */
export function choose(name: string): void {
  const [seen, now] = [looked(), look()];
  if (seen?.name === name && seen.theme?.name === name && now) setLook({ ...now, theme: seen.theme, follows: false });
  send({ type: "look_choose", theme: name });
}

/** Goes with the system's dark and light, as the window's "Follow the System". */
export function follow(): void {
  send({ type: "set_setting", key: "window.autoDetectColorScheme", value: true });
}

const themeOf = (m: { id: string; theme: string; kind: Theme["type"]; colors: Theme["colors"]; tokenColors: Theme["tokenColors"] }): Theme => ({
  id: m.id,
  name: m.theme,
  type: m.kind,
  colors: m.colors ?? {},
  tokenColors: m.tokenColors ?? [],
});

/** What the driver says of the look. Once, for the page's life. */
export function hearLook(): void {
  heard = true;
  listen((m) => {
    if (m.type === "state") askLook();
    else if (m.type !== "look") return;
    else if (typeof m.preview === "string") {
      if (looked()?.name === m.preview) setLooked({ name: m.preview, theme: themeOf(m) });
    } else setLook({ theme: themeOf(m), names: m.names ?? [], follows: m.follows === true, accessible: { ...NOTHING_ASKED, ...m.accessible } });
  });
}

/** The theme's colours on the page. */
export function apply(th: Theme): void {
  const root = document.documentElement;
  const asked = look()?.accessible ?? before?.accessible ?? NOTHING_ASKED;
  for (const [k, v] of Object.entries(cssVars(th, asked))) root.style.setProperty(k, v);
  root.style.colorScheme = th.type === "light" || th.type === "hcLight" ? "light" : "dark";
  root.dataset.themeKind = th.type;
  root.toggleAttribute("data-strong-focus", asked.focus);
  root.toggleAttribute("data-less-motion", lessMotion());
  if (!looked() && look()) {
    try {
      localStorage.setItem(CACHE, JSON.stringify({ theme: th, accessible: asked }));
    } catch {
      // Not kept: a reload paints in the default until the driver answers.
    }
  }
}
