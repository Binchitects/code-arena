// The head of an open chat, the same over its three faces: the way back, its name with how it stands, and the tabs.
import { For, Show, createEffect, createSignal, onCleanup } from "solid-js";
import { runningWords } from "../../answer";
import { items, session } from "../../stream";
import { app, beside, earlier, goFace, open, openRow } from "../phone";
import { facesOf, serves, stateLine } from "../may";
import type { Face } from "../nav";
import { folderName } from "../rows";
import { BackHead, Trouble } from "./parts";
import { way } from "../way";

/** Seconds, while something on the screen counts them. */
export const [second, setSecond] = createSignal(Date.now());

/** The list hears of a new name first. One that has none yet goes by its first words, as it will. */
export const title = () => {
  const first = items.find((x) => x.kind === "user" && !x.note);
  return openRow()?.title || open()?.title || (!earlier.before && first?.kind === "user" && first.text.trim().split("\n", 1)[0]!.slice(0, 80)) || beside.agents.at(-1)?.title || "Chat";
};

/** A question that the thread has no card of: a sub-agent's, a job's. */
export const asksBeside = () => {
  const r = openRow();
  return r?.state === "waiting" && !!r.ask && open()?.lost === undefined && serves(app, "answer") && !items.some((x) => (x.kind === "ask" && (!x.answer || (x.id as unknown) === r.ask)) || (x.kind === "question" && !x.closed));
};

const FACES: Record<Face, [words: string, name: string]> = { chat: ["Chat", "Chat"], changes: ["Changes", "Changes"], about: ["About", "About this chat"] };

export function ChatHead(props: { on: Face }) {
  const waits = () => asksBeside() || items.some((x) => (x.kind === "ask" && !x.answer) || (x.kind === "question" && !x.closed));
  createEffect(() => {
    if (!session.running) return;
    setSecond(Date.now());
    const t = setInterval(() => setSecond(Date.now()), 1000);
    onCleanup(() => clearInterval(t));
  });
  // A screen reader is told of a change, not of every second.
  const state = () => stateLine(openRow(), open()!, { running: session.running, words: session.startedAt === undefined ? "" : runningWords(session.startedAt, second()), waits: waits() });
  const where = () => folderName(open()?.folder ?? openRow()?.folder);
  const files = () => openRow()?.files?.count ?? 0;
  return (
    <>
      <div class="ph-chat-head">
        <BackHead
          bare
          title={title()}
          sub={<><span dir={way(where())}>{where()}</span><Show when={state()}><span class="ph-dot">·</span><span classList={{ "ph-live": session.running && !open()!.lost, "ph-asks": waits() }} role={session.running && !waits() ? undefined : "status"}>{state()}</span></Show></>}
        />
        <div class="ph-tabs" role="tablist" aria-label="This chat">
          <For each={facesOf(app, openRow(), open(), props.on)}>
            {(at) => (
              <button type="button" role="tab" aria-selected={props.on === at} aria-label={at === "changes" && files() ? `Changes, ${files()}` : FACES[at][1]} onClick={() => goFace(at)}>
                <span class="ph-tab-words">{FACES[at][0]}</span>
                <Show when={at === "changes" && files()}>{(n) => <span class="ph-badge calm">{n()}</span>}</Show>
              </button>
            )}
          </For>
        </div>
      </div>
      <Trouble />
    </>
  );
}
