// Colour themes in VS Code's own format: a name, a type (dark, light, hc, hcLight), its workbench `colors` by VS
// Code's ids, and its `tokenColors` (TextMate scopes). The page is given the one in force by the driver, and any other
// by its name when it is looked at (`theme-store.ts`); two are built into it, for before the driver has said.

import { type Accessible, NOTHING_ASKED, accessible, asVariables, isDark as darkKind, windowColors } from "./window-colors.ts";
import arenaDark from "../../crates/ca-themes/themes/code-arena-dark.json" with { type: "json" };
import arenaLight from "../../crates/ca-themes/themes/code-arena-light.json" with { type: "json" };

export type TokenColor = {
  name?: string;
  scope?: string | string[];
  settings: { foreground?: string; background?: string; fontStyle?: string };
};

export type Theme = {
  id: string;
  name: string;
  type: "dark" | "light" | "hc" | "hcLight";
  colors: Record<string, string>;
  tokenColors: TokenColor[];
  /** Where it came from: "built in", or the file. */
  from?: string;
};

/** The two the window has with its settings untouched, on a dark and on a light system. */
export const UNTOLD: { dark: Theme; light: Theme } = {
  dark: { id: "code-arena-dark", ...(arenaDark as Omit<Theme, "id">) },
  light: { id: "code-arena-light", ...(arenaLight as Omit<Theme, "id">) },
};

const KINDS = ["dark", "light", "hc", "hcLight"];
const plain = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

/** A theme from what was said or kept (the driver's `look`, or this browser's own store), with only what a theme may
 * hold: a theme file is the person's, or a project's, and may say anything. None: no theme at all. */
export function themeOf(said: unknown): Theme | undefined {
  if (!plain(said)) return undefined;
  const name = said.theme ?? said.name;
  const kind = said.kind ?? said.type;
  if (typeof name !== "string" || typeof kind !== "string" || !KINDS.includes(kind)) return undefined;
  const text = (v: unknown) => (typeof v === "string" ? v : undefined);
  const colors = Object.entries(plain(said.colors) ? said.colors : {}).filter((e): e is [string, string] => typeof e[1] === "string");
  const tokenColors: TokenColor[] = [];
  for (const t of Array.isArray(said.tokenColors) ? said.tokenColors : []) {
    if (!plain(t) || !plain(t.settings)) continue;
    const scope = Array.isArray(t.scope) ? t.scope.filter((s) => typeof s === "string") : text(t.scope);
    const settings: TokenColor["settings"] = {};
    for (const k of ["foreground", "background", "fontStyle"] as const) if (typeof t.settings[k] === "string") settings[k] = t.settings[k];
    tokenColors.push(scope === undefined ? { settings } : { scope, settings });
  }
  return { id: text(said.id) ?? name, name, type: kind as Theme["type"], colors: Object.fromEntries(colors), tokenColors };
}

const isDark = (th: Theme) => darkKind(th.type);

/** The page's own names for some of the window's colours. */
const NAMES: Record<string, string> = {
  "--bg": "editor_bg",
  "--panel": "side_bg",
  "--text": "fg",
  "--muted": "desc",
  "--accent": "focus",
  "--button": "button_bg",
  "--accent-text": "button_fg",
  "--user": "chat_request",
  "--selection": "list_selected",
  "--code": "code",
  "--input": "input_bg",
  "--danger": "error",
  "--ok": "ok",
  "--warning": "warning",
  "--activity": "activity_bg",
  "--activity-fg": "activity_fg",
  "--activity-border": "activity_active_border",
  "--title": "title_bg",
  "--title-fg": "title_fg",
  "--status": "status_bg",
  "--status-fg": "status_fg",
  "--tab": "tab_inactive_bg",
  "--tab-active": "tab_active_bg",
  "--tab-border-top": "tab_top",
  "--terminal": "terminal_bg",
  "--pane-tab": "panel_title",
  "--pane-tab-muted": "panel_title_inactive",
  "--pane-tab-line": "panel_title_border",
  "--pane-title": "side_title",
};

/** The page's colours (CSS variables) from a theme: every one of the window's as `--c-NAME`, and the page's own names. */
export function cssVars(th: Theme, asked: Accessible = NOTHING_ASKED): Record<string, string> {
  const c = accessible(windowColors(th), asked, isDark(th));
  // One line's colour for all its edges: the panel's, else the high contrast themes' own border.
  const line = !asked.contrast && !th.colors["panel.border"] && th.type.startsWith("hc") ? c.widget_border! : c.panel_border!;
  return { ...asVariables(c), ...Object.fromEntries(Object.entries(NAMES).map(([k, v]) => [k, c[v]!])), "--line": line };
}

/** Monaco's name for what a TextMate scope colours (its languages' tokens are named so). */
export function monacoTokens(scope: string): string[] {
  const s = scope.trim();
  const out: string[] = [];
  const add = (...t: string[]) => out.push(...t);
  if (s.startsWith("comment")) add("comment");
  else if (s.startsWith("string.regexp")) add("regexp");
  else if (s.startsWith("string")) add("string");
  else if (s.startsWith("constant.numeric")) add("number");
  else if (s.startsWith("constant.language")) add("constant", "keyword.constant");
  else if (s.startsWith("constant")) add("constant");
  else if (s.startsWith("keyword.operator")) add("operator", "delimiter");
  else if (s.startsWith("keyword.control")) add("keyword.flow", "keyword.control");
  else if (s.startsWith("keyword") || s.startsWith("storage")) add("keyword");
  else if (/^(entity\.name\.(type|class)|support\.(type|class))/.test(s)) add("type", "type.identifier");
  else if (/^(entity\.name\.function|support\.function)/.test(s)) add("function", "predefined");
  else if (s.startsWith("variable")) add("variable", "identifier");
  else if (s.startsWith("entity.name.tag")) add("tag");
  else if (s.startsWith("entity.other.attribute-name")) add("attribute.name");
  else if (/^(meta\.annotation|entity\.name\.decorator|storage\.type\.annotation)/.test(s)) add("annotation");
  else if (s.startsWith("markup.heading")) add("keyword.md", "markup.heading");
  else if (s.startsWith("invalid")) add("invalid");
  return out;
}

export type MonacoRule = { token: string; foreground?: string; background?: string; fontStyle?: string };

/** A theme's token colours as Monaco's rules; the more general first, so the more particular win. */
export function monacoRules(th: Theme): MonacoRule[] {
  const rules: MonacoRule[] = [];
  const hex = (c?: string) => (c && /^#[0-9a-f]{3,8}$/i.test(c) ? c.slice(1) : undefined);
  for (const tc of th.tokenColors ?? []) {
    const scopes = Array.isArray(tc.scope) ? tc.scope : (tc.scope ?? "").split(",");
    for (const scope of scopes) {
      for (const token of monacoTokens(scope)) {
        const rule: MonacoRule = { token };
        const f = hex(tc.settings?.foreground);
        const b = hex(tc.settings?.background);
        if (f) rule.foreground = f;
        if (b) rule.background = b;
        if (tc.settings?.fontStyle !== undefined) rule.fontStyle = tc.settings.fontStyle;
        if (f || b || rule.fontStyle !== undefined) rules.push(rule);
      }
    }
  }
  return rules;
}

/** The theme's colours Monaco takes (VS Code's ids, valid colours only). */
export function monacoColors(th: Theme): Record<string, string> {
  return Object.fromEntries(Object.entries(th.colors).filter(([, v]) => /^#[0-9a-f]{3,8}$/i.test(v)));
}

/** The terminal's colours from a theme (xterm.js's names). */
export function terminalColors(th: Theme): Record<string, string> {
  const c = (id: string, d: string) => th.colors[id] ?? d;
  const v = windowColors(th);
  const ansi = ["Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White"];
  const out: Record<string, string> = {
    background: v.terminal_bg!,
    foreground: v.terminal_fg!,
    cursor: c("terminalCursor.foreground", v.fg!),
    selectionBackground: c("terminal.selectionBackground", isDark(th) ? "#264F78" : "#ADD6FF"),
  };
  for (const a of ansi) {
    out[a.toLowerCase()] = c(`terminal.ansi${a}`, "");
    out[`bright${a}`] = c(`terminal.ansiBright${a}`, "");
  }
  return Object.fromEntries(Object.entries(out).filter(([, x]) => x));
}

/** Whether the theme is dark (for the Monaco base, and for "follow the system"). */
export function base(th: Theme): "vs-dark" | "vs" | "hc-black" | "hc-light" {
  return th.type === "hc" ? "hc-black" : th.type === "hcLight" ? "hc-light" : th.type === "dark" ? "vs-dark" : "vs";
}
