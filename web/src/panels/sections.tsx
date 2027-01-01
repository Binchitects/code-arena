// The sections that are lists: Skills, Memory, Hooks, Plugins, Providers and Accounts, MCP servers and Permissions.
// Each draws what `store.ts` holds and sends the driver's own messages; none keeps a secret (a provider's key lives in
// the field until it is sent, then the field is emptied).
import { For, Show, createSignal } from "solid-js";
import { ask as toEditor, vscode } from "../stream";
import { toHost } from "../host";
import { Glyph } from "../glyph";
import { Icon } from "./icon";
import { FileEditor } from "./editor";
import { Said, Sure } from "./parts";
import {
  type MemoryItem,
  type Skill,
  installWarning,
  keyWords,
  memoryCheck,
  partsOf,
  projectPathOf,
  providerProblem,
  providerRequest,
  serverState,
  skillNameProblem,
  switchMessages,
  userFileOf,
  waitingLines,
  whereWords,
} from "./model";
import { ask, data, editMemory } from "./store";

const OFFLINE = "Not connected to Code Arena: nothing was sent.";

function Empty(props: { known: boolean; none: string }) {
  return <p class="pn-muted">{props.known ? props.none : "Loading…"}</p>;
}

// --- Skills ---------------------------------------------------------------------------------------------------

export function SkillsSection() {
  const [editing, setEditing] = createSignal<{ file: string; title: string } | null>(null);
  const [name, setName] = createSignal("");
  const [scope, setScope] = createSignal("project");
  const [problem, setProblem] = createSignal("");
  const make = () => {
    const bad = skillNameProblem(name());
    setProblem(bad ?? "");
    if (bad) return;
    if (!ask({ type: "skill_new", name: name().trim(), scope: scope() }, "skills")) setProblem(OFFLINE);
  };
  const edit = (s: Skill) => {
    const user = userFileOf(s);
    const project = projectPathOf(s);
    if (user) setEditing({ file: user, title: `${s.name} (SKILL.md)` });
    else if (project && vscode) toEditor(toHost.openFromTop(project));
  };
  return (
    <Show
      when={!editing()}
      fallback={<FileEditor name={editing()!.file} title={editing()!.title} hint="What the model reads when it uses this skill. A change reaches the next message." onClose={() => setEditing(null)} />}
    >
      <form class="pn-form" onSubmit={(e) => { e.preventDefault(); make(); }}>
        <strong>New skill</strong>
        <div class="pn-row">
          <input type="text" aria-label="Skill name" placeholder="name-of-skill" value={name()} onInput={(e) => setName(e.currentTarget.value)} />
          <select aria-label="Where the skill is kept" value={scope()} onChange={(e) => setScope(e.currentTarget.value)}>
            <option value="project">This project</option>
            <option value="yours">Yours</option>
            <Show when={data.skills.can_arena}>
              <option value="arena">Arena</option>
            </Show>
          </select>
          <button class="vs-button" type="submit">Create</button>
        </div>
        <Show when={problem()}><p class="pn-error" role="alert">{problem()}</p></Show>
        <Show when={data.made}>
          {(m) => (
            <Show when={m().error} fallback={
              <p class="pn-ok" role="status">
                Made {m().name}.
                <Show when={m().open}>
                  {" "}
                  <button class="pn-link" onClick={() => edit({ name: m().name, description: "", origin: "", open: m().open })}>Edit it</button>
                </Show>
              </p>
            }>
              <p class="pn-error" role="alert">{m().error}</p>
            </Show>
          )}
        </Show>
      </form>
      <Show when={data.skills.known}>
        <label class="pn-switch">
          <input
            type="checkbox"
            checked={data.skills.builtin}
            onChange={(e) => { ask({ type: "set_setting", key: "skills.builtIn", value: e.currentTarget.checked, where: "user" }, "skills"); e.currentTarget.checked = data.skills.builtin; }}
          />
          <span>Use the skills that come with Code Arena</span>
        </label>
        <Said of={["set_setting", "skill_off"]} />
      </Show>
      <Show when={data.skills.known && data.skills.groups.length} fallback={<Empty known={data.skills.known} none="No skills." />}>
        <For each={data.skills.groups}>
          {(g) => (
            <section class="pn-group">
              <h3>{g.title} <span class="pn-muted">({g.skills.length})</span></h3>
              <ul class="pn-list">
                <For each={g.skills}>
                  {(s) => (
                    <li class="pn-item">
                      <div class="pn-row">
                        <strong class="pn-grow">{s.name}</strong>
                        <label class="pn-switch" title={s.off ? `${s.name} is off: the model does not know it` : `Turn ${s.name} off`}>
                          <input
                            type="checkbox"
                            aria-label={`Use ${s.name}`}
                            checked={!s.off}
                            onChange={(e) => {
                              const on = e.currentTarget.checked;
                              for (const m of switchMessages(s, g.id, on)) ask(m, "skills");
                              // Drawn as it is kept: the list comes again, and a refused change puts it back.
                              e.currentTarget.checked = !s.off;
                            }}
                          />
                          <span>{s.off ? "Off" : "On"}</span>
                        </label>
                        <Show when={userFileOf(s) || (projectPathOf(s) && vscode)}>
                          <button class="pn-icon" title={`Edit ${s.name}`} aria-label={`Edit ${s.name}`} onClick={() => edit(s)}>
                            <Icon name="edit" />
                          </button>
                        </Show>
                      </div>
                      <p class="pn-muted">{s.description}</p>
                      <Show when={s.origin}><p class="pn-muted">{s.origin}</p></Show>
                      <Show when={projectPathOf(s) && !vscode}><p class="pn-muted">Edit {projectPathOf(s)} in the Coding face.</p></Show>
                    </li>
                  )}
                </For>
              </ul>
            </section>
          )}
        </For>
      </Show>
    </Show>
  );
}

// --- Memory ---------------------------------------------------------------------------------------------------

function MemoryRow(props: { item: MemoryItem }) {
  const [text, setText] = createSignal<string | null>(null);
  const [problem, setProblem] = createSignal("");
  const i = () => props.item;
  return (
    <li class="pn-item">
      <Show
        when={text() === null}
        fallback={
          <div class="pn-form">
            <textarea aria-label="The memory" rows={3} value={text() ?? ""} onInput={(e) => setText(e.currentTarget.value)} />
            <Show when={problem()}><p class="pn-error" role="alert">{problem()}</p></Show>
            <div class="pn-row">
              <button
                class="vs-button"
                onClick={() => {
                  const bad = editMemory(i().text, text() ?? "", i().where === "project");
                  setProblem(bad ?? "");
                  if (!bad) setText(null);
                }}
              >
                Save
              </button>
              <button class="vs-button secondary" onClick={() => setText(null)}>Cancel</button>
            </div>
          </div>
        }
      >
        <p class="pn-memory">{i().text}</p>
        <div class="pn-row">
          <span class="pn-badge">{whereWords(i().where)}</span>
          <Show when={i().pinned}><span class="pn-badge">Pinned</span></Show>
          <span class="pn-grow" />
          <Show when={i().own}>
            <button class="pn-icon" title="Edit" aria-label="Edit this memory" onClick={() => setText(i().text)}><Icon name="edit" /></button>
            <Sure label="Forget" sure="Forget it" danger warning="Forget this for good?" onYes={() => ask({ type: "memory_forget", n: i().n, text: i().text }, "memory")} />
          </Show>
        </div>
      </Show>
    </li>
  );
}

export function MemorySection() {
  const [text, setText] = createSignal("");
  const [project, setProject] = createSignal(true);
  const [problem, setProblem] = createSignal("");
  const keep = () => {
    const bad = memoryCheck(text());
    setProblem(bad ?? "");
    if (bad) return;
    if (ask({ type: "memory_remember", text: text().trim(), project: project() }, "memory")) setText("");
    else setProblem(OFFLINE);
  };
  return (
    <>
      <Show when={data.memory.known}>
        <p class="pn-muted" role="status">
          {data.memory.denied ? "Memory is not allowed by your organization." : data.memory.online ? "Kept in Arena." : "Kept on this computer."}
        </p>
      </Show>
      <form class="pn-form" onSubmit={(e) => { e.preventDefault(); keep(); }}>
        <strong>Remember</strong>
        <textarea aria-label="What to remember" rows={2} placeholder="Something Code Arena should keep in mind" value={text()} onInput={(e) => setText(e.currentTarget.value)} />
        <div class="pn-row">
          <select aria-label="For" value={project() ? "project" : "yours"} onChange={(e) => setProject(e.currentTarget.value === "project")}>
            <option value="project">This project</option>
            <option value="yours">Yours</option>
          </select>
          <span class="pn-muted pn-grow">{[...text()].length}/500</span>
          <button class="vs-button" type="submit">Remember</button>
        </div>
        <Show when={problem()}><p class="pn-error" role="alert">{problem()}</p></Show>
      </form>
      <Said of={["memory_remember", "memory_forget"]} />
      <Show when={data.memory.known && data.memory.items.length} fallback={<Empty known={data.memory.known} none="Nothing is remembered yet." />}>
        <ul class="pn-list">
          <For each={data.memory.items}>{(i) => <MemoryRow item={i} />}</For>
        </ul>
      </Show>
      <Show when={data.memory.notebook}>
        <details class="pn-notebook">
          <summary><span class="pn-chev"><Glyph c="▸" /></span> The project's notebook</summary>
          <pre>{data.memory.notebook}</pre>
        </details>
      </Show>
    </>
  );
}

// --- Hooks ----------------------------------------------------------------------------------------------------

export function HooksSection() {
  const [editing, setEditing] = createSignal(false);
  return (
    <Show
      when={!editing()}
      fallback={<FileEditor name="settings.json" title="settings.json" hint="Hooks are written under the key hooks of your settings.json (or the project's own file)." onClose={() => setEditing(false)} />}
    >
      <div class="pn-row">
        <span class="pn-grow pn-muted">Hooks run commands at set points of a turn.</span>
        <button class="vs-button secondary" onClick={() => setEditing(true)}>Edit settings.json</button>
      </div>
      <Show when={data.hooks.waiting.length}>
        <div class="pn-callout" role="status">
          <p><Icon name="warning" /> This project has {data.hooks.waiting.length} hook{data.hooks.waiting.length === 1 ? "" : "s"} that do not run until you trust them.</p>
          <Sure
            label="Review and trust"
            sure="Trust these hooks"
            warning="These commands will run on this computer, as you, whenever their event happens:"
            onYes={() => ask({ type: "hooks_trust", digest: data.hooks.digest }, "hooks")}
          >
            <ul class="pn-commands">
              <For each={waitingLines(data.hooks.waiting)}>{(l) => <li><code>{l}</code></li>}</For>
            </ul>
          </Sure>
        </div>
      </Show>
      <Said of={["hooks_trust"]} />
      <Show when={data.hooks.known && data.hooks.items.length} fallback={<Empty known={data.hooks.known} none="No hooks run." />}>
        <ul class="pn-list">
          <For each={data.hooks.items}>
            {(h) => (
              <li class="pn-item">
                <div class="pn-row"><strong>{h.event}</strong><span class="pn-grow" /><span class="pn-muted">{h.from}</span></div>
                <code class="pn-command">{h.command}</code>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={data.hooks.trusted === true && !data.hooks.waiting.length}><p class="pn-muted">The project's own hooks are trusted.</p></Show>
    </Show>
  );
}

// --- Plugins --------------------------------------------------------------------------------------------------

export function PluginsSection() {
  const [source, setSource] = createSignal("");
  return (
    <>
      <form class="pn-form" onSubmit={(e) => e.preventDefault()}>
        <strong>Install a plugin</strong>
        <input type="text" aria-label="Folder or git address" placeholder="A folder, or a git address" value={source()} onInput={(e) => setSource(e.currentTarget.value)} />
        <Sure
          label="Install…"
          sure="Install"
          disabled={!source().trim()}
          warning={installWarning(source())}
          onYes={() => {
            if (ask({ type: "plugin_install", source: source().trim() }, "plugins")) setSource("");
          }}
        />
      </form>
      <Said of={["plugin_install", "plugin_set", "plugin_remove"]} />
      <Show when={data.plugins.known && data.plugins.items.length} fallback={<Empty known={data.plugins.known} none="No plugins are installed." />}>
        <ul class="pn-list">
          <For each={data.plugins.items}>
            {(p) => (
              <li class="pn-item">
                <div class="pn-row">
                  <strong class="pn-grow">{p.name} <span class="pn-muted">{p.version}</span></strong>
                  <label class="pn-switch">
                    <input type="checkbox" checked={p.on} aria-label={`Use ${p.name}`} onChange={(e) => { ask({ type: "plugin_set", name: p.name, on: e.currentTarget.checked }, "plugins"); e.currentTarget.checked = p.on; }} />
                    <span>{p.on ? "On" : "Off"}</span>
                  </label>
                </div>
                <p class="pn-muted">{p.description}</p>
                <p class="pn-muted">{partsOf(p)}</p>
                <Show when={p.project}><p class="pn-muted">On because this project asks for it. Its servers start only when you turn it on yourself.</p></Show>
                <Show when={p.servers?.length}>
                  <ul class="pn-commands"><For each={p.servers}>{(s) => <li>MCP server {s.name}: <code>{s.run}</code></li>}</For></ul>
                </Show>
                <Sure label="Remove" sure="Remove" danger warning={`Remove ${p.name}? Its files are deleted from this computer.`} onYes={() => ask({ type: "plugin_remove", name: p.name }, "plugins")} />
              </li>
            )}
          </For>
        </ul>
      </Show>
    </>
  );
}

// --- Providers and accounts -----------------------------------------------------------------------------------

function ProviderForm() {
  const [name, setName] = createSignal("");
  const [url, setUrl] = createSignal("");
  const [kind, setKind] = createSignal("");
  const [key, setKey] = createSignal("");
  const [problem, setProblem] = createSignal("");
  const add = () => {
    const bad = providerProblem(name(), url(), data.providers.known_list);
    setProblem(bad ?? "");
    if (bad) return;
    if (!ask(providerRequest(name(), url(), kind(), key()), "providers")) return setProblem(OFFLINE);
    // The key is gone from the page once it is sent: no store, no reply and no message has it.
    setKey("");
  };
  return (
    <form class="pn-form" autocomplete="off" onSubmit={(e) => { e.preventDefault(); add(); }}>
      <strong>Add a provider</strong>
      <input type="text" list="pn-known" aria-label="Provider name" placeholder="Name (openrouter, groq, ...)" value={name()} onInput={(e) => setName(e.currentTarget.value)} />
      <datalist id="pn-known">
        <For each={data.providers.known_list}>{(k) => <option value={k.name}>{k.about}</option>}</For>
      </datalist>
      <input type="text" aria-label="Address" placeholder="Address (needed unless the name is a known one)" value={url()} onInput={(e) => setUrl(e.currentTarget.value)} />
      <select aria-label="Kind" value={kind()} onChange={(e) => setKind(e.currentTarget.value)}>
        <option value="">Kind: as known, or OpenAI-style</option>
        <option value="openai">OpenAI-style (chat completions)</option>
        <option value="anthropic">Messages API</option>
      </select>
      <input type="password" autocomplete="off" aria-label="API key" placeholder="API key (kept on this computer, never shown again)" value={key()} onInput={(e) => setKey(e.currentTarget.value)} />
      <Show when={problem()}><p class="pn-error" role="alert">{problem()}</p></Show>
      <Said of={["provider_add", "provider_remove"]} />
      <Show when={data.provider}>
        {(r) => (
          <p classList={{ "pn-ok": r().ok, "pn-error": !r().ok }} role={r().ok ? "status" : "alert"}>
            {r().ok ? (r().removed ? `Removed ${r().name}.` : `Added ${r().name}.`) : r().error || "It did not work."}
          </p>
        )}
      </Show>
      <button class="vs-button" type="submit">Add</button>
    </form>
  );
}

export function ProvidersSection() {
  return (
    <>
      <section class="pn-group">
        <h3>Arena account</h3>
        <Show when={data.account} fallback={<p class="pn-muted">Loading…</p>}>
          {(a) => (
            <p>
              <Show when={a().signed_in} fallback={<span>Not signed in to Arena.</span>}>
                <span>Signed in{a().name || a().user ? ` as ${a().name || a().user}` : ""}{a().host ? ` on ${a().host}` : ""}.</span>
              </Show>
              <Show when={a().problem}><span class="pn-error"> {a().problem}</span></Show>
            </p>
          )}
        </Show>
      </section>
      <section class="pn-group">
        <h3>Your own providers</h3>
        <Show when={!data.providers.allowed}><p class="pn-warn"><Icon name="warning" /> Your Arena's admins do not let Code Arena use other providers.</p></Show>
        <Show when={data.providers.known && data.providers.items.length} fallback={<Empty known={data.providers.known} none="No providers of your own." />}>
          <ul class="pn-list">
            <For each={data.providers.items}>
              {(p) => (
                <li class="pn-item">
                  <div class="pn-row"><strong class="pn-grow">{p.name}</strong><span class="pn-badge">{p.kind}</span></div>
                  <p class="pn-muted">{p.url}</p>
                  <p class="pn-muted">{keyWords(p)}</p>
                  <Show when={p.models.length}><p class="pn-muted">{p.models.join(", ")}{p.more ? ` and ${p.more} more` : ""}</p></Show>
                  <Sure label="Remove" sure="Remove" danger warning={`Forget ${p.name} and its key?`} onYes={() => ask({ type: "provider_remove", name: p.name }, "providers")} />
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Show when={data.providers.allowed}><ProviderForm /></Show>
      </section>
    </>
  );
}

// --- MCP servers ----------------------------------------------------------------------------------------------

export function ServersSection() {
  const [editing, setEditing] = createSignal(false);
  return (
    <Show
      when={!editing()}
      fallback={<FileEditor name="settings.json" title="settings.json" hint="MCP servers are declared under mcpServers (and by plugins). A new one is read when the session starts again." onClose={() => setEditing(false)} />}
    >
      <div class="pn-row">
        <button class="vs-button secondary" onClick={() => ask({ type: "servers_retry" }, "servers")}>Retry the ones not connected</button>
        <button class="vs-button secondary" onClick={() => setEditing(true)}>Edit settings.json</button>
      </div>
      <Show when={data.servers.known && data.servers.items.length} fallback={<Empty known={data.servers.known} none="No MCP servers are set up." />}>
        <ul class="pn-list">
          <For each={data.servers.items}>
            {(s) => (
              <li class="pn-item">
                <div class="pn-row">
                  <span class="pn-state" classList={{ ok: s.state === "connected", bad: s.state === "failed" || s.state === "unavailable" }} role="img" aria-label={serverState(s)} />
                  <strong class="pn-grow">{s.title || s.name}</strong>
                  <button class="pn-icon" title={`Try ${s.name} again`} aria-label={`Try ${s.name} again`} onClick={() => ask({ type: "servers_retry", name: s.name }, "servers")}><Icon name="refresh" /></button>
                </div>
                <p class="pn-muted">{serverState(s)}{s.protocol ? ` · protocol ${s.protocol}` : ""}</p>
                <Show when={s.url}><p class="pn-muted"><code>{s.url}</code></p></Show>
                <Show when={s.error}><p class="pn-error">{s.error}</p></Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </Show>
  );
}

// --- Permissions ----------------------------------------------------------------------------------------------

export function PermissionsSection() {
  const [rule, setRule] = createSignal("");
  return (
    <>
      <section class="pn-group">
        <h3>Rules for this session</h3>
        <form class="pn-row" onSubmit={(e) => { e.preventDefault(); }}>
          <input type="text" aria-label="A rule" placeholder="Bash(npm test)" value={rule()} onInput={(e) => setRule(e.currentTarget.value)} />
          <button class="vs-button" type="button" disabled={!rule().trim()} onClick={() => { ask({ type: "permission_set", rule: rule().trim(), allow: true }, "permissions"); setRule(""); }}>Allow</button>
          <button class="vs-button secondary" type="button" disabled={!rule().trim()} onClick={() => { ask({ type: "permission_set", rule: rule().trim(), allow: false }, "permissions"); setRule(""); }}>Refuse</button>
        </form>
        <Said of={["permission_set"]} />
        <Show when={data.permissions.known && data.permissions.rules.length} fallback={<Empty known={data.permissions.known} none="No rules." />}>
          <ul class="pn-list">
            <For each={data.permissions.rules}>
              {(r) => (
                <li class="pn-item pn-row">
                  <span class="pn-badge" classList={{ ok: r.allow, bad: !r.allow }}>{r.allow ? "Allowed" : "Refused"}</span>
                  <code class="pn-grow">{r.rule}</code>
                  <button class="pn-icon" title="Take the rule away" aria-label={`Take away ${r.rule}`} onClick={() => ask({ type: "permission_set", rule: r.rule, allow: null }, "permissions")}><Icon name="close" /></button>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </section>
      <section class="pn-group">
        <h3>Answer style</h3>
        <Show when={data.permissions.styles.length} fallback={<Empty known={data.permissions.known} none="No styles." />}>
          <select aria-label="Output style" value={data.permissions.current} onChange={(e) => { ask({ type: "output_style_set", name: e.currentTarget.value }, "permissions"); e.currentTarget.value = data.permissions.current; }}>
            <For each={data.permissions.styles}>{(s) => <option value={s.name} title={s.description}>{s.name}</option>}</For>
          </select>
          <p class="pn-muted">{data.permissions.styles.find((s) => s.name === data.permissions.current)?.description}</p>
        </Show>
        <Said of={["output_style_set"]} />
      </section>
      <section class="pn-group">
        <h3>Sandbox</h3>
        <Show when={data.permissions.sandbox} fallback={<Empty known={data.permissions.known} none="No word on the sandbox." />}>
          {(s) => (
            <>
              <p>{s().on ? "On." : "Off."}</p>
              <pre>{s().text.join("\n")}</pre>
            </>
          )}
        </Show>
      </section>
    </>
  );
}

