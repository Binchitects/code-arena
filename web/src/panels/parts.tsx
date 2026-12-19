// Small parts the sections share: the line that says the last change's outcome, and a button that asks again before it
// does what cannot be taken back or lets something run on this computer (a webview shows no browser dialogs).
import { type JSX, Show, createSignal } from "solid-js";
import { data } from "./store";

/** The driver's word on the last change of a kind (one of the messages named), and a note while it waits for the turn's end. */
export function Said(props: { of: string[] }) {
  const said = () => (data.said && props.of.includes(data.said.of) ? data.said : null);
  const waiting = () => props.of.some((o) => data.waiting.includes(o));
  return (
    <>
      <Show when={waiting()}>
        <p class="pn-muted" role="status">Waiting for the answer to end: the change is made right after.</p>
      </Show>
      <Show when={said()}>
        {(s) => (
          <p classList={{ "pn-error": s().error, "pn-ok": !s().error }} role={s().error ? "alert" : "status"}>
            {s().text}
          </p>
        )}
      </Show>
    </>
  );
}

/** A button that, once clicked, says what it will do (`warning`) and waits for a second click or a cancel. */
export function Sure(props: { label: string; sure: string; warning?: string; danger?: boolean; disabled?: boolean; onYes: () => void; children?: JSX.Element }) {
  const [asking, setAsking] = createSignal(false);
  return (
    <span class="pn-sure">
      <Show
        when={asking()}
        fallback={
          <button class={props.danger ? "pn-link danger" : "vs-button secondary"} disabled={props.disabled} onClick={() => setAsking(true)}>
            {props.label}
          </button>
        }
      >
        <div class="pn-ask" role="alertdialog" aria-label={props.label}>
          <Show when={props.warning}>
            <p>{props.warning}</p>
          </Show>
          {props.children}
          <div class="pn-row">
            <button
              class="vs-button"
              onClick={() => {
                setAsking(false);
                props.onYes();
              }}
            >
              {props.sure}
            </button>
            <button class="vs-button secondary" onClick={() => setAsking(false)}>
              Cancel
            </button>
          </div>
        </div>
      </Show>
    </span>
  );
}
