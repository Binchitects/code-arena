// The watch of a pull request's checks over the box: a line with Stop, and once there is a fix the card that asks before
// it is pushed. `pr-watch.ts` has what it holds and sends.
import { For, Show } from "solid-js";
import { type Fix, answerWatch, stopWatch } from "./pr-watch";
import { prWatch, send } from "./stream";

function Question(props: { id: unknown; fix: Fix }) {
  return (
    <div class="card ask pull-request" role="group" aria-label={props.fix.asks}>
      <strong class="ask-title">{props.fix.asks}</strong>
      <dl>
        <For each={props.fix.facts}>
          {(f) => (
            <div>
              <dt>{f.name}</dt>
              <dd dir="auto">{f.text}</dd>
            </div>
          )}
        </For>
      </dl>
      <div class="buttons">
        <button type="button" class="primary" onClick={() => send(answerWatch(props.id, true))}>Push</button>
        <button type="button" class="quiet" onClick={() => send(answerWatch(props.id, false))}>Don't push</button>
      </div>
    </div>
  );
}

export function PullRequestWatch() {
  return (
    <Show when={prWatch()} keyed>
      {(now) => (
        <Show
          when={now.fix}
          fallback={
            <div class="working">
              <span class="spinner" /> <span dir="auto">{now.line}</span> <button type="button" class="quiet small" onClick={() => send(stopWatch())}>Stop</button>
            </div>
          }
        >
          {(fix) => <Question id={now.id} fix={fix()} />}
        </Show>
      )}
    </Show>
  );
}
