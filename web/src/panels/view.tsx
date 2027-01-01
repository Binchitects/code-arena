// The feature panels as one view, "Code Arena" settings: a list of sections (Settings, Skills, Memory, Hooks, Plugins,
// Providers and Accounts, MCP servers, Permissions), one shown at a time. It opens from the footer's More menu and, in
// VS Code, from the commands "Code Arena: Open Settings" and the others. It is made only while it is open.
import { For, Match, Show, Switch, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { setPanel as setView } from "../panel-store";
import { session } from "../stream";
import "./panels.css";
import { FOCUSABLE, menuStep, trapStep } from "./a11y";
import { Icon } from "./icon";
import { SECTIONS, type SectionId } from "./model";
import { PermissionsSection, PluginsSection, HooksSection, MemorySection, ProvidersSection, ServersSection, SkillsSection } from "./sections";
import { SettingsSection } from "./settings-view";
import { chooseSection, closePanel, leaveBlocked, openPanel, panel, refresh } from "./store";

/** What the panel gives focus back to when it closes: the button it was opened from, else what had focus before it. */
let opener: HTMLElement | null = null;

/** The footer's More button: a menu that opens the panel on a section. */
export function MoreButton() {
  const [open, setOpen] = createSignal(false);
  let root!: HTMLSpanElement;
  let button!: HTMLButtonElement;
  let menu: HTMLDivElement | undefined;
  const items = () => (menu ? [...menu.querySelectorAll<HTMLElement>('[role="menuitem"]')] : []);
  const focusItem = (i: number) => items()[i]?.focus();
  // Opened from the keyboard or the mouse, the menu takes focus at its first item.
  createEffect(() => {
    if (open()) queueMicrotask(() => focusItem(0));
  });
  const close = (back: boolean) => {
    setOpen(false);
    if (back) button.focus();
  };
  onMount(() => {
    const away = (e: MouseEvent) => {
      if (open() && !root.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", away);
    onCleanup(() => window.removeEventListener("mousedown", away));
  });
  const choose = (id: SectionId) => {
    setOpen(false);
    // The panel gives focus back to the button it was opened from.
    opener = button;
    openPanel(id);
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") return open() && (e.preventDefault(), close(true));
    if (!open()) return;
    if (e.key === "Tab") return close(false);
    const at = items().indexOf(document.activeElement as HTMLElement);
    const to = menuStep(e.key, at, items().length);
    if (to !== null) {
      e.preventDefault();
      focusItem(to);
    }
  };
  return (
    <span class="pn-more" ref={root} onKeyDown={onKey}>
      <button ref={button} class="quiet small" title="More: settings, skills, memory and the rest" aria-label="More" aria-haspopup="menu" aria-expanded={open()} onClick={() => setOpen(!open())} onKeyDown={(e) => { if (e.key === "ArrowDown" && !open()) { e.preventDefault(); setOpen(true); } }}>
        <Icon name="more" />
      </button>
      <Show when={open()}>
        <div class="menu pn-menu" role="menu" aria-label="More" ref={menu}>
          <For each={SECTIONS}>
            {(s) => (
              <button role="menuitem" onClick={() => choose(s.id)}>
                <Icon name={s.icon} /> {s.title}
              </button>
            )}
          </For>
          <button role="menuitem" onClick={() => { setOpen(false); setView({ id: "backlog" }); }}>
            <Icon name="book" /> Backlog
          </button>
          <button role="menuitem" onClick={() => { setOpen(false); setView({ id: "job" }); }}>
            <Icon name="check" /> Jobs
          </button>
        </div>
      </Show>
    </span>
  );
}

function Body() {
  return (
    <Switch>
      <Match when={panel.section === "settings"}><SettingsSection /></Match>
      <Match when={panel.section === "skills"}><SkillsSection /></Match>
      <Match when={panel.section === "memory"}><MemorySection /></Match>
      <Match when={panel.section === "hooks"}><HooksSection /></Match>
      <Match when={panel.section === "plugins"}><PluginsSection /></Match>
      <Match when={panel.section === "providers"}><ProvidersSection /></Match>
      <Match when={panel.section === "servers"}><ServersSection /></Match>
      <Match when={panel.section === "permissions"}><PermissionsSection /></Match>
    </Switch>
  );
}

function View() {
  let root!: HTMLDivElement;
  let nav!: HTMLDivElement;
  onMount(() => {
    const from = opener ?? (document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null);
    opener = null;
    root.focus();
    // Closed: focus goes back to where the person was (if it is still on the page).
    onCleanup(() => {
      if (from?.isConnected) from.focus();
    });
  });
  // Tab stays inside the dialog: the page behind it is not reached while it is open.
  const trap = (e: KeyboardEvent) => {
    if (e.key !== "Tab") return;
    const list = [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null || el === document.activeElement);
    const to = trapStep(list.indexOf(document.activeElement as HTMLElement), list.length, e.shiftKey);
    e.preventDefault();
    if (to < 0) root.focus();
    else list[to]!.focus();
  };
  // Asked again once the page is connected (it may have been opened before).
  createEffect(() => {
    if (session.connected) refresh();
  });
  // In a narrow page the sections are a row that scrolls: the chosen one is in sight.
  createEffect(() => {
    void panel.section;
    queueMicrotask(() => nav.querySelector(".on")?.scrollIntoView({ block: "nearest", inline: "nearest" }));
  });
  const about = () => SECTIONS.find((s) => s.id === panel.section);
  return (
    <div class="pn-view" ref={root} tabindex="-1" role="dialog" aria-modal="true" aria-label="Code Arena settings" onKeyDown={(e) => {
      if (e.key === "Tab") trap(e);
      else if (e.key === "Escape" && !(e.target as HTMLElement).closest("select, input, textarea")) closePanel();
    }}>
      <header class="pn-head">
        <button class="pn-icon" title="Back to the chat" aria-label="Back to the chat" onClick={closePanel}><Icon name="back" /></button>
        <Show when={import.meta.env.MODE !== "vscode"}><img class="pn-logo" src={`${import.meta.env.BASE_URL}favicon.svg`} alt="" /></Show>
        <h2>Code Arena</h2>
        <span class="pn-grow" />
        <button class="pn-icon" title="Ask again" aria-label="Refresh" onClick={() => refresh()}><Icon name="refresh" /></button>
      </header>
      <div class="pn-nav" role="tablist" aria-label="Sections" ref={nav}>
        <For each={SECTIONS}>
          {(s) => (
            <button role="tab" aria-selected={panel.section === s.id} classList={{ on: panel.section === s.id }} onClick={() => chooseSection(s.id)}>
              <Icon name={s.icon} /> {s.title}
            </button>
          )}
        </For>
      </div>
      <main class="pn-body" role="tabpanel" aria-label={about()?.title}>
        <h2>{about()?.title}</h2>
        <p class="pn-muted">{about()?.about}</p>
        <Show when={leaveBlocked()}>
          <p class="pn-warn" role="alert">The file has changes that are not saved. Save it, or close the editor (it asks first).</p>
        </Show>
        <Show when={!session.connected}><p class="pn-warn" role="status">Not connected to Code Arena: the lists come when it is.</p></Show>
        <Body />
      </main>
    </div>
  );
}

/** The view, over the page, while it is open. */
export function PanelsHost() {
  return (
    <Show when={panel.open}>
      <View />
    </Show>
  );
}
