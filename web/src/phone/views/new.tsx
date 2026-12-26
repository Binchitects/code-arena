// Something new: a chat or a background task in a folder of the computer's, or a chat through Arena; or something that
// exists, run now.
import { For, Show, createEffect, createMemo, createSignal, on } from "solid-js";
import { Codicon } from "../../icon";
import { tooLong } from "../box";
import { type Folder, NEW, app, ask, askNewsDraft, begin, boxFor, fresh_, goBack, goTo, nowName, open, screen, setFresh, there, write } from "../phone";
import { has, pcName, serves } from "../may";
import { send } from "../../stream";
import { Words } from "./box";
import { BackHead, Head, Nothing, Scroll, Waits } from "./parts";

const [folders, setFolders] = createSignal<Folder[]>();
const [trouble, setTrouble] = createSignal<string>();

/** Whether something can begin on the computer, and through Arena. */
const here = () => serves(app, "new") && has(app, "work");
const byArena = () => app.arena.known === true && app.arena.away !== true && app.arena.refused !== true;
const throughArena = () => byArena() && (!here() || fresh_.arena);

function look(): void {
  void ask({ type: "phone_folders" }).then((m) => {
    if (!Array.isArray(m.folders)) return void setTrouble(String(m.error ?? m.text ?? ""));
    const all = m.folders as Folder[];
    setTrouble(m.error as string | undefined);
    setFolders(all);
    if (!all.some((f) => f.path === fresh_.folder)) setFresh("folder", all[0]?.path);
  });
}

export function New() {
  createEffect(on(() => screen().at === "new" && there() && here(), (is) => is && look()));
  createEffect(on(() => screen().at === "new" && there(), (is) => is && askNewsDraft()));
  const folder = createMemo(() => folders()?.find((f) => f.path === fresh_.folder));
  const box = () => boxFor(NEW);
  const can = () => (here() && (!!folder() || throughArena())) || byArena();
  const ready = () => can() && !box().sent && box().text.trim() !== "" && !tooLong(box().text);
  const task = () => here() && !throughArena() && fresh_.kind === "task";
  const why = () => {
    if (app.computer.known && !app.computer.away && !has(app, "work")) return `This phone may not begin anything on ${pcName(app)}. It can be changed there, in Settings, Phones.`;
    if (app.computer.known && app.computer.away) return `${pcName(app)} is away. What you write is kept here until it is back.`;
    return "Nothing can be begun from here yet. What you write is kept.";
  };
  return (
    <>
      <Head title="New" />
      <Scroll>
        <div class="ph-new">
          <Show when={here()}>
            <div class="ph-choice" role="radiogroup" aria-label="What to begin">
              <button type="button" role="radio" aria-checked={fresh_.kind === "chat"} onClick={() => setFresh("kind", "chat")}>Chat</button>
              <button type="button" role="radio" aria-checked={fresh_.kind === "task"} onClick={() => setFresh({ kind: "task", arena: false })}>Background task</button>
            </div>
            <p class="ph-hint">{task() ? "It works by itself and tells you when it is done." : "You talk with it, and see each step."}</p>
            <button type="button" class="ph-pick" onClick={() => goTo({ at: "folders" })}>
              <span class="ph-item-words">
                <span class="muted ph-small">{throughArena() ? "Where" : "Folder"}</span>
                <Show when={!throughArena()} fallback={<span>Through Arena, without a folder</span>}>
                  <Show when={folder()} fallback={<span>{trouble() ?? (folders() ? "No folder is trusted yet" : "Looking for your folders")}</span>}>
                    {(f) => <><span dir="auto">{f().name}</span><span class="muted ph-small path">{f().path}</span></>}
                  </Show>
                </Show>
              </span>
              <Codicon name="chevron-right" />
            </button>
          </Show>
          <Show when={!here() && byArena()}>
            <p class="ph-hint">This chat goes through Arena: no files, no commands{app.computer.known && app.computer.away ? `, as ${pcName(app)} is away` : ""}.</p>
          </Show>
          <Show when={throughArena()}>
            <button type="button" class="ph-pick" onClick={() => goTo({ at: "models", of: NEW })}>
              <span class="ph-item-words"><span class="muted ph-small">Model</span><span>{fresh_.model ?? "The one used last"}</span></span>
              <Codicon name="chevron-right" />
            </button>
          </Show>
          <Show when={task()}>
            <label class="ph-check">
              <input type="checkbox" checked={fresh_.edits} onChange={(e) => setFresh("edits", e.currentTarget.checked)} />
              <span class="ph-item-words"><span>It may change files</span><span class="muted ph-small">Else it only reads. It asks before each command either way.</span></span>
            </label>
          </Show>
          <div class="ph-write" classList={{ sent: !!box().sent }}>
            <Words value={box().text} label={task() ? "The task" : "The first message"} hint={task() ? "What is to be done?" : "What is it about?"} rows={5} locked={!!box().sent} onInput={(t) => write(NEW, t)} />
          </div>
          <Show when={box().said}><p class="ph-says danger" role="alert">{box().said}</p></Show>
          <Show when={!can()}><p class="ph-hint">{why()}</p></Show>
          <button type="button" class="primary ph-wide" disabled={!ready()} onClick={() => begin(throughArena())}>
            {box().sent ? "Starting" : task() ? "Start the task" : "Start the chat"}
          </button>
          <Show when={here() && !throughArena()}>
            <p class="ph-hint">{task() ? (folder()?.model ? `Works with ${folder()!.model}.` : "") : `${folder()?.model ? `Works with ${folder()!.model}, and asks` : "It asks"} before it changes a file or runs a command.`}</p>
          </Show>
          <Show when={serves(app, "flows")}>
            <button type="button" class="ph-link-row" onClick={() => goTo({ at: "schedules" })}>
              <Codicon name="play" /> <span>Run a schedule or an Arena agent now</span> <Codicon name="chevron-right" />
            </button>
          </Show>
        </div>
      </Scroll>
    </>
  );
}

function Pick(props: { on: boolean; name: string; sub?: string; words?: boolean; onClick: () => void }) {
  return (
    <button type="button" class="ph-option" role="radio" aria-checked={props.on} onClick={props.onClick}>
      <span class="ph-item-words"><span dir="auto">{props.name}</span><Show when={props.sub}><span class="muted ph-small" classList={{ path: !props.words }}>{props.sub}</span></Show></span>
      <Show when={props.on}><Codicon name="check" /></Show>
    </button>
  );
}

export function Folders() {
  const pick = (folder: string | undefined) => {
    setFresh(folder === undefined ? { arena: true, kind: "chat" } : { arena: false, folder });
    goBack();
  };
  createEffect(on(() => screen().at === "folders" && there() && here() && !folders(), (is) => is && look()));
  return (
    <>
      <BackHead title="Folder" sub={`Those you trust on ${pcName(app)}`} />
      <Scroll>
        <Show when={folders()} fallback={<Waits words="Looking for your folders" />}>
          <div role="radiogroup" aria-label="Folder">
            <For each={folders()}>{(f) => <Pick on={!throughArena() && f.path === fresh_.folder} name={f.name} sub={f.path} onClick={() => pick(f.path)} />}</For>
            <Show when={byArena()}><Pick on={throughArena()} name="No folder" words sub="A chat through Arena: no files, no commands" onClick={() => pick(undefined)} /></Show>
          </div>
          <Show when={!folders()!.length}><Nothing title="No folder is trusted yet">Open one in Code Arena on {pcName(app)} first.</Nothing></Show>
        </Show>
      </Scroll>
    </>
  );
}

export function Models() {
  const [said, setSaid] = createSignal<{ models: { id: string; name?: string }[]; error?: string }>();
  const of = () => { const s = screen(); return s.at === "models" ? s.of : undefined; };
  createEffect(on(of, (of) => {
    if (!of) return;
    void ask({ type: "arena_models" }).then((m) => setSaid({ models: Array.isArray(m.models) ? (m.models as { id: string }[]) : [], error: (m.error ?? (m.type === "app_note" ? m.text : undefined)) as string | undefined }));
  }));
  const now = () => (of() === NEW ? fresh_.model : open()?.arena?.model);
  const pick = (id: string) => {
    if (of() === NEW) setFresh("model", id);
    else send({ type: "arena_model", row: nowName(of()!), model: id });
    goBack();
  };
  return (
    <>
      <BackHead title="Model" sub={app.arena.name} />
      <Scroll>
        <Show when={said()} fallback={<Waits words="Asking Arena for its models" />}>
          <div role="radiogroup" aria-label="Model"><For each={said()!.models}>{(m) => <Pick on={m.id === now()} name={m.name ?? m.id} sub={m.name && m.name !== m.id ? m.id : undefined} onClick={() => pick(m.id)} />}</For></div>
          <Show when={!said()!.models.length}><Nothing title={said()!.error ?? "Arena offers no model to this phone"} /></Show>
        </Show>
      </Scroll>
    </>
  );
}
