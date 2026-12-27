// Something new: a chat or a background task in a folder of the computer's, or a chat through Arena; or something that
// exists, run now.
import { For, Show, createEffect, createMemo, createSignal, on } from "solid-js";
import { Codicon } from "../../icon";
import { tooLong } from "../box";
import { type Folder, NEW, app, ask, askNewsDraft, begin, boxFor, fresh_, goBack, goTo, nowName, open, screen, setFresh, there, write } from "../phone";
import { arenaAnswers, has, pcName, serves } from "../may";
import { send } from "../../stream";
import { Words } from "./box";
import { BackHead, Mark, Nothing, Scroll, TitleBar, Waits } from "./parts";
import { way } from "../way";

const [folders, setFolders] = createSignal<Folder[]>();
const [trouble, setTrouble] = createSignal<string>();

/** Whether something can begin on the computer, and through Arena. */
const here = () => serves(app, "new") && has(app, "work");
const byArena = () => arenaAnswers(app);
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
  /** Where it will be begun, and what it may do there; or why it cannot be. */
  const where = () => {
    const pc = pcName(app);
    if (throughArena()) return app.computer.known && app.computer.away ? `${ARENA.slice(0, -1)}, as ${pc} is away.` : ARENA;
    if (app.computer.known && !app.computer.away && !has(app, "work")) return `This phone may not begin anything on ${pc}. It can be changed there, in Settings, Phones.`;
    if (app.computer.known && app.computer.away) return `${pc} is away. What you write is kept here until it is back.`;
    if (!here()) return "Nothing can be begun from here yet. What you write is kept.";
    const f = folder();
    if (!f) return trouble() ?? (folders() ? `No folder is trusted yet. Open one in Code Arena on ${pc} first.` : "Looking for your folders");
    return `In ${f.path}${f.model ? ` with ${f.model}` : ""}.${task() ? "" : " It asks before it changes a file or runs a command."}`;
  };
  return (
    <>
      <TitleBar name="New" />
      <Scroll>
        <div class="ph-empty">
          <Mark />
          <h2>What should we work on?</h2>
          <p>{task() ? "It works by itself and tells you when it is done." : "You talk with it, and see each step."}</p>
          <Show when={serves(app, "flows")}>
            <button type="button" class="link" onClick={() => goTo({ at: "schedules" })}><Codicon name="play" /> Run a schedule or an Arena agent</button>
          </Show>
        </div>
      </Scroll>
      <div class="ph-new">
        <Show when={here()}>
          <div class="ph-choice" role="radiogroup" aria-label="What to begin">
            <button type="button" role="radio" aria-checked={fresh_.kind === "chat"} onClick={() => setFresh("kind", "chat")}>Chat</button>
            <button type="button" role="radio" aria-checked={fresh_.kind === "task"} onClick={() => setFresh({ kind: "task", arena: false })}>Background task</button>
          </div>
        </Show>
        <Show when={task()}>
          <label class="ph-check">
            <input type="checkbox" checked={fresh_.edits} onChange={(e) => setFresh("edits", e.currentTarget.checked)} />
            <span class="ph-item-words"><span>It may change files</span><span class="muted ph-small">Else it only reads. What needs a yes, it asks you for.</span></span>
          </label>
        </Show>
        <Show when={box().said}><p class="ph-says danger" role="alert">{box().said}</p></Show>
        <div class="ph-write" classList={{ sent: !!box().sent }}>
          <Words value={box().text} label={task() ? "The task" : "The first message"} hint={task() ? "What is to be done?" : "What is it about?"} rows={3} locked={!!box().sent} onInput={(t) => write(NEW, t)} />
          <div class="ph-ways">
            <Show when={here()}>
              <button type="button" class="ph-capsule ph-pick" aria-label={throughArena() ? "Folder: none, a chat through Arena" : `Folder: ${folder()?.name ?? "none yet"}`} onClick={() => goTo({ at: "folders" })}>
                <span><Codicon name={throughArena() ? "cloud" : "folder"} /><span class="ph-cut" dir="auto">{throughArena() ? "No folder" : (folder()?.name ?? "Folder")}</span><Codicon name="chevron-down" /></span>
              </button>
            </Show>
            <Show when={throughArena()}>
              <button type="button" class="ph-capsule ph-pick" aria-label={`Model: ${fresh_.model ?? "the one used last"}`} onClick={() => goTo({ at: "models", of: NEW })}>
                <span><span class="ph-cut">{fresh_.model ?? "Model used last"}</span><Codicon name="chevron-down" /></span>
              </button>
            </Show>
            <span class="ph-go">
              <button type="button" class="ph-capsule primary" disabled={!ready()} onClick={() => begin(throughArena())}>
                <span>{box().sent ? "Starting" : task() ? "Start the task" : "Start the chat"}<Codicon name="arrow-up" /></span>
              </button>
            </span>
          </div>
        </div>
        <p class="ph-where">{where()}</p>
      </div>
    </>
  );
}

const ARENA = "This chat goes through Arena: no files, no commands.";

function Pick(props: { on: boolean; name: string; sub?: string; words?: boolean; onClick: () => void }) {
  return (
    <button type="button" class="ph-option" role="radio" aria-checked={props.on} onClick={props.onClick}>
      <span class="ph-item-words"><span dir={way(props.name)}>{props.name}</span><Show when={props.sub}><span class="muted ph-small" classList={{ path: !props.words }}>{props.sub}</span></Show></span>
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
