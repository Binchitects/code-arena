// The pictures over the box: read from a paste, a drop or the paperclip, made smaller when they are too large to send,
// sent to the session, and drawn as chips with a small copy, how far each is, and a button that takes it away. Under a
// question, those that went with it. `attach.ts` has the rules.
import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import {
  ACCEPT,
  type Attachment,
  MOST_FILES,
  MOST_SENT,
  NO_LIMITS,
  type Upload,
  attachmentsOf,
  base64,
  busy,
  limitsAfter,
  limitsOf,
  lineOf,
  offered,
  sightOf,
  sizeText,
  sizes,
  uploadsAfter,
  uploadsLost,
  uploadsOf,
  withPictures,
} from "./attach";
import { Glyph } from "./glyph";
import { joins } from "./queue-view";
import { listen, send, session, vscode } from "./stream";
import { readerOf } from "./window.ts";

const [limits, setLimits] = createSignal(NO_LIMITS);
const [uploads, setUploads] = createSignal<Upload[]>([]);
const [note, setNote] = createSignal("");

/** What the last message with pictures took, to put back when the session refuses it. */
let taken: { key: string; uploads: Upload[] } | undefined;

// Another page's uploads are told to this one too: a key is this page's by its first part.
const stamp = Math.random().toString(36).slice(2);
let next = 0;
const newKey = () => `${stamp}-p${++next}`;

// Heard from the start: the first `state` may come before the box is drawn.
listen((m) => {
  if (m.type === "state") setLimits(limitsOf(m.attach));
  else if (m.type === "attach_limits") setLimits(limitsAfter(limits(), m));
  else if (m.type === "attach_progress" || m.type === "attached_file") setUploads(uploadsAfter(uploads(), m));
  // Refused, or answered by the session itself (`took`: a command of the chat's): the pictures went with no question.
  else if ((m.type === "refused" || m.type === "took") && taken && m.key === taken.key) {
    setUploads([...taken.uploads, ...uploads()]);
    taken = undefined;
  } else if ((m.type === "user" || m.type === "queued") && taken && attachmentsOf(m.attachments)?.some((a) => taken!.uploads.some((u) => u.id === a.id))) {
    // Taken by the session: a command's key is the page's own, and a later refusal under it is of something else.
    taken = undefined;
  }
});

/** Whether the page's box takes pictures: with Arena, or where the session says pictures go without it. */
export const picturesOffered = () => offered(limits());

function drawn(picture: ImageBitmap, w: number, h: number): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  [canvas.width, canvas.height] = [w, h];
  const c = canvas.getContext("2d");
  if (c) {
    // What is see-through is white: a JPEG would have it black.
    c.fillStyle = "#fff";
    c.fillRect(0, 0, w, h);
    c.drawImage(picture, 0, 0, w, h);
  }
  return canvas;
}

/** A picture as it is sent: as it is when it is small enough, else drawn smaller. A bitmap is always drawn again, few
 * models read one; as a JPEG, which all that see do. */
async function fitted(file: Blob, picture: ImageBitmap): Promise<{ blob: Blob; smaller: boolean } | undefined> {
  if (file.size <= MOST_SENT && file.type !== "image/bmp") return { blob: file, smaller: false };
  for (const [w, h] of sizes(picture.width, picture.height)) {
    const blob = await new Promise<Blob | null>((done) => drawn(picture, w, h).toBlob(done, "image/jpeg", 0.88));
    if (blob && blob.size <= MOST_SENT) return { blob, smaller: w < picture.width || blob.size < file.size };
  }
  return undefined;
}

async function add(file: File): Promise<void> {
  if (uploads().length >= MOST_FILES) return void setNote(`At most ${MOST_FILES} files go with one message.`);
  const key = newKey();
  const change = (now: Partial<Upload>): void => void setUploads(uploads().map((u) => (u.key === key ? { ...u, ...now } : u)));
  setUploads([...uploads(), { key, name: file.name || "picture.png", size: file.size, thumb: "", pct: 0 }]);
  // Any other file goes as it is (its size held to one line of the page to its session); the session reads it or says it cannot.
  if (!isPicture(file)) return void (await addFile(file, key, change));
  try {
    const picture = await createImageBitmap(file);
    const k = Math.min(1, 128 / Math.max(picture.width, picture.height));
    change({ thumb: drawn(picture, Math.max(1, Math.round(picture.width * k)), Math.max(1, Math.round(picture.height * k))).toDataURL() });
    const fit = await fitted(file, picture);
    picture.close();
    if (!fit) return change({ error: "It could not be made small enough." });
    const most = limits().most;
    if (most && fit.blob.size > most) return change({ error: `Larger than ${sizeText(most)}.` });
    const data = base64(new Uint8Array(await fit.blob.arrayBuffer()));
    change({ size: fit.blob.size, smaller: fit.smaller });
    // Taken away while it was read.
    if (!uploads().some((u) => u.key === key)) return;
    const name = fit.blob === file ? file.name || "picture.png" : `${(file.name || "picture").replace(/\.[^.]*$/, "")}.jpg`;
    if (!send({ type: "attach", key, name, data, mime: fit.blob.type || file.type })) change({ error: "Not connected: add it again." });
  } catch {
    change({ error: "It is not a picture that can be read." });
  }
}

const isPicture = (f: File) => ACCEPT.split(",").includes(f.type);

/** A file that is no picture, sent as it is: a paste or a drop of a document or of text. */
async function addFile(file: File, key: string, change: (now: Partial<Upload>) => void): Promise<void> {
  try {
    const most = limits().most;
    if (most && file.size > most) return change({ error: `Larger than ${sizeText(most)}.` });
    if (file.size > MOST_SENT) return change({ error: `Larger than ${sizeText(MOST_SENT)}: a file pasted or dropped here goes in one piece.` });
    const data = base64(new Uint8Array(await file.arrayBuffer()));
    change({ size: file.size });
    if (!uploads().some((u) => u.key === key)) return;
    if (!send({ type: "attach", key, name: file.name || "pasted.txt", data, mime: file.type })) change({ error: "Not connected: add it again." });
  } catch {
    change({ error: "It could not be read." });
  }
}

/** Files brought to the box; false when none of them is for it. */
function addAll(files: Iterable<File>): boolean {
  const all = [...files];
  setNote("");
  for (const f of all) void add(f);
  return all.length > 0;
}

/** Whether something is attached that a message would take. */
export const attached = () => uploads().some((u) => u.id !== undefined);
/** Whether a picture is still on its way: the message waits for it. */
export const attaching = () => uploads().some(busy);

/** Sends the box's words with the pictures (`key`: what a refusal of it says, one of its own unless given; `more`: what
 * else the message says); false, with nothing taken, when it was not sent. */
export function sendWithPictures(text: string, key = newKey(), more: Record<string, unknown> = {}): boolean {
  const all = uploads();
  if (!send({ ...withPictures(text, all, key), ...more })) return false;
  taken = { key, uploads: all.filter((u) => u.id !== undefined) };
  setUploads([]);
  setNote("");
  return true;
}

/** The files of a question whose words are back in the box to be changed, in place of what was attached. */
export function putBack(files: Attachment[] | undefined): void {
  setUploads(uploadsOf(files ?? [], newKey));
  setNote("");
}

/** The box's hooks for pictures: a paste and a drop on it. */
export function picturesInto(form: () => HTMLFormElement) {
  const [over, setOver] = createSignal(false);
  onMount(() => {
    const f = form();
    const files = (e: DragEvent) => picturesOffered() && !!e.dataTransfer?.types.includes("Files");
    const hooks: [keyof HTMLElementEventMap, (e: any) => void][] = [
      [
        "paste",
        (e: ClipboardEvent) => {
          const d = e.clipboardData;
          if (!picturesOffered() || !d || !d.files.length) return;
          // Words copied with a picture of them (a word processor's, a sheet's) are pasted as words; a file copied in a
          // file manager comes with its name as words, and is a file.
          if (d.getData("text/plain") && [...d.files].every(isPicture)) return;
          e.preventDefault();
          addAll(d.files);
        },
      ],
      [
        "dragover",
        (e: DragEvent) => {
          if (!files(e)) return;
          e.preventDefault();
          setOver(true);
        },
      ],
      ["dragleave", (e: DragEvent) => !f.contains(e.relatedTarget as Node | null) && setOver(false)],
      [
        "drop",
        (e: DragEvent) => {
          setOver(false);
          if (!files(e)) return;
          e.preventDefault();
          addAll(e.dataTransfer!.files);
        },
      ],
    ];
    for (const [k, h] of hooks) f.addEventListener(k, h);
    onCleanup(() => hooks.forEach(([k, h]) => f.removeEventListener(k, h)));
  });
  // The session lost: in the editor it is started anew, and holds none of the pictures it had.
  createEffect(on(() => session.connected, (now) => { if (!now) setUploads(uploadsLost(uploads(), vscode)); }, { defer: true }));
  return over;
}

/** What there is to say of the model that will read the pictures: the one that answers now, when the message joins its turn. */
const sight = () => {
  const reader = readerOf(session.context, session.model, session.running, joins());
  return sightOf(session.modelInfo.find((m) => m.id === reader));
};

/** The chips over the box's words, and what there is to say of them. */
export function PictureChips() {
  return (
    <Show when={uploads().length || note()}>
      <div class="attach-chips">
        <Show when={uploads().length}>
          <ul aria-label="Attached pictures">
            <For each={uploads().map((u) => u.key)}>
              {(key) => {
                // The chip's upload as it is now; as it was last while its chip goes.
                const at = createMemo<Upload>((was) => uploads().find((u) => u.key === key) ?? was, uploads().find((u) => u.key === key)!);
                return (
                  <li classList={{ failed: at().error !== undefined }}>
                    <Show when={at().thumb} fallback={<span class="attach-none" />}>
                      <img src={at().thumb} alt="" />
                    </Show>
                    <span class="attach-words">
                      <span class="attach-name" title={at().name}>{at().name}</span>
                      <span class="muted" role="status" title={lineOf(at())}>{lineOf(at())}</span>
                    </span>
                    <button type="button" class="quiet" title={`Remove ${at().name}`} aria-label={`Remove ${at().name}`} onClick={() => { setUploads(uploads().filter((u) => u.key !== key)); setNote(""); }}>
                      <Glyph c="✕" />
                    </button>
                  </li>
                );
              }}
            </For>
          </ul>
          <Show when={sight()}>
            <p class="muted">{sight()}</p>
          </Show>
        </Show>
        <Show when={note()}>
          <p class="attach-note" role="status">{note()}</p>
        </Show>
      </div>
    </Show>
  );
}

/** The paperclip: the browser's own dialog for choosing pictures. */
export function PictureButton(props: { disabled: boolean }) {
  let input!: HTMLInputElement;
  return (
    <Show when={picturesOffered()}>
      <span class="box-attach">
        <input
          ref={input}
          type="file"
          multiple
          hidden
          onChange={() => {
            addAll(input.files ?? []);
            input.value = "";
          }}
        />
        <button type="button" class="quiet" title="Attach files (or paste or drop them here)" aria-label="Attach files" disabled={props.disabled} onClick={() => input.click()}>
          <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M12.8 7.4 7.9 12.3a3 3 0 0 1-4.2-4.2l5.3-5.3a2 2 0 0 1 2.8 2.8l-5.2 5.2a1 1 0 0 1-1.4-1.4l4.6-4.6" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </button>
      </span>
    </Show>
  );
}

/** The files that went with a question, under its words. */
export function SentFiles(props: { files: Attachment[] }) {
  return (
    <ul class="sent-files" aria-label="Attached">
      <For each={props.files}>
        {(f) => (
          <li title={f.size ? `${f.name} · ${sizeText(f.size)}` : f.name}>
            <Show when={f.thumb} fallback={<span>{f.name}</span>}>
              <img src={f.thumb} alt={f.name} />
            </Show>
          </li>
        )}
      </For>
    </ul>
  );
}
