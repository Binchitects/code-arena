// Which view the page shows over the box (the panels of `panels-view.tsx`, the account's, the trust's), and the key
// this page gives the commands it sends, so that the view a command opens is opened here and not by another face.
import { createSignal } from "solid-js";
import type { PanelId } from "./panels.ts";

export const [panel, setPanel] = createSignal<{ id: PanelId; text?: string } | null>(null);

/** This page's own mark, said again by the driver in what answers a command of this page (`ui_action{key}`). */
export const pageKey = `page-${Math.random().toString(36).slice(2, 10)}`;

/** The panel shown, or closed when it is the one asked for again (a button that opens and closes). */
export function togglePanel(id: PanelId): void {
  setPanel(panel()?.id === id ? null : { id });
}
