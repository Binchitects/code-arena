// The rows of the theme picker, as the window's: following the system, the light themes, the dark ones, the high
// contrast ones, then the person's own.
import type { Named } from "./theme-store";

export type Row = { name?: string; label: string; group: string; about: string };

const KINDS: [string, (kind: string) => boolean][] = [
  ["light themes", (k) => k === "light"],
  ["dark themes", (k) => k === "dark"],
  ["high contrast themes", (k) => k.startsWith("hc")],
];
const GROUPS: [string, (t: Named) => boolean][] = [false, true].flatMap((own) =>
  KINDS.map(([label, is]): [string, (t: Named) => boolean] => [own ? `your ${label}` : label, (t) => !!t.from === own && is(t.kind)]),
);

/** The rows that have the words typed, each first of its group with the group's name. A row without a name follows
 * the system. */
export function themeRows(names: Named[], typed: string): Row[] {
  const all: Row[] = [{ label: "Follow the System", group: "", about: "the preferred dark or light theme" }];
  for (const [group, is] of GROUPS) for (const t of names.filter(is)) all.push({ name: t.name, label: t.name, group, about: "" });
  const q = typed.trim().toLowerCase();
  return q ? all.filter((r) => r.label.toLowerCase().includes(q)) : all;
}
