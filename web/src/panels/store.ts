// What the feature panels hold and how they talk to the driver. The panel is one view with a section at a time; it asks
// for a section's data when it opens on it, and the driver's own pushes (`settings`, `servers`, `plugins`...) keep it
// fresh. A reply is taken whatever `key` it has (the native views ask the same things).
import { createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { listen, onPanel, send, session } from "../stream.ts";
import { type Data, type Edit, type SectionId, KEY, editStep, editableFile, empty, memoryCheck, patchOf, requestsFor, sectionOf } from "./model.ts";

export const [panel, setPanel] = createStore<{ open: boolean; section: SectionId }>({ open: false, section: "settings" });
export const [data, setData] = createStore<Data>(empty());

/** Whether a file editor holds words that were not saved, and whether the person tried to leave them. */
export const [fileDirty, setFileDirty] = createSignal(false);
export const [leaveBlocked, setLeaveBlocked] = createSignal(false);

let edit: Edit = null;
let heard = false;

/** Asks the driver for a section's data; false while the page is away from it. */
export function refresh(section: SectionId = panel.section): boolean {
  let all = true;
  for (const r of requestsFor(section)) all = send(r) && all;
  return all;
}

/** A request of the panels, with their key; false while the page is away from the driver. */
export function ask(m: Record<string, unknown>, section: SectionId = panel.section): boolean {
  return send({ key: `${KEY}:${section}`, ...m });
}

/** The driver's message, as the panels take it (also for a test). */
export function take(m: any): void {
  const r = editStep(edit, m);
  edit = r.edit;
  if (r.send) send(r.send);
  const patch = patchOf(m, data);
  if (patch) for (const [k, v] of Object.entries(patch)) setData(k as keyof Data, reconcile(v as never));
  if (!panel.open) return;
  // What the person changed shows in the section it was changed in, with the driver's own words.
  if (m.type === "settings" && panel.section === "settings") refresh("settings");
  else if ((m.type === "skill_made" && !m.error) || (m.type === "skill_off" && panel.section === "skills")) refresh("skills");
  // The driver answers the built-in switch with `setting_kept` and `settings`, not with a skills push: ask again.
  else if (m.type === "setting_kept" && m.key === "skills.builtIn" && panel.section === "skills") refresh("skills");
}

function hear(): void {
  if (heard) return;
  heard = true;
  listen(take);
}

/** Opens the panel on a section (the last one when none is named, or a name it has not). */
export function openPanel(section?: string): void {
  hear();
  const id = section ? sectionOf(section) : null;
  if (id && id !== panel.section && blocked()) return;
  if (id) setPanel("section", id);
  setPanel("open", true);
  refresh();
}

/** Opens an editor on one of the person's files (the driver answers with `user_file`). */
export function openFile(name: string): boolean {
  if (!editableFile(name)) return false;
  setData("file", reconcile({ name, text: "", modified: 0, error: "", saved: false, loading: true }));
  return ask({ type: "user_file", name });
}

export function saveFile(name: string, text: string): boolean {
  if (!editableFile(name)) return false;
  if (data.file) setData("file", "saved", false);
  return ask({ type: "save_user", name, text });
}

export function closeFile(): void {
  setData("file", reconcile(null as never));
  setFileDirty(false);
  setLeaveBlocked(false);
}

/** Whether leaving now would drop unsaved words: it does not, and says so (the editor's own Close drops them, asked first). */
function blocked(): boolean {
  if (!fileDirty()) return false;
  setLeaveBlocked(true);
  return true;
}

export function closePanel(): void {
  if (blocked()) return;
  setPanel("open", false);
  closeFile();
}

export function chooseSection(id: SectionId): void {
  if (blocked()) return;
  setPanel("section", id);
  refresh(id);
}

/** What the person typed to change a memory: the new one kept first, the old one forgotten once the list says where it is. */
export function editMemory(old: string, text: string, project: boolean): string | null {
  const bad = memoryCheck(text);
  if (bad) return bad;
  edit = { old, text: text.trim(), project, stage: "remembering" };
  ask({ type: "memory_remember", text: text.trim(), project }, "memory");
  return null;
}

/** Whether the person is told a memory edit is under way. */
export function editing(): boolean {
  return edit !== null;
}

// The editor's commands ("Code Arena: Open Skills") open the panel on their section.
let wired = false;
export function wirePanelCommands(): void {
  if (wired) return;
  wired = true;
  onPanel((s) => openPanel(s));
}

/** Whether the page is connected to the driver (the panel's requests wait for it). */
export const connected = () => session.connected;

/** For a test: back to nothing. */
export function resetPanels(): void {
  edit = null;
  setFileDirty(false);
  setLeaveBlocked(false);
  setData(reconcile(empty()));
  setPanel({ open: false, section: "settings" });
}
