// The activity bar, as the window's: the primary side bar's views as icons, each to show, hide or drag; the window's
// other views of that side that this page opens over the chat (`places.ts`); and at the foot the terminal, the colour
// theme, the accounts and the settings.
import { For, Show } from "solid-js";
import { Codicon } from "./icon";
import { type Layout, type ViewId, VIEWS } from "./layout";
import { OVER_THE_CHAT } from "./places";
import { panel as shownPanel, togglePanel } from "./panel-store";
import type { PanelId } from "./panels";
import { openPanel } from "./panels/store";
import { openSchedules } from "./schedules-view";
import { pickerOpen, setPickerOpen } from "./theme-store";

/** What makes a part draggable, and what makes it a place to drop on (`coder.tsx`). */
type Handle = { draggable: boolean; onDragStart: (e: DragEvent) => void; onDragEnd: () => void; onContextMenu: (e: MouseEvent) => void };
type Drop = { onDragOver: (e: DragEvent) => void; onDrop: (e: DragEvent) => void };

type Item = { icon: string; title: string; keys?: string; on?: boolean; count?: number; open: () => void; more?: Handle & Drop };

function Button(props: Item) {
  // A count is said with the name, once.
  const said = () => (props.count ? `${props.title}, ${props.count}` : props.title);
  return (
    <button
      type="button"
      class="activity-item"
      classList={{ on: props.on }}
      title={props.keys ? `${props.title} (${props.keys})` : props.title}
      aria-label={said()}
      aria-pressed={props.on ?? false}
      onClick={() => props.open()}
      {...props.more}
    >
      <Codicon name={props.icon} />
      <Show when={props.count}>{(n) => <span class="activity-badge" aria-hidden="true">{n() > 99 ? "99+" : n()}</span>}</Show>
    </button>
  );
}

export function ActivityBar(props: {
  bench: Layout;
  /** Shows a view of the workbench, or hides it when it is the one shown. */
  toggle: (v: ViewId) => void;
  /** Makes the chat's view the one in sight: what opens over the box is seen there. */
  chat: () => void;
  counts: Partial<Record<ViewId, number>>;
  /** What drags a view's icon, and what takes one that is dropped. */
  handle: (v: ViewId) => Handle;
  drop: (index?: () => number) => Drop;
}) {
  const byTheBox = (id: PanelId) => ({
    on: shownPanel()?.id === id,
    open: () => {
      props.chat();
      togglePanel(id);
    },
  });
  // A section of the settings covers the page, this bar with it.
  const over = ({ place }: (typeof OVER_THE_CHAT)[number]) => {
    if ("panel" in place) return byTheBox(place.panel);
    if ("section" in place) return { open: () => openPanel(place.section) };
    return { open: openSchedules };
  };
  const isShown = (v: ViewId) => (["primary", "secondary", "panel"] as const).some((w) => props.bench.shown[w] && props.bench.active[w] === v);
  return (
    <nav class="activity" aria-label="Views" {...props.drop()}>
      <div class="activity-views">
        <For each={props.bench.primary}>
          {(v, i) => (
            <Button
              icon={VIEWS[v].icon}
              title={VIEWS[v].title}
              keys={VIEWS[v].keys}
              on={isShown(v)}
              count={props.counts[v]}
              open={() => props.toggle(v)}
              more={{ ...props.handle(v), ...props.drop(i) }}
            />
          )}
        </For>
        <For each={OVER_THE_CHAT}>{(o) => <Button icon={o.icon} title={o.title} {...over(o)} />}</For>
      </div>
      <div class="activity-foot">
        <Button icon="terminal" title="Toggle Terminal" keys={VIEWS.terminal.keys} on={isShown("terminal")} open={() => props.toggle("terminal")} />
        <Button icon="color-mode" title="Color Theme" keys="Ctrl+K Ctrl+T" on={pickerOpen()} open={() => setPickerOpen(!pickerOpen())} />
        <Button icon="account" title="Accounts" {...byTheBox("account")} />
        <Button icon="settings-gear" title="Manage" open={() => openPanel("settings")} />
      </div>
    </nav>
  );
}
