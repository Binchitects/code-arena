// The Settings section: every setting the driver lists, grouped by section and searched by words, as VS Code's settings
// editor does. A change is kept on change or when the field is left, never per keystroke; the driver may refuse it
// (a setting locked by the edition or by an organization, a value out of range), and its words are shown under it.
import { For, Show, createMemo, createSignal } from "solid-js";
import { type Entry, type Layer, decide, editable, groupSettings, inputText, layerAllowed, modified, say, setRequest, shown, sourceWords, titleOf } from "./model";
import { Glyph } from "../glyph";
import { Icon } from "./icon";
import { ask, data } from "./store";
import { Said } from "./parts";
import { FileEditor } from "./editor";

const [query, setQuery] = createSignal("");
const [layer, setLayer] = createSignal<Layer>("user");
const [editing, setEditing] = createSignal(false);
const [opened, setOpened] = createSignal<Record<string, boolean>>({});

function Field(props: { e: Entry }) {
  const e = () => props.e;
  const [problem, setProblem] = createSignal("");
  const value = () => shown(e(), layer());
  const keep = (v: unknown) => {
    if (!ask(setRequest(e().key, v, layer()), "settings")) setProblem("Not connected to Code Arena: nothing was kept.");
  };
  // What a control shows is the setting's value in force: one the driver did not take goes back to it.
  const back = (el: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement) => {
    if (el instanceof HTMLInputElement && el.type === "checkbox") el.checked = value() === true;
    else el.value = inputText(e(), value());
  };
  const commit = (el: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement) => {
    const d = decide(e(), value(), el.value);
    if (d.do === "error") return setProblem(d.error);
    setProblem("");
    if (d.do === "send") {
      keep(d.value);
      back(el);
    }
  };
  const id = () => `pn-set-${e().key}`;
  return (
    <div class="pn-field">
      <Show when={e().kind === "bool"}>
        <input id={id()} type="checkbox" checked={value() === true} disabled={!editable(e())} onChange={(ev) => { keep(ev.currentTarget.checked); back(ev.currentTarget); }} />
      </Show>
      <Show when={e().kind === "enum" || e().kind === "bool_or"}>
        <select
          id={id()}
          disabled={!editable(e())}
          value={inputText(e(), value())}
          onChange={(ev) => commit(ev.currentTarget)}
        >
          <Show when={e().kind === "bool_or"}>
            <option value="true">on</option>
            <option value="false">off</option>
          </Show>
          <For each={e().enum ?? []}>{(w) => <option value={w}>{w}</option>}</For>
        </select>
      </Show>
      <Show when={e().kind === "integer" || e().kind === "number"}>
        <input
          id={id()}
          type="number"
          min={e().min ?? undefined}
          max={e().max ?? undefined}
          disabled={!editable(e())}
          value={inputText(e(), value())}
          onChange={(ev) => commit(ev.currentTarget)}
        />
      </Show>
      <Show when={e().kind === "string"}>
        <input
          id={id()}
          type="text"
          disabled={!editable(e())}
          value={inputText(e(), value())}
          onChange={(ev) => commit(ev.currentTarget)}
        />
      </Show>
      <Show when={e().kind === "string_list" || e().kind === "number_list"}>
        <textarea
          id={id()}
          rows={3}
          disabled={!editable(e())}
          value={inputText(e(), value())}
          onChange={(ev) => commit(ev.currentTarget)}
        />
      </Show>
      <Show when={e().kind === "object"}>
        <button class="vs-button secondary" onClick={() => setEditing(true)}>
          Edit in settings.json
        </button>
      </Show>
      <Show when={problem()}>
        <p class="pn-error" role="alert">{problem()}</p>
      </Show>
    </div>
  );
}

function Setting(props: { e: Entry }) {
  const e = () => props.e;
  const said = () => (data.setting?.key === e().key && !data.setting.ok ? data.setting.error : "");
  const here = () => Object.prototype.hasOwnProperty.call(e().written, layer());
  return (
    <li class="pn-setting" classList={{ modified: modified(e()) }}>
      <label class="pn-key" for={`pn-set-${e().key}`} title={e().key}>
        <Show when={titleOf(e().key)[0]}>{(of) => <span class="pn-of">{of()}: </span>}</Show>
        {titleOf(e().key)[1]}
        <Show when={modified(e())}>
          <span class="pn-dot" title={`Set in ${e().in.join(" and ")}`} aria-label="Changed from its default" />
        </Show>
      </label>
      <p class="pn-muted">{e().description}</p>
      <Show when={e().locked}>
        <p class="pn-warn">
          <Icon name="warning" /> {e().locked}
        </p>
      </Show>
      <Show when={!layerAllowed(e(), layer())}>
        <p class="pn-muted">This one is yours alone: a project's settings cannot hold it.</p>
      </Show>
      <Show when={layerAllowed(e(), layer())}>
        <Field e={e()} />
      </Show>
      <p class="pn-muted">
        <code>{e().key}</code> · In force: {say(e().value)} (from {sourceWords(e().source)}). Default: {say(e().default)}.
        <Show when={e().env}> Variable: {e().env}.</Show>
      </p>
      <Show when={said()}>
        <p class="pn-error" role="alert">{said()}</p>
      </Show>
      <Show when={here() && editable(e())}>
        <button class="pn-link" onClick={() => ask(setRequest(e().key, null, layer()), "settings")}>
          Reset to default
        </button>
      </Show>
    </li>
  );
}

export function SettingsSection() {
  const groups = createMemo(() => groupSettings(data.settings.entries, query()));
  const count = () => groups().reduce((n, g) => n + g.entries.length, 0);
  return (
    <Show
      when={!editing()}
      fallback={
        <FileEditor
          name="settings.json"
          title="settings.json"
          hint="Your own settings file. Hooks, MCP servers and other settings that are not a single value are written here."
          onClose={() => setEditing(false)}
        />
      }
    >
      <div class="pn-tools">
        <label class="pn-search">
          <Icon name="search" />
          <input type="search" placeholder="Search settings" aria-label="Search settings" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
        </label>
        <div class="pn-tabs" role="tablist" aria-label="Whose settings">
          <button role="tab" aria-selected={layer() === "user"} classList={{ on: layer() === "user" }} onClick={() => setLayer("user")}>
            User
          </button>
          <button role="tab" aria-selected={layer() === "project"} classList={{ on: layer() === "project" }} onClick={() => setLayer("project")}>
            This project
          </button>
        </div>
        <button class="vs-button secondary" onClick={() => setEditing(true)}>
          Edit settings.json
        </button>
      </div>
      <Said of={["set_setting"]} />
      <Show when={data.settings.problems.length}>
        <p class="pn-warn" role="status">
          <Icon name="warning" /> {data.settings.problems.length} setting{data.settings.problems.length === 1 ? "" : "s"} in your files could not be taken: {data.settings.problems.join("; ")}
        </p>
      </Show>
      <Show when={data.settings.known} fallback={<p class="pn-muted">Loading the settings…</p>}>
        <p class="pn-muted" role="status">{count()} setting{count() === 1 ? "" : "s"}{query() ? " match" : ""}.</p>
        <For each={groups()}>
          {(g, i) => {
            // The first part is open: a page of closed ones shows no setting at all.
            const open = () => !!query().trim() || (opened()[g.section] ?? i() === 0);
            return (
              <section class="pn-group">
                <h3>
                  <button aria-expanded={open()} onClick={() => setOpened({ ...opened(), [g.section]: !open() })}>
                    <span class="pn-chev"><Glyph c={open() ? "▾" : "▸"} /></span>
                    {g.section} <span class="pn-muted">({g.entries.length})</span>
                  </button>
                </h3>
                <Show when={open()}>
                  <ul class="pn-list">
                    <For each={g.entries}>{(e) => <Setting e={e} />}</For>
                  </ul>
                </Show>
              </section>
            );
          }}
        </For>
      </Show>
    </Show>
  );
}
