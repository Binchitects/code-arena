// The two empty pages, as the window has them: the editor with no file open, and the chat with nothing said yet. The
// words, the icons and the keys are in `empty-words.ts`. A scene (`scene-view.tsx`) has its place behind the editor's words,
// and under the chat's box and its cards, where as much is free as the words over the box have.
// The editor extension's chat keeps words of its own.
import { For, Show } from "solid-js";
import { ASKS, FIRST_MESSAGES, KEY_ROWS, welcomeLine } from "./empty-words";
import { Codicon } from "./icon";
import { Scene, type ScenePlace } from "./scene-view";
import { items, projectGate, send, session } from "./stream";

/** The scene's box: it fills the empty page, under its words. */
function Behind(props: { place: ScenePlace }) {
  return (
    <div class="scene-place" aria-hidden="true">
      <Scene place={props.place} />
    </div>
  );
}

/** The editor with no file open: the app's mark, what is not open, a button to open a file, the keys. */
export function EmptyEditor(props: { open: () => void }) {
  return (
    <div class="empty-editor">
      <Behind place="editor" />
      <div class="empty-words">
        <img src={`${import.meta.env.BASE_URL}favicon.svg`} width="64" height="64" alt="" />
        <h1>Code Arena</h1>
        <p>No file is open</p>
        <button type="button" class="primary" onClick={() => props.open()}>
          Open File...
        </button>
        <dl>
          <For each={KEY_ROWS}>
            {(r) => (
              <div>
                <dt>{r.what}</dt>
                <dd>
                  <For each={r.keys.split("+")}>{(k) => <kbd>{k}</kbd>}</For>
                </dd>
              </div>
            )}
          </For>
        </dl>
      </div>
    </div>
  );
}

/** The chat's place with nothing said yet: the question, the project and the mode. The box is right under it. */
export function EmptyChat() {
  return (
    <div class="empty-chat">
      <div class="empty-words">
        <h1>{ASKS}</h1>
        <p>{welcomeLine(session.folder, session.mode)}</p>
      </div>
    </div>
  );
}

/** The cards under the box while nothing was said yet: each sends its words at once. */
export function FirstCards() {
  return (
    <Show when={!items.length}>
      <div class="first-cards">
        <For each={FIRST_MESSAGES}>
          {(m) => (
            <button type="button" disabled={!session.connected || session.running || projectGate().held} onClick={() => send({ type: "send", text: m.text })}>
              <Codicon name={m.icon} />
              {m.text}
            </button>
          )}
        </For>
      </div>
    </Show>
  );
}

/** What is free under the cards while nothing was said yet: the scene's. */
export function FreeRoom() {
  return (
    <Show when={!items.length}>
      <div class="free-room">
        <Behind place="chat" />
      </div>
    </Show>
  );
}
