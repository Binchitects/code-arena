// What the model menu holds, as a plain list of rows, apart from how it is drawn (the same rows as the IDE's: see
// crates/ca-native/src/agent/model_menu.rs).
//
// The menu is a compact popover over the model's button: the models, one row each (the name, and a muted line under
// it when there is a word to say of the model), a check by the one in force; and nothing else. Past five models the
// first five are the ones used last (then the gateway's order) and the rest are under "More models". The levels of
// thinking the model in force offers are one section under a divider, there only while the model thinks. A search
// field is there only for a list longer than twelve.

/** How many models are listed before "More models" holds the rest. */
export const FIRST = 5;
/** A list longer than this has a search field. */
export const SEARCH_ABOVE = 12;
/** The most characters of a name a row shows; past it the name is cut with an ellipsis (the row has it whole as its tooltip). */
export const NAME_MOST = 34;
/** What an empty list says. */
export const NO_MODELS = "No models";

/** A model as the session describes it (`state.model_info`). */
export type Info = {
  id: string;
  thinking?: boolean;
  description?: string;
  loaded?: boolean;
  on_request?: boolean;
  levels?: { level: string; label?: string }[];
  default_thinking?: string;
  /** Whether it sees pictures. */
  vision?: boolean;
  /** With `vision: false`: nothing tells whether it sees them, so it is sent them. */
  vision_unsaid?: boolean;
  /** False beside it: its list says that it does not see them. */
  vision_listed?: boolean;
  /** What came of the pictures it was sent: taken, or refused. */
  vision_learned?: boolean;
};

export type Model = { id: string; note: string; enabled: boolean };
export type Level = { value: string; name: string; note: string };
export type Levels = { rows: Level[]; now: string };

export type Row =
  | { kind: "search" }
  | { kind: "model"; id: string; name: string; tip: string; note: string; checked: boolean; enabled: boolean }
  | { kind: "more"; count: number }
  | { kind: "line" }
  | { kind: "heading"; text: string }
  | { kind: "level"; value: string; name: string; note: string; checked: boolean }
  | { kind: "empty"; text: string };

export type Menu = { top: Row[]; more: Row[] };

/** A name as a row shows it: whole, or cut to `NAME_MOST` characters with an ellipsis. */
export function clip(name: string): string {
  const chars = [...name];
  return chars.length <= NAME_MOST ? name : chars.slice(0, NAME_MOST - 1).join("") + "…";
}

/** The order the models are listed in: the one in force first, then those used last (latest first), then the rest in the gateway's order. */
export function ordered(models: Model[], now: string, recent: string[]): Model[] {
  const out: Model[] = [];
  const take = (id: string) => {
    const m = models.find((x) => x.id === id);
    if (m && !out.some((x) => x.id === id)) out.push(m);
  };
  take(now);
  recent.forEach(take);
  models.forEach((m) => take(m.id));
  return out;
}

/** Notes that `id` was used last: first, once; no more than the menu can show are kept. */
export function remember(recent: string[], id: string): string[] {
  return [id, ...recent.filter((r) => r !== id)].slice(0, FIRST * 2);
}

function modelRow(m: Model, now: string): Row {
  const name = clip(m.id);
  return { kind: "model", id: m.id, name, tip: name === m.id ? "" : m.id, note: m.note, checked: m.id === now, enabled: m.enabled };
}

/** The menu for these models; `levels` is none while the model in force does not think (or offers no level but Default). */
export function build(models: Model[], now: string, recent: string[], levels?: Levels): Menu {
  const all = ordered(models, now, recent);
  if (all.length === 0) return { top: [{ kind: "empty", text: NO_MODELS }], more: [] };
  const top: Row[] = [];
  if (all.length > SEARCH_ABOVE) top.push({ kind: "search" });
  top.push(...all.slice(0, FIRST).map((m) => modelRow(m, now)));
  let more: Row[] = [];
  if (all.length > FIRST) {
    top.push({ kind: "line" }, { kind: "more", count: all.length - FIRST });
    more = all.slice(FIRST).map((m) => modelRow(m, now));
  }
  if (levels && levels.rows.length > 1) {
    top.push({ kind: "line" }, { kind: "heading", text: "Thinking" });
    for (const r of levels.rows) {
      top.push({ kind: "level", value: r.value, name: r.name, note: r.note, checked: r.value === levels.now || (levels.now === "" && r.value === "default") });
    }
  }
  return { top, more };
}

/** The models that match the words typed in the search field (each word in the name), in the list's order. */
export function found(models: Model[], now: string, recent: string[], typed: string): Row[] {
  const words = typed.toLowerCase().split(/\s+/).filter(Boolean);
  const rows = ordered(models, now, recent)
    .filter((m) => words.every((w) => m.id.toLowerCase().includes(w)))
    .map((m) => modelRow(m, now));
  return rows.length > 0 ? rows : [{ kind: "empty", text: "No match" }];
}

/** The models as the menu takes them: each with the one line the session says of it, and what was learned of its sight. */
export function modelsOf(ids: string[], now: string, infos: Info[]): Model[] {
  const all = now && !ids.includes(now) ? [now, ...ids] : ids;
  return all.map((id) => {
    const i = infos.find((x) => x.id === id);
    const said = i?.description?.trim() ? i.description.trim().split("\n")[0] : i?.loaded === false ? (i.on_request ? "Loads when asked" : "Not loaded now") : "";
    const sees = i?.vision_learned === undefined ? "" : i.vision_learned ? "Sees images" : "Cannot see images";
    const note = [said, sees].filter(Boolean).join(" · ");
    return { id, note, enabled: !i || i.loaded !== false || !!i.on_request };
  });
}

const capital = (s: string) => (s ? s[0].toUpperCase() + s.slice(1) : s);

/** The levels the model in force offers, Default first, by the model's own names for them; none while it does not think. */
export function levelsOf(model: string, infos: Info[], theirs: string[], now: string): Levels | undefined {
  const i = infos.find((x) => x.id === model);
  if (i && i.thinking === false) return undefined;
  const named = new Map((i?.levels ?? []).map((l) => [l.level, l.label || ""]));
  let values: string[];
  if (i?.levels) values = ["default", ...i.levels.map((l) => l.level).filter((l) => l !== "default")];
  else values = theirs.length > 0 ? theirs : ["default", "off", "low", "medium", "high", "xhigh"];
  if (now && !values.includes(now)) values = [...values, now];
  const name = (v: string) => named.get(v) || capital(v);
  const rows = values.map((v) => ({
    value: v,
    name: name(v),
    note: v === "default" && i?.default_thinking ? `Arena's default: ${name(i.default_thinking)}` : "",
  }));
  return { rows, now };
}
