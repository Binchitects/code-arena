// The card of a pull request that is being opened: a line with Stop while the branch is read and while it is sent, and
// between the two the question, with what goes where and the title and description to change. `pr.ts` has what it holds
// and sends. Only the Open button sends anything: Enter in the title does not.
import { For, Match, Show, Switch, createSignal, createUniqueId } from "solid-js";
import { type Pr, asks, noMessage, stopMessage, yesMessage } from "./pr";
import { pr, send } from "./stream";

function Question(props: { pr: Extract<Pr, { at: "question" }> }) {
  const name = createUniqueId();
  const p = props.pr.proposal;
  const [title, setTitle] = createSignal(p.title);
  const [body, setBody] = createSignal(p.body);
  const yes = () => yesMessage(props.pr.id, title(), body());
  return (
    <div class="card ask pull-request" role="group" aria-labelledby={`${name}-asks`}>
      <strong class="ask-title" id={`${name}-asks`}>{asks(p)}</strong>
      <dl>
        <For each={p.facts}>
          {(f) => (
            <div>
              <dt>{f.name}</dt>
              <dd dir="auto">{f.text}</dd>
            </div>
          )}
        </For>
      </dl>
      <label>
        <span class="muted">Title</span>
        <input type="text" class="question-own" dir="auto" value={title()} onInput={(e) => setTitle(e.currentTarget.value)} />
      </label>
      <label>
        <span class="muted">Description</span>
        <textarea class="question-own" dir="auto" rows={8} value={body()} onInput={(e) => setBody(e.currentTarget.value)} />
      </label>
      <div class="buttons">
        <button type="button" class="primary" disabled={!yes()} onClick={() => send(yes()!)}>Open</button>
        <button type="button" class="quiet" onClick={() => send(noMessage(props.pr.id))}>Don't open</button>
      </div>
    </div>
  );
}

function Waits(props: { words: string }) {
  return (
    <div class="working">
      <span class="spinner" /> {props.words} <button type="button" class="quiet small" onClick={() => send(stopMessage())}>Stop</button>
    </div>
  );
}

export function PullRequest() {
  return (
    // Keyed: another question, or the same with other words, is a card of its own.
    <Show when={pr()} keyed>
      {(now) => (
        <Switch>
          <Match when={now.at === "preparing"}><Waits words="Reading the branch and writing the pull request…" /></Match>
          <Match when={now.at === "opening"}><Waits words="Sending the branch and opening the pull request…" /></Match>
          <Match when={now.at === "question" && now}>{(q) => <Question pr={q()} />}</Match>
        </Switch>
      )}
    </Show>
  );
}
