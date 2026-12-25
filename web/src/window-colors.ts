// The window's colours for the page: each of the workbench's colours by its name in the window (`colors.rs`), from a
// theme in VS Code's format. The theme's value for the first of the colour's ids it has, else VS Code's default for a
// dark or a light theme. The table is written from the window's own (`generated/colors.json`), and a test compares
// what this makes of every theme with what the window makes of it.
import table from "./generated/colors.json" with { type: "json" };

/** A colour's default in a dark and in a light theme, then its ids in the order they are looked for. */
const TABLE = table as unknown as Record<string, [string, string, ...string[]]>;

/** What the accessibility settings ask for (`codeArena.accessibility.*`, `workbench.reduceMotion`). */
export type Accessible = { contrast: boolean; focus: boolean; colors: boolean; motion: boolean };
export const NOTHING_ASKED: Accessible = { contrast: false, focus: false, colors: false, motion: false };

type Shaped = { type: string; colors: Record<string, string> };

/** A colour as VS Code writes them (#rgb, #rgba, #rrggbb, #rrggbbaa) as #rrggbbaa; none: not a colour. */
export function hex(c: unknown): string | undefined {
  if (typeof c !== "string" || !/^#(?:[0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(c)) return undefined;
  const h = c.slice(1).toLowerCase();
  const long = h.length < 6 ? [...h].map((d) => d + d).join("") : h;
  return `#${long.padEnd(8, "f")}`;
}

export const isDark = (kind: string) => kind === "dark" || kind === "hc";

/** Every colour of the window's in this theme, by its name there. */
export function windowColors(th: Shaped): Record<string, string> {
  const dark = isDark(th.type);
  const out: Record<string, string> = {};
  for (const [name, [d, l, ...ids]] of Object.entries(TABLE)) {
    let c: string | undefined;
    for (const id of ids) if ((c = hex(th.colors[id]))) break;
    out[name] = c ?? hex(dark ? d : l) ?? "#808080ff";
  }
  // VS Code's own defaults for a high contrast theme where they are not a dark or a light theme's.
  if (th.type.startsWith("hc")) {
    if (!hex(th.colors["panelTitle.activeForeground"])) out.panel_title = out.fg!;
    if (!hex(th.colors["panelTitle.inactiveForeground"])) out.panel_title_inactive = out.panel_title!;
    const border = hex(th.colors["contrastBorder"]);
    if (!hex(th.colors["panelTitle.activeBorder"]) && border) out.panel_title_border = border;
  }
  return out;
}

const parts = (c: string) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16));

/** `share` of `a` over the rest of `b`. */
function mix(a: string, b: string, share: number): string {
  const [x, y] = [parts(a), parts(b)];
  return `#${x.map((v, i) => Math.round(v * share + y[i]! * (1 - share)).toString(16).padStart(2, "0")).join("")}ff`;
}

/** The colours with the accessibility settings over them, as the window's (`accessibility.rs`, `adjusted`). */
export function accessible(c: Record<string, string>, asked: Accessible, dark: boolean): Record<string, string> {
  const out = { ...c };
  if (asked.colors) {
    // Blue, orange and vermilion: told apart by eyes that do not tell red from green.
    const [good, bad] = dark ? ["#56b4e9ff", "#f08a4bff"] : ["#0072b2ff", "#d55e00ff"];
    for (const k of ["added_fg", "scm_untracked", "ok"]) out[k] = good!;
    out.removed_fg = bad!;
    Object.assign(out, { gutter_added: "#0072b2ff", gutter_modified: "#e69f00ff", gutter_deleted: "#d55e00ff" });
    Object.assign(out, { diff_added: "#0072b240", diff_removed: "#d55e0040", diff_added_text: "#0072b259", diff_removed_text: "#d55e0059" });
  }
  if (asked.contrast) {
    const same: Record<string, string> = { desc: "fg", activity_inactive: "activity_fg", tab_inactive_fg: "tab_active_fg", tab_unfocused_active_fg: "tab_active_fg", panel_title_inactive: "panel_title", breadcrumb: "fg", side_title: "side_fg" };
    for (const [to, from] of Object.entries(same)) out[to] = c[from]!;
    for (const k of ["widget_border", "group_border", "panel_border", "tab_border", "tabs_border", "menu_border", "quick_border", "key_border"]) out[k] = mix(c.fg!, c.editor_bg!, 0.55);
    out.side_border = out.section_border = mix(c.fg!, c.side_bg!, 0.55);
    out.activity_border = mix(c.fg!, c.activity_bg!, 0.55);
    out.status_border = mix(c.fg!, c.status_bg!, 0.55);
    out.title_border = mix(c.fg!, c.title_bg!, 0.55);
    out.input_border = mix(c.fg!, c.input_bg!, 0.65);
  }
  if (asked.contrast || asked.focus) out.focus = c.fg!;
  return out;
}

/** Each colour as the page's sheets name it: `--c-side-bg`. */
export function asVariables(colors: Record<string, string>): Record<string, string> {
  return Object.fromEntries(Object.entries(colors).map(([k, v]) => [`--c-${k.replaceAll("_", "-")}`, v]));
}
