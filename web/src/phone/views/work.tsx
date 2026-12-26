// The app's first screen: what waits for the person, what runs, what ended today. Its rows open their chat.
import { For, Show, createMemo } from "solid-js";
import { Codicon } from "../../icon";
import { app, goTab, goTo, list, openShell } from "../phone";
import { pcName, serves } from "../may";
import { type Row, groups } from "../rows";
import { moment } from "../when";
import { Head, IconButton, Nothing, RowView, Scroll, Waits, minute } from "./parts";
import { send } from "../../stream";

/** Which computer's work this is; with several, the way to another. */
export function Computer() {
  return (
    <Show when={app.computers.length > 1} fallback={<span class="ph-pc muted">{app.computer.known ? app.computer.name : app.arena.name}</span>}>
      <select class="ph-pc" aria-label="Computer" onChange={(e) => send({ type: "page_computer", id: e.currentTarget.value })}>
        <For each={app.computers}>{(c) => <option value={c.id} selected={c.shown}>{c.name}</option>}</For>
      </select>
    </Show>
  );
}

/** Said over a list that is the kept copy. */
export function Kept() {
  return (
    <Show when={list.old && list.at}>
      {(at) => <p class="ph-kept">What was seen last, from {moment(at(), minute())}</p>}
    </Show>
  );
}

function Group(props: { title: string; rows: Row[]; time: "lasts" | "clock"; ask?: boolean }) {
  return (
    <Show when={props.rows.length}>
      <section class="ph-group">
        <h2>{props.title} <span class="ph-count">{props.rows.length}</span></h2>
        <For each={props.rows}>{(r) => <RowView row={r} time={props.time} ask={props.ask} />}</For>
      </section>
    </Show>
  );
}

export function Work() {
  const g = createMemo(() => groups(list.rows, minute()));
  const none = () => !g().needs.length && !g().running.length && !g().finished.length;
  return (
    <>
      <Head title="Work">
        <Computer />
        <IconButton icon="search" label="Search" onClick={() => goTo({ at: "search" })} />
        <IconButton icon="settings-gear" label="Settings" onClick={() => openShell("settings")} />
      </Head>
      <Scroll pulls>
        <Kept />
        <Show when={list.there} fallback={<Waits words="Looking for your work" />}>
          <div classList={{ "ph-grey": list.old }}>
            <Group title="Needs you" rows={g().needs} time="lasts" ask />
            <Group title="Running" rows={g().running} time="lasts" />
            <Show when={none()}>
              <Nothing title="Nothing runs and nothing waits">
                {app.computer.known ? `What you begin here or on ${pcName(app)} shows up on this screen.` : "What you begin here shows up on this screen."}
              </Nothing>
              <div class="ph-center"><button type="button" class="primary" onClick={() => goTab("new")}>Start something new</button></div>
            </Show>
            <Group title="Finished today" rows={g().finished} time="clock" />
          </div>
        </Show>
        <Show when={!app.computer.known}>
          <button type="button" class="ph-link-row" onClick={() => openShell("pair")}>
            <Codicon name="add" /> <span>Connect a computer, to see its work here</span> <Codicon name="chevron-right" />
          </button>
        </Show>
        <Show when={serves(app, "flows")}>
          <button type="button" class="ph-link-row" onClick={() => goTo({ at: "schedules" })}>
            <Codicon name="calendar" /> <span>Schedules</span> <Codicon name="chevron-right" />
          </button>
        </Show>
        <Show when={app.newer}>
          {(v) => (
            <button type="button" class="ph-link-row" onClick={() => openShell("about")}>
              <Codicon name="refresh" /> <span>Version {v()} of this app is out</span> <Codicon name="chevron-right" />
            </button>
          )}
        </Show>
      </Scroll>
    </>
  );
}

