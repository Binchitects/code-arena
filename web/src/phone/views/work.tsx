// The app's first screen: what waits for the person, what runs, what ended today. Its rows open their chat.
import { For, type JSX, Show, createMemo } from "solid-js";
import { Codicon } from "../../icon";
import { app, goTab, goTo, list, openShell } from "../phone";
import { pcName, serves } from "../may";
import { type Row, groups, newest } from "../rows";
import { moment } from "../when";
import { Mark, RowView, Scroll, Section, TitleBar, Waits, minute } from "./parts";

/** Said over a list that is the kept copy. */
export function Kept() {
  return (
    <Show when={list.old && list.at}>
      {(at) => <p class="ph-kept">What was seen last, from {moment(at(), minute())}</p>}
    </Show>
  );
}

function Group(props: { title: string; rows: Row[]; time: "lasts" | "clock"; ask?: boolean; plain?: boolean }) {
  return (
    <Show when={props.rows.length}>
      <section class="ph-group">
        <Section title={props.title} count={props.plain ? undefined : props.rows.length} />
        <For each={props.rows}>{(r) => <RowView row={r} time={props.time} ask={props.ask} />}</For>
      </section>
    </Show>
  );
}

function LinkRow(props: { icon: string; onClick: () => void; children: JSX.Element }) {
  return (
    <button type="button" class="ph-link-row" onClick={props.onClick}>
      <Codicon name={props.icon} /> <span>{props.children}</span> <Codicon name="chevron-right" />
    </button>
  );
}

export function Work() {
  const g = createMemo(() => groups(list.rows, minute()));
  const none = () => !g().needs.length && !g().running.length && !g().finished.length;
  const empty = () => list.there && none();
  return (
    <>
      <TitleBar name="Work" computers />
      <Scroll pulls class={empty() ? "ph-bare" : ""}>
        <Kept />
        <Show when={list.there} fallback={<Waits words="Looking for your work" />}>
          {/* A walk through the app knows the kept copy by this name. */}
          <div class="ph-list" classList={{ "ph-grey": list.old }}>
            <Group title="Needs you" rows={g().needs} time="lasts" ask />
            <Group title="Running" rows={g().running} time="lasts" />
            <Show when={none()}>
              <div class="ph-empty">
                <Mark />
                <h2>Nothing runs and nothing waits</h2>
                <p>{app.computer.known ? `What you begin here or on ${pcName(app)} shows up on this screen.` : "What you begin here shows up on this screen."}</p>
                <button type="button" class="primary" onClick={() => goTab("new")}>Start something new</button>
                <Show when={serves(app, "flows")}><button type="button" onClick={() => goTo({ at: "schedules" })}>Schedules</button></Show>
              </div>
              <Group title="Go on with" rows={newest(list.rows, 3)} time="lasts" plain />
            </Show>
            <Group title="Finished today" rows={g().finished} time="clock" />
          </div>
        </Show>
        <div class="ph-links">
          <Show when={!app.computer.known}><LinkRow icon="add" onClick={() => openShell("pair")}>Connect a computer, to see its work here</LinkRow></Show>
          <Show when={serves(app, "flows") && !empty()}><LinkRow icon="calendar" onClick={() => goTo({ at: "schedules" })}>Schedules</LinkRow></Show>
          <Show when={app.newer}>{(v) => <LinkRow icon="refresh" onClick={() => openShell("about")}>Version {v()} of this app is out</LinkRow>}</Show>
        </div>
      </Scroll>
    </>
  );
}
