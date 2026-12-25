// A newer Code Arena, as the driver knows it: what the page says of it (`state.update`, `update_checked`,
// `update_done`). The page installs nothing: the program that serves it does so by itself (`update.auto`), or is
// updated in a terminal.

/** `said`: the words, null when there is nothing to say; `key`: what they are of; `away`: what was put away. */
export type Newer = { said: string | null; key: string | null; away: string | null };

const NOTHING: Newer = { said: null, key: null, away: null };
export const noNewer = (): Newer => NOTHING;

/** What the page says after a driver message; the same object when nothing changes. */
export function newerAfter(now: Newer, m: any): Newer {
  let key: string | null = null;
  let said: string | null = null;
  const u = m?.type === "state" ? m.update : m?.type === "update_checked" ? m : null;
  if (m?.type === "update_done") {
    if (m.error || typeof m.version !== "string") return now;
    key = `installed ${m.version}`;
    said = typeof m.said === "string" ? m.said : installed(m.version);
  } else if (u && typeof u === "object") {
    if (typeof u.installed === "string") {
      key = `installed ${u.installed}`;
      said = installed(u.installed);
    } else if (u.available === true && u.alone !== true && typeof u.version === "string") {
      key = `out ${u.version}`;
      said = `Code Arena ${u.version} is out (this is ${u.current}).${typeof u.how === "string" ? ` ${u.how}` : ""}`;
    }
    // One in place stays said: a look finds the same version once more.
    if (now.key?.startsWith("installed ") && !key?.startsWith("installed ")) return now;
  } else return now;
  if (key === now.key || (key !== null && key === now.away)) return now;
  return { ...now, key, said };
}

/** Put away: not said again, until there is another. */
export const putAway = (now: Newer): Newer => ({ said: null, key: null, away: now.key });

const installed = (version: string) => `Code Arena ${version} is installed: restart to use it.`;
