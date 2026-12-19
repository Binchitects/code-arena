// The trust prompts: the folder (as the native window asks it, once for a folder), the project's hooks and the scripts
// they run, and plugins that are not as they were trusted. Each is a modal dialog that says what runs and what it is
// trusted by (the hooks' digest, a plugin's hash), with "Not now" as the way out and the first thing focused. Nothing is
// trusted unless the person presses the button for it. `trust.ts` has the logic.
import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import "./panels.css";
import { listen, send, session } from "./stream";
import {
  FOLDER_DETAIL,
  FOLDER_QUESTION,
  type FolderTrust,
  type HooksPending,
  type PluginPending,
  folderTrustOf,
  hooksKey,
  hooksPendingOf,
  hooksTrustMessage,
  nextAsk,
  parentName,
  pluginKey,
  pluginTrustMessage,
  pluginsPendingOf,
  refusalOf,
  restricted,
  splitHooks,
  trustSet,
} from "./trust";

const [folder, setFolder] = createSignal<FolderTrust | null>(null);
const [folderWhy, setFolderWhy] = createSignal<string | null>(null);
const [hooks, setHooks] = createSignal<HooksPending | null>(null);
const [plugins, setPlugins] = createSignal<PluginPending[]>([]);
const [putOff, setPutOff] = createSignal<ReadonlySet<string>>(new Set());
const [said, setSaid] = createSignal("");
const [bannerClosed, setBannerClosed] = createSignal(false);

let seenFolder = "";
let seenSession = "";

let heard = false;
function hear() {
  if (heard) return;
  heard = true;
  listen((m) => {
    switch (m.type) {
      case "state":
        // Another folder: its trust is asked for. Another session: what it says of its hooks and plugins (not at every
        // `state`: the driver says them again when they change).
        if (typeof m.folder === "string" && m.folder !== seenFolder) {
          seenFolder = m.folder;
          setFolder(null);
          setBannerClosed(false);
          send({ type: "trust" });
        }
        if (m.session !== seenSession) {
          seenSession = String(m.session);
          send({ type: "hooks" });
          send({ type: "plugins" });
        }
        break;
      case "trust": {
        const t = folderTrustOf(m);
        setFolder(t);
        if (typeof m.error === "string" && m.error) setSaid(m.error);
        // Answered (here or in another window): the question goes.
        if (t?.trusted || t?.asked) setFolderWhy(null);
        break;
      }
      case "hooks":
        setHooks(hooksPendingOf(m));
        break;
      case "plugins":
        setPlugins(pluginsPendingOf(m));
        break;
      case "notice":
        if (m.of === "hooks_trust" || m.of === "plugin_set") setSaid(String(m.text ?? ""));
        break;
      default: {
        // A formatter, a server, a task or a git filter refused for want of trust: said, and the note shown again. It
        // opens no dialog (a refused start may come again and again); Manage on the note asks.
        const r = refusalOf(m);
        if (r && !folder()?.trusted) {
          setSaid(r.text);
          setBannerClosed(false);
        }
      }
    }
  });
}

const putOffNow = (key: string) => setPutOff(new Set([...putOff(), key]));

/** The question to ask now, if any. */
const ask = () => nextAsk({ folder: folderWhy(), hooks: hooks(), plugins: plugins(), put_off: putOff() });

/** "Restricted Mode" under the thread's top while the folder's own programs do not run. */
export function RestrictedBanner() {
  hear();
  return (
    <Show when={restricted(folder()) && !bannerClosed() && ask()?.kind !== "folder"}>
      <div class="restricted" role="status">
        <span class="grow">
          Restricted Mode: this folder's own formatters, servers, tasks and project tools do not run until you trust it.
          <Show when={said()}> {said()}</Show>
        </span>
        <button type="button" class="small" onClick={() => setFolderWhy("")}>
          Manage
        </button>
        <button type="button" class="quiet small" aria-label="Hide this note" onClick={() => setBannerClosed(true)}>
          Hide
        </button>
      </div>
    </Show>
  );
}

/** The trust dialogs. */
export function TrustDialogs() {
  hear();
  return (
    <>
      <Show when={ask()?.kind === "folder"}>
        <FolderDialog />
      </Show>
      <Show when={ask()?.kind === "hooks" ? hooks() : null}>{(h) => <HooksDialog p={h()} />}</Show>
      <Show when={ask()?.kind === "plugins"}>
        <PluginsDialog />
      </Show>
      <Show when={said()}>
        <p class="sr" role="status">{said()}</p>
      </Show>
    </>
  );
}

/** A modal `<dialog>`: the browser traps the focus in it and Escape closes it (which is "Not now"). */
function Modal(props: { title: string; id: string; onClose: () => void; children: any }) {
  let el!: HTMLDialogElement;
  onMount(() => {
    if (typeof el.showModal === "function") el.showModal();
    else el.setAttribute("open", "");
    onCleanup(() => el.open && el.close());
  });
  return (
    <dialog ref={el} class="trust-dialog" aria-labelledby={`${props.id}-title`} onCancel={() => props.onClose()} onClose={() => undefined}>
      <h2 id={`${props.id}-title`}>{props.title}</h2>
      {props.children}
    </dialog>
  );
}

function FolderDialog() {
  const [parent, setParent] = createSignal(false);
  const why = () => folderWhy() ?? "";
  const dir = () => folder()?.folder ?? session.folder;
  const close = () => setFolderWhy(null);
  const answer = (trusted: boolean) => {
    send(trustSet(trusted, parent()));
    close();
  };
  return (
    <Modal title={FOLDER_QUESTION} id="trust-folder" onClose={close}>
      <p class="muted">
        <code>{dir()}</code>
      </p>
      <Show when={why()}>
        <p class="problem">{why()}</p>
      </Show>
      <p>{FOLDER_DETAIL}</p>
      <Show when={parentName(dir())}>
        <label class="inline">
          <input type="checkbox" checked={parent()} onChange={(e) => setParent(e.currentTarget.checked)} /> Also trust the folders in <code>{parentName(dir())}</code>
        </label>
      </Show>
      <div class="view-actions">
        <button type="button" class="small" autofocus onClick={close}>
          Not now
        </button>
        <button type="button" class="small" onClick={() => answer(false)}>
          No, I don't trust the authors
        </button>
        <button type="button" class="primary small" onClick={() => answer(true)}>
          Yes, I trust the authors
        </button>
      </div>
    </Modal>
  );
}

function HooksDialog(props: { p: HooksPending }) {
  const parts = () => splitHooks(props.p);
  const later = () => putOffNow(hooksKey(props.p));
  return (
    <Modal title="Trust this project's hooks?" id="trust-hooks" onClose={later}>
      <p>
        The project declares hooks: commands that run on their own at points of a session (before a tool, after a turn). They do not run until you trust them. What you trust is the hooks as listed and the content of each script
        (by its SHA-256): a script that changes asks again.
      </p>
      <h3>Hooks</h3>
      <ul class="plain trust-list">
        <For each={parts().hooks}>
          {(h) => (
            <li>
              <span class="muted">{h.event}</span> <code>{h.command}</code> <span class="muted">{h.from}</span>
            </li>
          )}
        </For>
      </ul>
      <Show when={parts().scripts.length}>
        <h3>Scripts they run</h3>
        <ul class="plain trust-list">
          <For each={parts().scripts}>
            {(h) => (
              <li>
                <code>{h.command}</code>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <p class="muted">Listed as <code>{props.p.digest.slice(0, 12)}</code>: only these hooks are trusted.</p>
      <div class="view-actions">
        <button type="button" class="small" autofocus onClick={later}>
          Not now
        </button>
        <button
          type="button"
          class="primary small"
          onClick={() => {
            send(hooksTrustMessage(props.p));
            later();
          }}
        >
          Trust these hooks
        </button>
      </div>
    </Modal>
  );
}

function PluginsDialog() {
  const list = () => {
    const a = ask();
    return a?.kind === "plugins" ? a.plugins : [];
  };
  const later = () => list().forEach((p) => putOffNow(pluginKey(p)));
  return (
    <Modal title="Trust these plugins as they are?" id="trust-plugins" onClose={later}>
      <p>
        These plugins run commands: their hooks and MCP servers. They wait until you trust the plugin as it is now, by the hash of its whole folder; a file changed, added or removed asks again. Trusting a plugin also turns it on for you (not for anyone else), and it takes effect in a new session. If the plugin changed after it was shown here, nothing is trusted and you are asked to look again.
      </p>
      <ul class="plain trust-list">
        <For each={list()}>
          {(p) => (
            <li>
              <div>
                <strong>{p.name}</strong> <span class="muted">{p.version}</span> <span class="muted">{p.trust === "changed" ? "changed since you trusted it" : "not trusted yet"}</span>
              </div>
              <Show when={p.hooks}>
                <div class="muted">Runs hooks.</div>
              </Show>
              <For each={p.servers}>
                {(s) => (
                  <div class="muted">
                    MCP server {s.name}: <code>{s.run}</code>
                  </div>
                )}
              </For>
              <div class="muted">
                Folder hash <code>{p.hash}</code>
              </div>
              <button
                type="button"
                class="primary small"
                onClick={() => {
                  send(pluginTrustMessage(p.name, p.hash));
                  putOffNow(pluginKey(p));
                }}
              >
                Trust {p.name}
              </button>
            </li>
          )}
        </For>
      </ul>
      <div class="view-actions">
        <button type="button" class="small" autofocus onClick={later}>
          Not now
        </button>
      </div>
    </Modal>
  );
}

