// Where each of the window's views is in the page, for those it has: a view of the workbench (`layout.ts`), a panel
// over the box (`panels.ts`), a section of the settings panel (`panels/model.ts`), or one of the three that open in
// the chat. The activity bar opens them from here. The window's other views are in `not-yet.ts`, with why.
import type { ViewId } from "./layout.ts";
import type { PanelId } from "./panels.ts";
import type { SectionId } from "./panels/model.ts";

export type Place = { view: ViewId } | { panel: PanelId } | { section: SectionId } | { chat: "context" | "metrics" | "schedules" };

/** By the view's id in the window. */
export const PLACES: Record<string, Place> = {
  files: { view: "files" },
  search: { view: "search" },
  changes: { view: "changes" },
  outline: { view: "outline" },
  agent: { view: "agent" },
  terminal: { view: "terminal" },
  sessions: { panel: "sessions" },
  projects: { panel: "projects" },
  tasks: { panel: "tasks" },
  memory: { section: "memory" },
  skills: { section: "skills" },
  automation: { chat: "schedules" },
  context: { chat: "context" },
  metrics: { chat: "metrics" },
};

/** What the activity bar opens over the chat: the window's other views of the side bar that the page has, called and
 * drawn as there and in its order. */
export const OVER_THE_CHAT: { title: string; icon: string; place: Exclude<Place, { view: ViewId }> }[] = [
  { title: "Sessions", icon: "history", place: { panel: "sessions" } },
  { title: "Memory", icon: "lightbulb", place: { section: "memory" } },
  { title: "Skills", icon: "wand", place: { section: "skills" } },
  { title: "Projects", icon: "project", place: { panel: "projects" } },
  { title: "Automation", icon: "calendar", place: { chat: "schedules" } },
];
