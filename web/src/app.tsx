// Workflow mode: the conversation in one column, the box, one status line. A turn's tool calls fold into a line, and
// the questions the agent asks are cards in the thread. Coding mode (`coder.tsx`) has the same chat in its workbench.
import { For, Match, Show, Suspense, Switch, createEffect, createMemo, createRoot, createSignal, lazy, onCleanup, onMount } from "solid-js";
import { produce } from "solid-js/store";
import { type Command, type FileChange, type Several, aloneCalls, commandWords, comparable, commands, groups, lineOf, liveLine, noLines, pinned, severalWords, stateOf, summary, turnCalls, turnHidden, turnSteps } from "./calls";
import { REASONS, footerLine, footerTip, rateRequest, runningWords } from "./answer";
import { type Change, asks, choices, mark, more, moreLines, riskLine, said, shownArguments, waits } from "./ask";
import { percentShown, planShown } from "./shown";
import { openAsks, showsRow } from "./thread";
import { editorStatus } from "./editor-status";
import { Glyph } from "./glyph";
import { InFront } from "./in-front";
import { allThemes, choice, custom, pickerOpen, setChoice, setPickerOpen, setPreview } from "./theme-store";
import { BUILT_IN } from "./themes";
import {
  type Item,
  type Tool,
  chooseMode,
  commandsOpen,
  detail,
  hostStatus,
  items,
  jobOutput,
  lastOfQuestion,
  legacyChats,
  setLegacyChats,
  lastOfTurn,
  send,
  listen,
  session,
  setCommandsOpen,
  setDetail,
  setItems,
  tasks,
  toolCalls,
  vscode,
  askEarlier,
  earlierPages,
  paging,
  ask,
  reverted,
  revert,
  onInsert,
  projectGate,
  rewindPreview,
  workbenchMode,
} from "./stream";
import { toHost, inserted, loaderShown, panelOf, type Panel } from "./host";
import { Prose } from "./markdown-view";
import { follows } from "./follow";
import { type Back, previewKey, previewLines, rewindMessage } from "./rewind";
import { mayTakeFocus } from "./question";
import { PullRequest } from "./pr-view";
import { PullRequestWatch } from "./pr-watch-view";
import { QuestionItem } from "./question-view";
import { PictureButton, PictureChips, SentFiles, attached, attaching, picturesInto, putBack, sendWithPictures } from "./attach-view";
import { ModelMenu } from "./model-menu-view";
import { draftKeeper } from "./draft.ts";
import { LiveLine, MetricsButton, MetricsPanel } from "./metrics-view";
import { metrics } from "./metrics";
import { SchedulesButton } from "./schedules-view";
import { createSlash } from "./slash-view";
import { Panels } from "./panels-view";
import { AccountButton, AccountPanel } from "./account-view";
import { RestrictedBanner, TrustDialogs } from "./trust-view";
import { pageKey, panel as viewPanel } from "./panel-store";
import { MoreButton, PanelsHost } from "./panels/view";
import { wirePanelCommands } from "./panels/store";

const MODES = ["ask", "auto-edit", "plan", "yolo"];

/** What the box holds: Edit puts a question back in it. */
const [draft, setDraft] = createSignal("");

// Kept by the program for the session, and back in an empty box after a reload or a power cut.
const drafts = draftKeeper((text) => send({ type: "keep_draft", text }));
listen((m) => {
  if (m.type !== "draft" || draft()) return;
  drafts.restored(String(m.text));
  setDraft(String(m.text));
});
createRoot(() => createEffect(() => drafts.changed(draft())));

/** Now, moved on once a second while a turn runs (nothing ticks otherwise): what its time is counted to. */
const [now, setNow] = createSignal(Date.now());

/** How long the running turn has run ("12 s"); empty when none runs. */
const runningFor = () => (session.running && session.startedAt !== undefined ? runningWords(session.startedAt, now()) : "");

/** A thumb, up or down (turned over), filled when it is the one given. */
function Thumb(props: { up: boolean; given: boolean }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ transform: props.up ? undefined : "rotate(180deg)" }}>
      <path
        d="M14 9V5a3 3 0 0 0-3-3l-4 9v11h11.28a2 2 0 0 0 2-1.7l1.38-9a2 2 0 0 0-2-2.3zM7 22H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h3"
        fill={props.given ? "currentColor" : "none"}
        stroke="currentColor"
        stroke-width="2"
        stroke-linejoin="round"
      />
    </svg>
  );
}

/** The thumbs under a question's last answer (or one that holds its rating), and the box one opens: a reason for a
 * down vote, some words, and whether the admins may read the chat (only when it is kept in Arena). Every session's
 * answers can be rated; the answer before the first question (a job's end) is question 0's, and a goal's run is
 * a question's own. */
function Rate(props: { item: Extract<Item, { kind: "assistant" }>; onOpen?: (open: boolean) => void }) {
  const [side, setSide] = createSignal<boolean | undefined>(undefined);
  createEffect(() => props.onOpen?.(side() !== undefined));
  onCleanup(() => props.onOpen?.(false));
  const [reason, setReason] = createSignal("");
  const [comment, setComment] = createSignal("");
  const [share, setShare] = createSignal(false);
  const q = () => props.item.q ?? 0;
  const thumb = (up: boolean) => {
    if (props.item.q === undefined) return;
    if (side() === up) return void setSide(undefined);
    if (props.item.rating?.up !== up) send(rateRequest(q(), up));
    // The box opens with what was said with this side before.
    const said = props.item.rating?.up === up ? props.item.rating : undefined;
    setReason(said?.reason ?? "");
    setComment(said?.comment ?? "");
    setShare(!!said?.share);
    setSide(up);
  };
  const go = () => {
    send(rateRequest(q(), side()!, reason(), comment(), share(), session.rating.arena));
    setSide(undefined);
  };
  const back = () => {
    send(rateRequest(q(), null));
    setSide(undefined);
  };
  return (
    <>
      <span class="thumbs">
        <button
          class="quiet small"
          classList={{ given: props.item.rating?.up === true }}
          aria-pressed={props.item.rating?.up === true}
          title={props.item.rating?.up === true ? "You liked this answer: say what was good, or take it back" : "Good answer"}
          aria-label="Good answer"
          onClick={() => thumb(true)}
        >
          <Thumb up given={props.item.rating?.up === true} />
        </button>
        <button
          class="quiet small"
          classList={{ given: props.item.rating?.up === false }}
          aria-pressed={props.item.rating?.up === false}
          title={props.item.rating?.up === false ? "You rated this answer down: say why, or take it back" : "Bad answer"}
          aria-label="Bad answer"
          onClick={() => thumb(false)}
        >
          <Thumb up={false} given={props.item.rating?.up === false} />
        </button>
      </span>
      <Show when={side() !== undefined}>
        <div class="card rate" role="group" aria-label="Rate this answer">
          <strong>{side() ? "What was good" : "What was wrong"}</strong>
          <Show when={side() === false}>
            <div class="reasons">
              <For each={REASONS}>
                {([value, words]) => (
                  <button class="chip" classList={{ on: reason() === value }} onClick={() => setReason(reason() === value ? "" : value)}>
                    {words}
                  </button>
                )}
              </For>
            </div>
          </Show>
          <input
            placeholder="Tell more (optional)"
            value={comment()}
            onInput={(e) => setComment(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") go();
              else if (e.key === "Escape") setSide(undefined);
            }}
          />
          <Show
            when={session.rating.arena}
            fallback={<p class="muted">Kept with this session, and told to Arena once the chat is kept there.</p>}
          >
            <label class="share">
              <input type="checkbox" checked={share()} onChange={(e) => setShare(e.currentTarget.checked)} />
              Share this chat with the admins
            </label>
          </Show>
          <div class="buttons">
            <button class="quiet" onClick={back}>Take back</button>
            <span class="grow" />
            <button class="primary" onClick={go}>Send</button>
          </div>
        </div>
      </Show>
    </>
  );
}

/** Tokens as people read them: 900, 18.2k, 131k. */
export function short(n: number): string {
  if (n < 1000) return String(n);
  const k = n / 1000;
  return k >= 100 || Math.abs(k - Math.round(k)) < 0.05 ? `${Math.round(k)}k` : `${k.toFixed(1)}k`;
}

/** The questions in the thread not answered yet, worked out once a change of the list, for the calls that wait. */
const questions = createRoot(() => createMemo(() => openAsks(items), [], {
  equals: (a, b) => a.length === b.length && a.every(([t, s], i) => t === b[i][0] && s === b[i][1]),
}));

/** The clock of the calls that run: their seconds, said live. It moves while a turn runs. */
const [callsNow, setCallsNow] = createSignal(performance.now());
let ticking: ReturnType<typeof setInterval> | undefined;
createRoot(() =>
  createEffect(() => {
    if (session.running && !ticking) ticking = setInterval(() => setCallsNow(performance.now()), 1000);
    if (!session.running && ticking) {
      clearInterval(ticking);
      ticking = undefined;
    }
  }),
);

/** One call as its line under the answer: its name, its subject, and where it stands in words. */
function CallHead(props: { tool: Tool; running: boolean }) {
  const state = () => stateOf(props.tool, props.running);
  const mark = () => ({ done: "✓", failed: "✗", denied: "⊘", interrupted: "⊘", waiting: "?", running: "" })[state()];
  return (
    <div class="tool-head" classList={{ failed: state() === "failed" || state() === "denied" }}>
      <Show when={state() === "running"} fallback={<span class="mark" aria-hidden="true"><Glyph c={mark()} /></span>}>
        <span class="spinner" aria-hidden="true" />
      </Show>
      <span class="tool-name">{props.tool.name}</span>
      <code class="subject">{props.tool.subject}</code>
      <span class="muted">{lineOf(props.tool, props.running).split(" · ").slice(1).join(" · ")}</span>
    </div>
  );
}

/** In the editor: what a call changed in its file, with the buttons that open it there or put it back. */
function Changes(props: { tool: Tool }) {
  const c = () => props.tool.change!;
  const id = () => props.tool.id;
  return (
    <div class="changes">
      <button class="link" title="Open the file" onClick={() => ask(toHost.openFromTop(c().path))}>{c().path}</button>
      <span class="muted">{c().created ? "new file" : ""} +{c().added} −{c().removed}</span>
      <Show when={id()}>
        {(call) => (
          <>
            <button onClick={() => ask(toHost.diff(call(), c().path))}>Open in editor</button>
            <Show when={!reverted[call()]?.ok}>
              <button onClick={() => revert(call(), c().path)}>Revert</button>
            </Show>
            <Show when={reverted[call()]}>
              <span class="muted" role="status">{reverted[call()]?.text}</span>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

/** What a change of several files did: folded to how many and its totals, a row for each file, and each file's lines when
 * it is opened. None is taken back alone, which would break the rest. */
function SeveralChanges(props: { tool: Tool; several: Several }) {
  const [open, setOpen] = createSignal(false);
  return (
    <div class="several">
      <button class="tools-line" aria-expanded={open()} onClick={() => setOpen(!open())}>
        <span class="chevron"><Glyph c={open() ? "▾" : "▸"} /></span>
        Changes to {severalWords(props.several)}
      </button>
      <Show when={open()}>
        <ul class="several-files">
          <For each={props.several.files}>{(f) => <OneOfSeveral file={f} call={props.tool.id} />}</For>
          <Show when={props.several.more}>{(n) => <li class="muted">… and {n()} more {n() === 1 ? "file" : "files"}</li>}</Show>
          <li class="muted">To take it back, rewind to before its request: all of its files go back together.</li>
        </ul>
      </Show>
    </div>
  );
}

function OneOfSeveral(props: { file: FileChange; call?: string }) {
  const [open, setOpen] = createSignal(false);
  const f = () => props.file;
  return (
    <li>
      <div class="several-file">
        <button class="tools-line" aria-expanded={open()} onClick={() => setOpen(!open())}>
          <span class="chevron"><Glyph c={open() ? "▾" : "▸"} /></span>
          <span class="path">{f().from ? `${f().from} → ${f().path}` : f().path}</span>
          <Show when={!f().named}><span class="muted">+{f().added} −{f().removed}</span></Show>
        </button>
        <Show when={vscode}>
          <button class="link" onClick={() => ask(toHost.openFromTop(f().path))}>Open</button>
          <Show when={props.call && comparable(f())}>
            <button class="link" onClick={() => ask(toHost.diff(props.call!, f().path))}>Compare</button>
          </Show>
        </Show>
      </div>
      <Show when={open()}>
        <Show when={noLines(f())} fallback={<DiffLines change={{ ...f(), heads: [] }} />}>
          {(words) => <span class="muted">{words()}</span>}
        </Show>
      </Show>
    </li>
  );
}

/** A small line icon of the question's card: a watch (how a command waits), a shield or a warning (Laya's reading). */
function AskIcon(props: { name: "watch" | "shield" | "warning" }) {
  const d = {
    watch: "M12 7v5l3 2M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z",
    shield: "M12 3l7 3v5c0 4.5-3 8.3-7 10-4-1.7-7-5.5-7-10V6z",
    warning: "M12 4l9 16H3zM12 10v4M12 17v.5",
  }[props.name];
  return (
    <svg class="ask-icon" width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
      <path d={d} fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

/** One change of an edit that is asked about: what is said of it, and its lines, "-" and red out, "+" and green in. */
function DiffLines(props: { change: Change }) {
  const op = (s: string) => ({ "-": "out", "+": "in", "…": "gap" })[s] ?? "";
  return (
    <>
      <For each={props.change.heads}>{(h) => <span class="muted">{h}</span>}</For>
      <Show when={props.change.lines.length || props.change.more}>
        <div class="diff-lines" classList={{ numbered: props.change.numbered }}>
          <For each={props.change.lines}>
            {(l) => (
              <div class={`diff-line ${op(l.op)}`}>
                <Show when={props.change.numbered}>
                  <span class="n">{l.old || ""}</span>
                  <span class="n">{l.new || ""}</span>
                </Show>
                <span class="op">{l.op === "…" ? "⋮" : l.op}</span>
                <span class="text">{l.text}</span>
              </div>
            )}
          </For>
          <Show when={props.change.more}>{(n) => <div class="diff-more">{moreLines(n())}</div>}</Show>
        </div>
      </Show>
    </>
  );
}

/** What the question asks about: its title, the subject, how a command waits, Laya's reading of it and what else the
 * call was asked with. */
function AskAbout(props: { item: Extract<Item, { kind: "ask" }> }) {
  const shown = () => shownArguments(more(props.item));
  return (
    <>
      <Show when={props.item.title} fallback={<span class="tool-name">{props.item.tool}</span>}>
        <strong class="ask-title">{props.item.title}</strong>
      </Show>
      <code class="ask-subject">{props.item.subject}</code>
      <Show when={waits(props.item)}>
        {(w) => (
          <div class="ask-line">
            <AskIcon name="watch" /> {w()}
          </div>
        )}
      </Show>
      <Show when={props.item.risk}>
        {(r) => (
          <div class="ask-line" classList={{ risky: asks(r()) }}>
            <AskIcon name={asks(r()) ? "warning" : "shield"} /> <span>{riskLine(r())}</span>
          </div>
        )}
      </Show>
      <Show when={shown().short.length || shown().code.length || shown().rest}>
        <div class="ask-args">
          <For each={shown().short}>
            {([k, v]) => (
              <div class="ask-arg">
                <span class="muted">{k}</span> <code>{v}</code>
              </div>
            )}
          </For>
          <For each={shown().code}>
            {([k, v]) => (
              <>
                <span class="muted">{k}</span>
                <pre class="code">{v}</pre>
              </>
            )}
          </For>
          <Show when={shown().rest}>{(j) => <pre class="code">{j()}</pre>}</Show>
        </div>
      </Show>
      <Show when={props.item.change}>
        {(all) => (
          <div class="ask-args" classList={{ many: all().length > 1 }}>
            <For each={all()}>{(c) => <DiffLines change={c} />}</For>
          </div>
        )}
      </Show>
    </>
  );
}

/** The question answered: one quiet row (what was said, and what about) that opens to the question again; nothing
 * where the call's own line says it (`showsRow`): a plain Allow, or a Deny, of a call not read as risky. */
function Answered(props: { item: Extract<Item, { kind: "ask" }>; answer: string }) {
  const [open, setOpen] = createSignal(false);
  return (
    <Show when={showsRow(items, props.item)}>
      <div class="answered">
        <button class="ask-row" classList={{ denied: props.answer === "no" }} aria-expanded={open()} onClick={() => setOpen(!open())}>
          <span class="chevron"><Glyph c={open() ? "▾" : "▸"} /></span>
          <span class="mark" aria-hidden="true"><Glyph c={{ check: "✓", denied: "⊘", info: "ℹ" }[mark(props.answer)]} /></span>
          <span class="said">{said(props.answer)}</span>
          <code class="subject">{props.item.subject.split("\n")[0]}</code>
        </button>
        <Show when={open()}>
          <div class="card ask asked" role="group" aria-label="The agent asked">
            <AskAbout item={props.item} />
            {/* A standing grant says what it spares, as it was offered. */}
            <Show when={props.answer === "always" && props.item.always}>{(a) => <p class="spares">{a()}</p>}</Show>
          </div>
        </Show>
      </div>
    </Show>
  );
}

function Ask(props: { item: Extract<Item, { kind: "ask" }> }) {
  const answer = (a: string) => send({ type: "answer", id: props.item.id, answer: a });
  return (
    <Show when={!props.item.answer} fallback={<Answered item={props.item} answer={props.item.answer ?? ""} />}>
      <div class="card ask" role="group" aria-label="The agent asks">
        <AskAbout item={props.item} />
        <div class="buttons">
          <For each={choices(props.item)}>
            {([words, reply, style]) => (
              <button class={style} onClick={() => answer(reply)}>{words}</button>
            )}
          </For>
        </div>
        <Show when={props.item.always}>{(a) => <p class="spares">{a()}</p>}</Show>
      </div>
    </Show>
  );
}

function Assistant(props: { item: Extract<Item, { kind: "assistant" }>; index: number }) {
  const turn = () => session.running;
  const parts = () => groups(props.item.tools, turn());
  const alone = () => aloneCalls(props.item.tools, turn(), questions);
  // The foot (the turn's time, the thumbs) shows on hover or focus; it stays while rated or while its Rate card is open.
  const [rating, setRating] = createSignal(false);
  const line = () => parts().line.map((i) => props.item.tools[i]);
  // Opened by the person, else as the setting says: hidden draws no line until opened by the turn's Show.
  const open = () => props.item.open ?? toolCalls() === "expanded";
  const drawn = () => toolCalls() !== "hidden" || props.item.open === true;
  // A line of one call that failed says so itself ("Ran make · exit 2"), as the native window's: pinned only hidden.
  const pins = () =>
    drawn() && (open() || line().length === 1) ? [] : pinned(line(), turn()).map((i) => line()[i]);
  // The turn's time under its last answer; the thumbs under its question's last (a note's turn after it is part of
  // that answer), or under the one that holds the rating.
  const took = () => (lastOfTurn(items, props.index) ? props.item.usage : undefined);
  const rates = () =>
    session.rating.can &&
    props.item.q !== undefined &&
    (!!props.item.rating || (lastOfQuestion(items, props.index) && (!!props.item.usage || !session.running)));
  const listId = `calls-${props.index}`;
  // Whether the turn ran a command: the hidden line then also opens the Commands list.
  const turnCommands = (index: number) =>
    commands(
      turnSteps(items, index).flatMap((i) => {
        const x = items[i];
        return x.kind === "assistant" ? [x.tools] : [];
      }),
      [],
      false,
    ).length > 0;
  return (
    <div class="assistant">
      <Show when={line().length && drawn()}>
        <button
          class="tools-line"
          aria-expanded={open()}
          aria-controls={listId}
          onClick={() =>
            setItems(
              props.index,
              produce((x) => {
                if (x.kind === "assistant") x.open = !open();
              }),
            )
          }
        >
          <span class="chevron"><Glyph c={open() ? "▾" : "▸"} /></span>
          {summary(line(), turn())}
          <Show when={liveLine(line(), turn(), callsNow())}>
            {(l) => (
              <span class="live" role="status">
                <span class="spinner" aria-hidden="true" /> <span class="live-words">{l()}</span>
              </span>
            )}
          </Show>
        </button>
        <Show when={open()}>
          <ul class="tools" id={listId}>
            <For each={line()}>
              {(t) => (
                <li>
                  <CallHead tool={t} running={turn()} />
                  <Show when={t.by}><div class="muted">Decided by: {t.by}</div></Show>
                  <Show when={t.text}>
                    <pre class="result">{t.text}{t.cut ? "\n…" : ""}</pre>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Show>
      <Show when={pins().length}>
        <ul class="tools pinned" aria-label="Failed calls">
          <For each={pins()}>{(t) => <li><CallHead tool={t} running={turn()} /></li>}</For>
        </ul>
      </Show>
      <Show when={vscode}>
        <For each={props.item.tools.filter((t) => t.change)}>{(t) => <Changes tool={t} />}</For>
      </Show>
      <For each={props.item.tools}>
        {(t) => <Show when={t.ok !== false && t.several}>{(s) => <SeveralChanges tool={t} several={s()} />}</Show>}
      </For>
      <Show when={alone().length}>
        <ul class="tools">
          <For each={alone()}>{(t) => <li><CallHead tool={t} running={turn()} /></li>}</For>
        </ul>
      </Show>
      <Show when={toolCalls() === "hidden" && lastOfTurn(items, props.index) && turnCalls(items, props.index) && turnHidden(items, props.index)}>
        <div class="muted hidden-calls">
          {turnCalls(items, props.index) === 1 ? "1 tool call" : `${turnCalls(items, props.index)} tool calls`} ·{" "}
          <button
            class="link"
            onClick={() =>
              setItems(
                produce((l) => {
                  for (const i of turnSteps(l, props.index)) {
                    const x = l[i];
                    if (x.kind === "assistant") x.open = true;
                  }
                }),
              )
            }
          >
            Show
          </button>
          <Show when={turnCommands(props.index)}>
            {" "}
            ·{" "}
            <button class="link" onClick={() => setCommandsOpen(true)}>
              Commands
            </button>
          </Show>
        </div>
      </Show>
      <Show when={props.item.text}>
        <Prose text={props.item.text} />
      </Show>
      <Show when={took() || rates()}>
        <div class="answer-foot" classList={{ held: !!props.item.rating || rating() }}>
          <Show when={took()}>
            {/* With no thumbs, the time itself takes the keys, so that they can show the foot. */}
            {(u) => <span class="took" tabindex={rates() ? undefined : 0} title={footerTip(u())}>{footerLine(u())}</span>}
          </Show>
          <Show when={rates()}>
            <Rate item={props.item} onOpen={setRating} />
          </Show>
        </div>
      </Show>
    </div>
  );
}

/** One of the person's messages, with what can be done from it: Edit, Answer again, Rewind to here. */
function User(props: { item: Extract<Item, { kind: "user" }> }) {
  const [choosing, setChoosing] = createSignal(false);
  const q = () => props.item.q;
  const [overwrite, setOverwrite] = createSignal(false);
  const [asked, setAsked] = createSignal("");
  const preview = () => (rewindPreview()?.key === asked() ? rewindPreview() : undefined);
  const choose = () => {
    const open = !choosing();
    setChoosing(open);
    if (!open) return;
    setOverwrite(false);
    setAsked(previewKey());
    send({ type: "rewind_preview", q: q(), key: asked() });
  };
  const rewind = (what: Back) => {
    setChoosing(false);
    send(rewindMessage(q(), what, overwrite()));
  };
  return (
    <div class="user-wrap">
      <div class="user" dir="auto">{props.item.text}</div>
      <Show when={props.item.attachments}>{(f) => <SentFiles files={f()} />}</Show>
      <Show when={q() && !session.running}>
        <div class="user-actions">
          <button
            class="quiet small"
            title="Go back to before this message, and put it in the box to change it"
            onClick={() => {
              send({ type: "rewind", q: q(), what: "both" });
              setDraft(props.item.text);
              putBack(props.item.attachments);
            }}
          >
            Edit
          </button>
          <button
            class="quiet small"
            title="Go back to before this message, and ask it again"
            disabled={projectGate().held}
            onClick={() => {
              if (projectGate().held) return;
              // As it was asked: with new words it would lose the lines, and after a restart the pictures, it was sent with.
              send({ type: "again", q: q() });
            }}
          >
            Answer again
          </button>
          <button class="quiet small" onClick={choose} aria-expanded={choosing()}>
            Rewind to here
          </button>
        </div>
      </Show>
      <Show when={choosing()}>
        <div class="card rewind" role="group" aria-label="Rewind to before this message">
          <p>Go back to before this message? What came after it goes; the files the agent wrote are put back.</p>
          <For each={previewLines(preview())}>{(line) => <p>{line}</p>}</For>
          <Show when={preview()?.changed.length}>
            <p>
              <label>
                <input type="checkbox" checked={overwrite()} onChange={(e) => setOverwrite(e.currentTarget.checked)} />{" "}
                Put these back too: those changes are lost
              </label>
            </p>
          </Show>
          <div class="buttons">
            <button class="primary" onClick={() => rewind("both")}>Conversation and code</button>
            <button onClick={() => rewind("chat")}>Conversation only</button>
            <button onClick={() => rewind("code")}>Code only</button>
            <button class="quiet" onClick={() => setChoosing(false)}>Cancel</button>
          </div>
        </div>
      </Show>
    </div>
  );
}

/** How full the window is, as a ring; the share at which it compacts marked. */
function Ring() {
  const share = () => {
    const c = session.context;
    return c && c.size ? Math.min(1, c.used / c.size) : 0;
  };
  const high = () => share() * 100 >= (session.context?.compact_at ?? 90);
  const r = 7;
  const around = 2 * Math.PI * r;
  return (
    <button
      class="ring"
      title={session.context ? `Context: ${Math.round(share() * 100)}%, ${short(session.context.used)} of ${short(session.context.size)} tokens${session.context.compact_at ? `, compacts at ${session.context.compact_at}%` : ""}` : "Context"}
      aria-label={session.context ? `Context, ${Math.round(share() * 100)}% used` : "Context"}
      aria-expanded={detail.open}
      onClick={() => {
        const open = !detail.open;
        setDetail("open", open);
        if (open) send({ type: "context" });
      }}
    >
      <svg width="18" height="18" viewBox="0 0 18 18" aria-hidden="true">
        <circle cx="9" cy="9" r={r} class="ring-back" />
        <circle
          cx="9"
          cy="9"
          r={r}
          class="ring-used"
          classList={{ high: high() }}
          stroke-dasharray={`${share() * around} ${around}`}
          transform="rotate(-90 9 9)"
        />
      </svg>
      <Show when={percentShown(share(), high())}>
        <span>{Math.round(share() * 100)}%</span>
      </Show>
    </button>
  );
}

/** What fills the next request: by kind, the biggest messages, and Compact now. */
function ContextPanel() {
  const total = () => (detail.data?.kinds ?? []).reduce((a, k) => a + k.tokens, 0) || 1;
  return (
    <section class="context-panel" aria-label="Context">
      <header>
        <strong>Context</strong>
        <Show when={detail.data}>
          {(d) => (
            <span class="muted">
              {short(d().context.used)} of {short(d().context.size)} tokens
              {d().context.compact_at ? ` · compacts at ${d().context.compact_at}%` : ""}
            </span>
          )}
        </Show>
        <span class="grow" />
        <button class="small" disabled={session.running} onClick={() => send({ type: "compact" })}>
          Compact now
        </button>
        <button class="quiet small" aria-label="Close" onClick={() => setDetail("open", false)}>
          <Glyph c="✕" />
        </button>
      </header>
      <Show when={detail.data} fallback={<p class="muted">Counting…</p>}>
        {(d) => (
          <>
            <ul class="kinds">
              <For each={d().kinds.filter((k) => k.tokens > 0)}>
                {(k) => (
                  <li>
                    <span class="kind">{k.kind}</span>
                    <span class="meter">
                      <span style={{ width: `${(100 * k.tokens) / total()}%` }} />
                    </span>
                    <span class="num">{short(k.tokens)}</span>
                  </li>
                )}
              </For>
            </ul>
            <Show when={d().biggest.length}>
              <p class="muted small-heading">The biggest messages</p>
              <ul class="biggest">
                <For each={d().biggest}>
                  {(b) => (
                    <li>
                      <span class="num">{short(b.tokens)}</span>
                      <span class="role">{b.role}</span>
                      <span class="start">{b.start}</span>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}

function Box() {
  const text = draft;
  const setText = setDraft;
  let area!: HTMLTextAreaElement;
  let form!: HTMLFormElement;
  const over = picturesInto(() => form);
  const grow = () => {
    area.style.height = "auto";
    area.style.height = `${Math.min(area.scrollHeight, 240)}px`;
  };
  const submit = () => {
    const t = text().trim();
    if ((!t && !attached()) || attaching() || projectGate().held) return;
    // A command typed here carries this page's mark: the view it opens is opened here, and not by another face.
    if (attached()) {
      if (!sendWithPictures(t, t.startsWith("/") ? pageKey : undefined)) return;
    } else send(t.startsWith("/") ? { type: "send", text: t, key: pageKey } : { type: "send", text: t });
    setText("");
    queueMicrotask(grow);
  };
  const slash = createSlash({ text, setText, area: () => area, changed: () => queueMicrotask(grow) });
  onMount(() => area.focus());
  // The editor asked for text in the box (an added selection or file): it goes at the end, and the box takes the focus.
  onMount(() => {
    if (!vscode) return;
    const off = onInsert((add) => {
      setText(inserted(text(), String(add)));
      area.focus();
    });
    onCleanup(off);
  });
  // A question put back by Edit: the box grows to it and takes the focus.
  createEffect(() => {
    draft();
    queueMicrotask(() => {
      grow();
      if (document.activeElement !== area) area.focus();
    });
  });
  return (
    <>
    <Show when={projectGate().held}>
      <p class="gate" role="status">
        {projectGate().text}{" "}
        <button type="button" class="primary small" onClick={() => ask(toHost.command("chooseProject"))}>
          Choose project
        </button>
      </p>
    </Show>
    <form
      ref={form}
      class="box"
      classList={{ over: over() }}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      {slash.menu()}
      <PictureChips />
      <textarea
        ref={area}
        {...slash.aria()}
        rows={1}
        value={text()}
        disabled={projectGate().held}
        placeholder={projectGate().held ? "Choose an Arena project to start" : session.running ? "Sent while it works…" : "Ask Code Arena…  (/ for commands)"}
        aria-label="Message"
        onInput={(e) => {
          setText(e.currentTarget.value);
          slash.track(e.currentTarget);
          grow();
        }}
        onKeyUp={(e) => slash.track(e.currentTarget)}
        onClick={(e) => slash.track(e.currentTarget)}
        onKeyDown={(e) => {
          // The `/` menu takes its keys (arrows, Tab, Enter on a row, Escape) before the box's own.
          if (slash.key(e)) return;
          if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
            e.preventDefault();
            submit();
          } else if (e.key === "Escape" && session.running) {
            send({ type: "stop" });
          }
        }}
      />
      <PictureButton disabled={projectGate().held} />
      <Show
        when={session.running}
        fallback={
          <button type="submit" class="primary" title={attaching() ? "A picture is still on its way" : undefined} disabled={(!text().trim() && !attached()) || attaching() || !session.connected || projectGate().held}>
            Send
          </button>
        }
      >
        <button type="button" onClick={() => send({ type: "stop" })}>
          Stop
        </button>
      </Show>
    </form>
    </>
  );
}

function Status() {
  return (
    <footer class="status">
      <span class="dot" classList={{ on: session.connected }} role="img" aria-label={session.connected ? "Connected" : "Connecting"} title={session.connected ? "Connected" : "Connecting…"} />
      <ModelMenu />
      <label class="pick" title="The mode: what runs without asking">
        <span class="sr">Mode</span>
        <select value={session.mode} onChange={(e) => send({ type: "mode", mode: e.currentTarget.value })}>
          <For each={MODES}>{(m) => <option value={m}>{m}</option>}</For>
        </select>
      </label>
      <Ring />
      <SchedulesButton />
      <AccountButton />
      <MoreButton />
      <span class="folder" title={session.folder}>{session.folder.split("/").pop()}</span>
      <Show when={session.branch}>
        {(b) => <span class="branch" title="The git branch"><Glyph c="⎇" /> {b()}</span>}
      </Show>
      <Show when={editorStatus.shown}>
        <span class="editor-status">
          <span>
            Ln {editorStatus.line}, Col {editorStatus.column}
          </span>
          <span>{editorStatus.indent}</span>
          <span>UTF-8</span>
          <span>{editorStatus.eol}</span>
          <span>{editorStatus.language}</span>
        </span>
      </Show>
      <Show when={runningFor()}>
        <span class="last" title="How long this turn has run">{runningFor()}</span>
        <LiveLine />
      </Show>
      <MetricsButton />
      <Show when={!session.running && session.lastTurn}>
        {(t) => (
          <span class="last">
            {(t().ms / 1000).toFixed(1)} s · {t().prompt.toLocaleString()} in
            {t().cached ? ` (${Math.round((100 * t().cached) / Math.max(1, t().prompt))}% cached)` : ""} · {t().completion.toLocaleString()} out
          </span>
        )}
      </Show>
    </footer>
  );
}

/** Whether the person writes nothing: a question that comes may then take the keyboard from the box. */
const idle = () => {
  const at = document.activeElement;
  const place = !at || at === document.body ? "nowhere" : at.closest(".box") ? "box" : "elsewhere";
  return mayTakeFocus({ page: document.hasFocus(), writing: !!draft() || attached() || attaching(), place });
};

/** The conversation, kept at its end while the person is there. */
function Thread() {
  let thread!: HTMLDivElement;
  let column!: HTMLDivElement;
  let stick = true;
  // How tall the thread was when it was last put at its end.
  let tall = 0;
  // Followed as what it draws grows (words streamed, a call, a line opened), told by the column's size: not by
  // reading the whole thread at each change, which grows with it.
  onMount(() => {
    const grown = new ResizeObserver(() => {
      if (!stick) return;
      thread.scrollTop = thread.scrollHeight;
      tall = thread.scrollHeight;
    });
    grown.observe(column);
    // The box takes room from it (its pictures, the bars over it): the end stays in sight.
    grown.observe(thread);
    onCleanup(() => grown.disconnect());
  });
  // Earlier turns are put before the thread: what the person reads stays where it was, by the height they added.
  let anchor: number | undefined;
  const more = () => {
    const before = thread.scrollHeight - thread.scrollTop;
    if (askEarlier()) anchor = before;
  };
  let pages = earlierPages();
  createEffect(() => {
    const n = earlierPages();
    if (n === pages) return;
    pages = n;
    if (anchor !== undefined) thread.scrollTop = thread.scrollHeight - anchor;
    anchor = undefined;
  });
  return (
    <main
      class="thread"
      ref={thread}
      onScroll={() => {
        const now = thread.scrollHeight;
        stick = follows(stick, now - thread.scrollTop - thread.clientHeight, tall, now);
        if (thread.scrollTop < 120) more();
      }}
      aria-live={paging().loading ? "off" : "polite"}
    >
      <div class="column" ref={column}>
        <Show when={paging().earlier > 0}>
          <div class="earlier">
            <button type="button" class="quiet small" disabled={paging().loading} onClick={more}>
              {paging().loading ? "Loading earlier messages…" : `Show earlier messages (${paging().earlier} earlier turn${paging().earlier === 1 ? "" : "s"})`}
            </button>
          </div>
        </Show>
        <Show when={!items.length}>
          <div class="empty">
            <h1>Code Arena</h1>
            <p>Ask about this project, or ask for a change. The agent reads, edits and runs commands as your mode allows.</p>
          </div>
        </Show>
        <For each={items}>
          {(item, i) => (
            <Switch>
              <Match when={item.kind === "user" && item}>{(u) => <User item={u()} />}</Match>
              <Match when={item.kind === "assistant" && item}>{(a) => <Assistant item={a()} index={i()} />}</Match>
              <Match when={item.kind === "ask" && item}>{(a) => <Ask item={a()} />}</Match>
              <Match when={item.kind === "question" && item}>{(q) => <QuestionItem item={q()} takesFocus={idle} />}</Match>
              <Match when={item.kind === "queued" && item}>
                {(q) => (
                  <div class="user queued">
                    {q().text}
                    <Show when={q().attachments}>{(f) => <SentFiles files={f()} />}</Show>
                    <span class="tag">Sent while it worked</span>
                  </div>
                )}
              </Match>
              <Match when={item.kind === "notice" && item}>{(n) => <div class="notice">{n().text}</div>}</Match>
              <Match when={item.kind === "error" && item}>{(e) => <div class="error">{e().text}</div>}</Match>
            </Switch>
          )}
        </For>
        <PullRequest />
        <PullRequestWatch />
        <Show when={session.running && !items.some((x, i) => i === items.length - 1 && x.kind === "assistant" && x.text)}>
          <div class="working">
            <span class="spinner" /> Working… <span class="took">{runningFor()}</span> <LiveLine />
          </div>
        </Show>
      </div>
    </main>
  );
}

const STEP_MARK: Record<string, string> = { done: "✓", doing: "◐", blocked: "✗", todo: "○" };

/** Slim bars above the box while there is something to show: the plan (or one an earlier session left), the
 * checklist, the goal, the jobs. */
function Bars() {
  const [planOpen, setPlanOpen] = createSignal(false);
  const [listOpen, setListOpen] = createSignal(false);
  const done = () => tasks.plan?.steps.filter((s) => s.status === "done").length ?? 0;
  const running = () => tasks.jobs.filter((j) => j.running);
  return (
    <div class="bars">
      <Show when={planShown(tasks.plan) && tasks.plan}>
        {(plan) => (
          <div class="bar">
            <button class="bar-line" aria-expanded={planOpen()} onClick={() => setPlanOpen(!planOpen())}>
              <span class="chevron"><Glyph c={planOpen() ? "▾" : "▸"} /></span>
              <strong>Plan</strong> {plan().title}
              <span class="muted">
                {" "}
                · {done()} of {plan().steps.length} done{plan().review === "proposed" ? " · waiting for your review" : ""}
              </span>
              <span class="progress" aria-hidden="true">
                <span style={{ width: `${(100 * done()) / Math.max(1, plan().steps.length)}%` }} />
              </span>
            </button>
            <Show when={planOpen()}>
              <ol class="steps">
                <For each={plan().steps}>
                  {(s) => (
                    <li classList={{ [s.status]: true }}>
                      <span class="mark" aria-hidden="true"><Glyph c={STEP_MARK[s.status] ?? "○"} /></span> {s.title}
                    </li>
                  )}
                </For>
              </ol>
            </Show>
          </div>
        )}
      </Show>
      <Show when={tasks.interrupted && !session.running}>
        <div class="bar">
          <div class="bar-line static">
            <strong>Turn</strong>
            <span class="muted"> The last turn was cut off.</span>
            <span class="grow" />
            <button class="small" onClick={() => send({ type: "turn_continue" })}>
              Continue
            </button>
            <button class="small" onClick={() => send({ type: "turn_continue_dismiss" })}>
              Not now
            </button>
          </div>
        </div>
      </Show>
      <Show when={!tasks.plan && tasks.plan_left}>
        {(l) => (
          <div class="bar">
            <div class="bar-line static">
              <strong>Plan</strong>
              <span class="muted">
                {" "}
                An earlier session left “{l().title}”, {l().done} of {l().total} steps done.
              </span>
              <span class="grow" />
              <button class="small" disabled={session.running} onClick={() => send({ type: "plan_resume" })}>
                Carry on with the plan
              </button>
              <button class="small" onClick={() => send({ type: "plan_left_dismiss", session: l().session })}>
                Not now
              </button>
            </div>
          </div>
        )}
      </Show>
      <Show when={tasks.checklist}>
        {(c) => (
          <div class="bar">
            <button class="bar-line" aria-expanded={listOpen()} onClick={() => setListOpen(!listOpen())}>
              <span class="chevron"><Glyph c={listOpen() ? "▾" : "▸"} /></span>
              <strong>Checklist</strong> {c().name}
              <span class="muted">
                {" "}
                · {c().done} of {c().total} ticked
              </span>
              <span class="progress" aria-hidden="true">
                <span style={{ width: `${(100 * c().done) / Math.max(1, c().total)}%` }} />
              </span>
            </button>
            <Show when={listOpen()}>
              <ol class="steps">
                <For each={c().items}>
                  {(i) => (
                    <li classList={{ done: i.done, todo: !i.done }}>
                      <span class="mark">{i.done ? STEP_MARK.done : STEP_MARK.todo}</span> {i.text}
                    </li>
                  )}
                </For>
              </ol>
            </Show>
          </div>
        )}
      </Show>
      <Show when={tasks.goal}>
        {(g) => (
          <div class="bar">
            <div class="bar-line static">
              <strong>Goal</strong> {g().text}
              <span class="muted">
                {" "}
                · {g().status}, {g().turns} turn{g().turns === 1 ? "" : "s"}
                {tasks.waiting ? ` · ${tasks.waiting} more waiting` : ""}
              </span>
            </div>
          </div>
        )}
      </Show>
      <For each={running()}>
        {(j) => (
          <div class="bar">
            <div class="bar-line static">
              <span class="spinner" /> <strong>Job {j.id}</strong> <code class="subject">{j.command}</code>
              <span class="grow" />
              <button class="small" onClick={() => send({ type: "stop_job", id: j.id })}>
                Stop
              </button>
            </div>
          </div>
        )}
      </For>
      <Commands />
    </div>
  );
}

/** "Commands · 3, 1 running" over the box: the commands the agent ran, each opening to its output. Only commands:
 * the other calls are in the thread. */
function Commands() {
  // Worked out once per change, and its rows kept by their key: a call's event draws again only what it changed.
  const all = createMemo(() =>
    commands(
      items.flatMap((x) => (x.kind === "assistant" ? [x.tools] : [])),
      tasks.jobs,
      session.running,
    ),
  );
  const keys = createMemo(() => all().map((c) => c.key), undefined, {
    equals: (a, b) => a.length === b.length && a.every((k, i) => k === b[i]),
  });
  const byKey = createMemo(() => new Map(all().map((c) => [c.key, c])));
  const runningCount = () => all().filter((c) => c.state === "running").length;
  const [openRow, setOpenRow] = createSignal<string | undefined>(undefined);
  const mark = (c: Command) => ({ done: "✓", failed: "✗", denied: "⊘", interrupted: "⊘", waiting: "?", running: "" })[c.state];
  return (
    <Show when={all().length}>
      <div class="bar">
        <button class="bar-line" aria-expanded={commandsOpen()} onClick={() => setCommandsOpen(!commandsOpen())}>
          <span class="chevron"><Glyph c={commandsOpen() ? "▾" : "▸"} /></span>
          <strong>Commands</strong>
          <span class="muted">
            {" "}
            · {all().length}
            {runningCount() ? `, ${runningCount()} running` : ""}
          </span>
        </button>
        <Show when={commandsOpen()}>
          <ul class="commands">
            <For each={keys()}>
              {(key) => {
                // The row's command as it is now; as it was last while its row goes (its key gone).
                const c = createMemo<Command>((was) => byKey().get(key) ?? was, byKey().get(key) as Command);
                return (
                  <li classList={{ failed: c().state === "failed" }}>
                    <button
                      class="command"
                      aria-expanded={openRow() === key}
                      onClick={() => {
                        const opening = openRow() !== key;
                        setOpenRow(opening ? key : undefined);
                        // A job's output is the session's: its end asked for as it is opened.
                        const job = c().job;
                        if (opening && job) send({ type: "job_output", id: job.id });
                      }}
                    >
                      <Show when={c().state === "running"} fallback={<span class="mark" aria-hidden="true"><Glyph c={mark(c())} /></span>}>
                        <span class="spinner" aria-hidden="true" />
                      </Show>
                      <code class="subject">{c().command}</code>
                      <span class="muted">{commandWords(c())}</span>
                    </button>
                    <Show when={openRow() === key && (c().job ? (jobOutput[String(c().job?.id)] ?? c().text) : c().text)}>
                      {(text) => <pre class="result">{text()}</pre>}
                    </Show>
                  </li>
                );
              }}
            </For>
          </ul>
        </Show>
      </div>
    </Show>
  );
}


/** The agent: its thread, then the Context panel when open and the box. */
function Agent() {
  return (
    <>
      <Thread />
      <div class="bottom">
        <div class="column">
          <RestrictedBanner />
          <Bars />
          <Panels />
          <Show when={viewPanel()?.id === "account"}>
            <AccountPanel />
          </Show>
          <Show when={detail.open}>
            <ContextPanel />
          </Show>
          <Show when={metrics.open}>
            <MetricsPanel />
          </Show>
          <Box />
        </div>
      </div>
    </>
  );
}

/** The colour theme picker: ↑ and ↓ show each theme as it would be, Enter keeps it, Esc goes back. */
function ThemePicker() {
  let input!: HTMLInputElement;
  const [text, setText] = createSignal("");
  const entries = () => {
    const q = text().trim().toLowerCase();
    const list: { id: string; name: string; group: string }[] = [
      { id: "", name: "Follow the system (Dark Modern or Light Modern)", group: "" },
      ...BUILT_IN.map((t) => ({ id: t.id, name: t.name, group: "Built in" })),
      ...custom().map((t) => ({ id: t.id, name: t.name, group: "Yours" })),
    ];
    return q ? list.filter((e) => e.name.toLowerCase().includes(q)) : list;
  };
  const startAt = () => Math.max(0, entries().findIndex((e) => e.id === (choice() ?? "")));
  const [at, setAt] = createSignal(startAt());
  const show = (i: number) => {
    setAt(i);
    const e = entries()[i];
    if (e) setPreview(e.id);
  };
  const close = () => {
    setPreview(undefined);
    setPickerOpen(false);
  };
  const keep = (i: number) => {
    const e = entries()[i];
    if (!e) return;
    setChoice(e.id);
    send({ type: "set_setting", key: "workbench.colorTheme", value: e.id });
    close();
  };
  onMount(() => {
    input.focus();
    send({ type: "themes" });
  });
  return (
    <div class="quick-back" onClick={close}>
      <div class="quick" role="dialog" aria-label="Color theme" onClick={(e) => e.stopPropagation()}>
        <input
          ref={input}
          placeholder={`Select a color theme (${allThemes().length}; ↑↓ to preview)`}
          aria-label="Color theme"
          value={text()}
          onInput={(e) => {
            setText(e.currentTarget.value);
            show(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") close();
            else if (e.key === "ArrowDown") show(Math.min(at() + 1, entries().length - 1));
            else if (e.key === "ArrowUp") show(Math.max(at() - 1, 0));
            else if (e.key === "Enter") keep(at());
            else return;
            e.preventDefault();
          }}
        />
        <ul class="quick-list">
          <For each={entries()}>
            {(e, i) => (
              <li>
                <Show when={e.group && (i() === 0 || entries()[i() - 1].group !== e.group)}>
                  <div class="quick-group">{e.group}</div>
                </Show>
                <button classList={{ at: i() === at() }} onMouseEnter={() => show(i())} onClick={() => keep(i())}>
                  <span class="name">{e.name}</span>
                  <Show when={e.id === (choice() ?? "")}>
                    <span class="keys">current</span>
                  </Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </div>
    </div>
  );
}

// Not in the VS Code build: its chat is the whole page, and Monaco and the terminals are never fetched.
const Coder = import.meta.env.MODE === "vscode" ? undefined : lazy(() => import("./coder"));

export function App() {
  // The editor's "Code Arena: Open ..." commands are heard whatever the page shows (a state panel hides the views that
  // would otherwise listen): the panel is marked open in the store and appears once the page shows its views again.
  wirePanelCommands();
  // No face until the session's first `state` says the folder's mode (and the folder the Coding layout is of).
  const coding = () => workbenchMode() === "coding";
  const workflow = () => workbenchMode() === "workflow";
  // The Coding face is loaded the first time it is shown, and stays: its tabs, editors and terminals are kept while
  // Workflow mode shows the chat alone (one chat at a time: the one of the face shown).
  const [coderShown, setCoderShown] = createSignal(false);
  createEffect(() => {
    if (coding() && Coder) setCoderShown(true);
  });
  // The turn's time moves on once a second while it runs, and nothing ticks between turns.
  createEffect(() => {
    if (!session.running) return;
    setNow(Date.now());
    const tick = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(tick));
  });
  // Whether the person is at the page, for the session's notices elsewhere. In VS Code the extension says it: the page
  // there has the focus only while the chat has.
  if (!vscode) {
    const seat = new InFront((front) => send({ type: "in_front", front }), document.hasFocus() && !document.hidden, {
      now: () => Date.now(),
      setTimeout: (f, ms) => window.setTimeout(f, ms),
      clearTimeout: (h) => window.clearTimeout(h as number | undefined),
    });
    createEffect(() => {
      if (session.connected) seat.connected();
    });
    const used = () => seat.used();
    const looks = () => seat.window(document.hasFocus() && !document.hidden);
    const uses = ["keydown", "pointerdown", "pointermove", "wheel"] as const;
    const turns = ["focus", "blur"] as const;
    onMount(() => {
      for (const e of uses) window.addEventListener(e, used, { capture: true, passive: true });
      for (const e of turns) window.addEventListener(e, looks);
      document.addEventListener("visibilitychange", looks);
    });
    onCleanup(() => {
      seat.stop();
      for (const e of uses) window.removeEventListener(e, used, true);
      for (const e of turns) window.removeEventListener(e, looks);
      document.removeEventListener("visibilitychange", looks);
    });
  }
  // Ctrl+K then Ctrl+T, as VS Code: the colour theme picker.
  onMount(() => {
    if (vscode) return;
    let chord = 0;
    const keys = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      if (mod && e.key.toLowerCase() === "k") {
        chord = Date.now();
        e.preventDefault();
      } else if (mod && e.key.toLowerCase() === "t" && Date.now() - chord < 1500) {
        chord = 0;
        e.preventDefault();
        setPickerOpen(true);
      }
    };
    window.addEventListener("keydown", keys, true);
    onCleanup(() => window.removeEventListener("keydown", keys, true));
  });
  const panel = () => (vscode ? panelOf(hostStatus()) : null);
  return (
    <div class="app" classList={{ waiting: vscode && !workbenchMode() }}>
      <TrustDialogs />
      <Show when={panel()}>{(p) => <StatePanel panel={p()} />}</Show>
      <Show when={!panel()}>
      <Show when={vscode && hostStatus().state !== "ready"}>
        <div class="host-status" role="status">
          {hostStatus().text || (hostStatus().state === "starting" ? "Starting Code Arena…" : "Code Arena is not connected.")}
        </div>
      </Show>
      <Show when={!vscode && (legacyChats().offer || legacyChats().done)}>
        <div class="legacy-banner" role="status">
          <Show when={legacyChats().offer}>
            {(said) => (
              <>
                <span class="grow">{said()}</span>
                <button class="small" onClick={() => send({ type: "legacy_import" })}>
                  Bring over
                </button>
                <button class="quiet small" onClick={() => { setLegacyChats({ ...legacyChats(), offer: null }); send({ type: "legacy_dismiss" }); }}>
                  Not now
                </button>
              </>
            )}
          </Show>
          <Show when={!legacyChats().offer && legacyChats().done}>
            {(said) => (
              <>
                <span class="grow">{said()}</span>
                <button class="quiet small" aria-label="Close" onClick={() => setLegacyChats({ offer: null, done: null })}>
                  Close
                </button>
              </>
            )}
          </Show>
        </div>
      </Show>
      <Show when={!vscode}>
      <header class="top">
        <Show when={pickerOpen()}>
          <ThemePicker />
        </Show>
        <div class="faces" role="tablist" aria-label="Mode">
          <button role="tab" aria-selected={workflow()} classList={{ on: workflow() }} onClick={() => chooseMode("workflow")}>
            Workflow
          </button>
          <button role="tab" aria-selected={coding()} classList={{ on: coding() }} onClick={() => chooseMode("coding")}>
            Coding
          </button>
        </div>
        <span class="grow" />
        <button class="quiet small" title="Color theme (Ctrl+K Ctrl+T)" aria-label="Color theme" onClick={() => setPickerOpen(true)}>
          Theme
        </button>
      </header>
      </Show>
      <Show when={!workbenchMode() && (!vscode || loaderShown(hostStatus().state))}>
        <div class="loading muted">Connecting…</div>
      </Show>
      <Show when={workflow()}>
        <div class="agent-face">
          <Agent />
        </div>
      </Show>
      <Show when={coderShown()}>
        <div class="coder-face" classList={{ hidden: !coding() }}>
          <Suspense fallback={<div class="loading muted">Opening the editor…</div>}>
            {Coder && <Coder agent={() => <Show when={coding()}><Agent /></Show>} />}
          </Suspense>
        </div>
      </Show>
      <div class="status-row">
        <div class="column wide">
          <Status />
        </div>
      </div>
      <PanelsHost />
      </Show>
    </div>
  );
}

/** In VS Code, a state in which the chat cannot work: a small message with buttons, in the editor's own look. */
function StatePanel(props: { panel: Panel }) {
  return (
    <main class="state-panel" role="alert" aria-labelledby="state-title">
      <h1 id="state-title">{props.panel.title}</h1>
      <Show when={props.panel.text}>
        <p>{props.panel.text}</p>
      </Show>
      <div class="state-actions">
        <For each={props.panel.actions}>
          {(a) => (
            <button class="vs-button" classList={{ secondary: !a.primary }} onClick={() => ask(toHost.command(a.id))}>
              {a.label}
            </button>
          )}
        </For>
      </div>
    </main>
  );
}
