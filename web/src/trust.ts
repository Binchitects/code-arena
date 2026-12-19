// What the page asks the person to trust, with no page in it: the folder (its formatters, servers, tasks and project
// tools: `trust`, `trust_set`), the project's own hooks and the scripts they run (`hooks`, `hooks_trust{digest}`),
// and the plugins whose hooks and servers wait until trusted as they are (`plugins` items' `trust` and `hash`).
// `trust-view.tsx` draws it. Nothing here trusts anything: only a button the person presses sends a trust. The folder is
// not asked about on its own (the owner decides whether and how the editor asks); the Restricted Mode note offers the question.

export type FolderTrust = { folder: string; trusted: boolean; asked: boolean };

export function folderTrustOf(m: unknown): FolderTrust | null {
  const x = (m ?? {}) as { folder?: unknown; trusted?: unknown; asked?: unknown };
  if (typeof x.folder !== "string") return null;
  return { folder: x.folder, trusted: x.trusted === true, asked: x.asked === true };
}

/** Whether the folder is in Restricted Mode (none of its own programs run): answered, and not trusted. */
export function restricted(t: FolderTrust | null): boolean {
  return t !== null && !t.trusted;
}

/** The answer for the folder; `parent`: for the folder it is in, so that its neighbours are answered too. */
export const trustSet = (trusted: boolean, parent = false): Record<string, unknown> => (parent ? { type: "trust_set", trusted, parent: true } : { type: "trust_set", trusted });

/** The folder's parent, by name, for the words of the checkbox ("" when it has none). */
export function parentName(folder: string): string {
  const parts = folder.replace(/[\\/]+$/, "").split(/[\\/]/).filter(Boolean);
  return parts.length >= 2 ? parts[parts.length - 2] : "";
}

/** A refusal the driver says with `kind: "not_trusted"` (a formatter, a server, a task, a git filter), and its words. */
export function refusalOf(m: unknown): { text: string } | null {
  const x = (m ?? {}) as { kind?: unknown; error?: unknown; reason?: unknown };
  if (x.kind !== "not_trusted") return null;
  const why = typeof x.error === "string" ? x.error : typeof x.reason === "string" ? x.reason : "";
  return { text: why || "Something of this folder's own was held back because the folder is not trusted." };
}

export type HookRow = { event: string; command: string; from: string };

/** The project's hooks that wait, with the name that says which they are (`hooks_trust` trusts only those). */
export type HooksPending = { rows: HookRow[]; digest: string };

const rowOf = (r: unknown): HookRow | null => {
  const x = (r ?? {}) as Record<string, unknown>;
  if (typeof x.event !== "string" || typeof x.command !== "string") return null;
  return { event: x.event, command: x.command, from: typeof x.from === "string" ? x.from : "" };
};

/** The hooks a `hooks` reply says wait for trust; none when they run, or the project has none, or no name came with them. */
export function hooksPendingOf(m: unknown): HooksPending | null {
  const x = (m ?? {}) as { type?: unknown; waiting?: unknown; digest?: unknown };
  if (x.type !== "hooks" || !Array.isArray(x.waiting) || typeof x.digest !== "string" || !x.digest) return null;
  const rows = x.waiting.map(rowOf).filter((r): r is HookRow => r !== null);
  return rows.length ? { rows, digest: x.digest } : null;
}

/** The script rows (`event: "script"`: a path and its hash) apart from the hooks themselves. */
export function splitHooks(p: HooksPending): { hooks: HookRow[]; scripts: HookRow[] } {
  return { hooks: p.rows.filter((r) => r.event !== "script"), scripts: p.rows.filter((r) => r.event === "script") };
}

/** The line that trusts exactly the hooks that were shown: it names them by the digest they were listed with. */
export const hooksTrustMessage = (p: HooksPending): Record<string, unknown> => ({ type: "hooks_trust", digest: p.digest });

export type PluginPending = { name: string; version: string; trust: "never" | "changed"; hash: string; hooks: boolean; servers: { name: string; run: string }[] };

/** The enabled plugins whose hooks or servers wait because the plugin is not as it was trusted. */
export function pluginsPendingOf(m: unknown): PluginPending[] {
  const x = (m ?? {}) as { type?: unknown; items?: unknown };
  if (x.type !== "plugins" || !Array.isArray(x.items)) return [];
  const out: PluginPending[] = [];
  for (const i of x.items) {
    const p = (i ?? {}) as Record<string, unknown>;
    if (typeof p.name !== "string" || p.on !== true || (p.trust !== "never" && p.trust !== "changed")) continue;
    const servers = (Array.isArray(p.servers) ? p.servers : []).flatMap((s) => {
      const r = (s ?? {}) as Record<string, unknown>;
      return typeof r.name === "string" ? [{ name: r.name, run: typeof r.run === "string" ? r.run : "" }] : [];
    });
    // Only what runs is held back: skills, commands and sub-agents are text the model reads.
    if (p.hooks !== true && servers.length === 0) continue;
    out.push({ name: p.name, version: typeof p.version === "string" ? p.version : "", trust: p.trust, hash: typeof p.hash === "string" ? p.hash : "", hooks: p.hooks === true, servers });
  }
  return out;
}

/** Enabling a plugin trusts it; with `hash`, only if its folder is still the one that was shown (the driver says if not). */
export const pluginTrustMessage = (name: string, hash = ""): Record<string, unknown> => (hash ? { type: "plugin_set", name, on: true, hash } : { type: "plugin_set", name, on: true });

/** What says a thing was shown and put off: the hooks by their digest, a plugin by its name and hash. */
export const hooksKey = (p: HooksPending): string => `hooks:${p.digest}`;
export const pluginKey = (p: PluginPending): string => `plugin:${p.name}:${p.hash}`;

/** The first thing to ask about, in the order the person meets them: the folder, its hooks, then plugins. */
export type Ask = { kind: "folder"; why: string } | { kind: "hooks"; hooks: HooksPending } | { kind: "plugins"; plugins: PluginPending[] };

export function nextAsk(o: { folder: string | null; hooks: HooksPending | null; plugins: PluginPending[]; put_off: ReadonlySet<string> }): Ask | null {
  if (o.folder !== null) return { kind: "folder", why: o.folder };
  if (o.hooks && !o.put_off.has(hooksKey(o.hooks))) return { kind: "hooks", hooks: o.hooks };
  const plugins = o.plugins.filter((p) => !o.put_off.has(pluginKey(p)));
  return plugins.length ? { kind: "plugins", plugins } : null;
}

/** The words of the folder question, as the native window asks it. */
export const FOLDER_QUESTION = "Do you trust the authors of the files in this folder?";
export const FOLDER_DETAIL =
  "Code Arena provides features that may automatically run files in this folder: its formatters, language servers, tasks, debuggers, notebook kernels and project tools. " +
  "If you don't trust the authors of these files, continue in Restricted Mode: you can still browse and edit them, and nothing of theirs runs.";
