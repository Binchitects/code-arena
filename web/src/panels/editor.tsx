// A small text editor for one of the person's files (a SKILL.md of theirs, settings.json for the hooks and the MCP servers).
// The driver reads and writes it (`user_file`, `save_user`); the text is the person's, shown as it is.
import { Show, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { Sure } from "./parts";
import { closeFile, data, openFile, saveFile, setFileDirty } from "./store";

export function FileEditor(props: { name: string; title: string; hint?: string; onClose: () => void }) {
  const [draft, setDraft] = createSignal("");
  const [dirty, setDirty] = createSignal(false);
  onMount(() => openFile(props.name));
  onCleanup(closeFile);
  // The text the driver sent (the file as it is, or changed on disk meanwhile) is the draft while nothing was typed.
  createEffect(() => {
    const f = data.file;
    if (f && f.name === props.name && !f.loading && !dirty()) setDraft(f.text);
  });
  createEffect(() => {
    if (data.file?.saved) setDirty(false);
  });
  // The panel knows there are words not saved, so leaving it asks first.
  createEffect(() => setFileDirty(dirty()));
  const loading = () => !data.file || data.file.name !== props.name || data.file.loading;
  return (
    <section class="pn-editor" aria-label={props.title}>
      <div class="pn-row">
        <strong class="pn-grow">{props.title}</strong>
        <button class="vs-button" disabled={loading() || !dirty()} onClick={() => saveFile(props.name, draft())}>
          Save
        </button>
        <Show
          when={dirty()}
          fallback={
            <button class="vs-button secondary" onClick={props.onClose}>
              Close
            </button>
          }
        >
          <Sure label="Close" sure="Close without saving" warning="The changes are not saved. Close and lose them?" onYes={props.onClose} />
        </Show>
      </div>
      <Show when={props.hint}>
        <p class="pn-muted">{props.hint}</p>
      </Show>
      <Show when={data.file?.error}>
        <p class="pn-error" role="alert">{data.file?.error}</p>
      </Show>
      <Show when={data.file?.saved && !dirty()}>
        <p class="pn-ok" role="status">Saved.</p>
      </Show>
      <textarea
        class="pn-text"
        aria-label={props.title}
        spellcheck={false}
        disabled={loading()}
        value={draft()}
        onInput={(e) => {
          setDraft(e.currentTarget.value);
          setDirty(true);
        }}
      />
    </section>
  );
}
