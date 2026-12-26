// The files a chat changed, and one of them at a time: its lines wrapped, asked for when it is opened.
import { For, Show, createEffect, createSignal, on } from "solid-js";
import { Codicon } from "../../icon";
import { app, ask, goTo, open, openRow, screen } from "../phone";
import { serves } from "../may";
import { BackHead, Nothing, Scroll, Waits } from "./parts";
import { title } from "./chat";

type File = { path: string; added: number; removed: number; created?: boolean; from?: string };
type Lines = [string, number, number, string][];

const name = (path: string) => path.split(/[/\\]/).pop() ?? path;
const folder = (path: string) => path.slice(0, path.length - name(path).length);

export function Changes() {
  const [said, setSaid] = createSignal<{ files: File[]; error?: string }>();
  const here = () => screen().at === "changes";
  createEffect(on(() => [here(), open()?.how, openRow()?.updated] as const, ([here, how]) => {
    if (!here || how !== "followed") return;
    void ask({ type: "phone_changes", row: open()!.row }).then((m) =>
      setSaid({ files: Array.isArray(m.files) ? (m.files as File[]) : [], error: (m.error ?? (m.type === "app_note" ? m.text : undefined)) as string | undefined }),
    );
  }));
  const away = () => !serves(app, "changes");
  return (
    <Show when={open()}>
      <BackHead title="Changed files" sub={title()} />
      <Scroll>
        <Show when={said() || away()} fallback={<Waits words="Looking for what changed" />}>
          <Show when={said()?.files.length} fallback={<Nothing title={said()?.error ?? (away() ? "The changed files are on the computer, and it cannot be asked now" : "No file was changed")} />}>
            <ul class="ph-files">
              <For each={said()!.files}>
                {(f) => (
                  <li>
                    <button type="button" class="ph-file" onClick={() => goTo({ at: "change", row: open()!.row, path: f.path })}>
                      <span class="path"><bdi>{name(f.path)}</bdi><span class="muted ph-small">{f.from ? `moved from ${f.from}` : folder(f.path)}{f.created ? " new file" : ""}</span></span>
                      <span class="ph-counts"><span class="in">+{f.added}</span> <span class="out">−{f.removed}</span></span>
                      <Codicon name="chevron-right" />
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </Show>
      </Scroll>
    </Show>
  );
}

export function Change() {
  const [lines, setLines] = createSignal<Lines>([]);
  const [said, setSaid] = createSignal<{ path: string; added?: number; removed?: number; next?: number; error?: string }>();
  const [asks, setAsks] = createSignal(false);
  const path = () => { const s = screen(); return s.at === "change" ? s.path : undefined; };
  const more = (path: string, from?: number) => {
    setAsks(true);
    void ask({ type: "phone_change", row: open()!.row, path, ...(from === undefined ? {} : { from }) }).then((m) => {
      if (path !== screenPath()) return;
      setAsks(false);
      if (Array.isArray(m.lines)) setLines((l) => [...(from === undefined ? [] : l), ...(m.lines as Lines)]);
      setSaid({ path, added: m.added as number, removed: m.removed as number, next: m.next as number | undefined, error: (m.error ?? (m.type === "app_note" ? m.text : undefined)) as string | undefined });
    });
  };
  const screenPath = path;
  createEffect(on(() => [path(), open()?.how] as const, ([p, how]) => {
    if (p === undefined || how !== "followed" || said()?.path === p) return;
    setLines([]);
    setSaid(undefined);
    more(p);
  }));
  const kind = (op: string) => ({ in: op === "+", out: op === "-", gap: op === "…" });
  return (
    <Show when={open() && path() !== undefined}>
      <BackHead title={name(path()!)} sub={<bdi>{folder(path()!) || "In the folder itself"}</bdi>}>
        <Show when={said()?.added !== undefined}><span class="ph-counts ph-small"><span class="in">+{said()!.added}</span> <span class="out">−{said()!.removed}</span></span></Show>
      </BackHead>
      <Scroll>
        <Show when={lines().length} fallback={
          <Show when={said() || !serves(app, "changes")} fallback={<Waits words="Looking at the file" />}>
            <Nothing title={said()?.error || (said() ? "Its lines are not shown: they did not change, or it is no text" : "The file is on the computer, and it cannot be asked now")} />
          </Show>
        }>
          <div class="diff-lines ph-diff" dir="ltr">
            <For each={lines()}>
              {([op, was, now, text]) => (
                <div class="diff-line" classList={kind(op)}>
                  <span class="n">{op === "…" ? "" : now || was}</span>
                  <span class="op">{op === "-" ? "−" : op === "…" ? "" : op}</span>
                  <span class="text">{op === "…" ? "…" : text}</span>
                </div>
              )}
            </For>
          </div>
          <Show when={said()?.next !== undefined}>
            <div class="ph-center"><button type="button" disabled={asks()} onClick={() => more(path()!, said()!.next)}>{asks() ? "Looking for more" : "Show more of this file"}</button></div>
          </Show>
          <Show when={said()?.error}><p class="ph-hint">{said()!.error}</p></Show>
        </Show>
      </Scroll>
    </Show>
  );
}
