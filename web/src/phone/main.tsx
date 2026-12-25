// The Android app's screens. Its own way in, apart from src/main.tsx, so that nothing of the browser's page (Monaco, the
// terminal, the panels) is in the app. The screens are not there yet: this one says how things stand.
import { For, Show, createSignal } from "solid-js";
import { render } from "solid-js/web";
import { connectPhone, send } from "../stream";
import type { Line } from "./lines";
import "../style.css";
import "./phone.css";

document.documentElement.dataset.host = "phone";

const [state, setState] = createSignal<Line>();
const [rows, setRows] = createSignal<{ row: string; title: string }[]>([]);
const [notes, setNotes] = createSignal<string[]>([]);

connectPhone({
  open: () => {
    send({ type: "page_ready" });
    send({ type: "phone_list" });
  },
  message: (m) => {
    if (m.type === "app_state") setState(m);
    else if (m.type === "phone_list") setRows(m.rows as { row: string; title: string }[]);
    else if (m.type === "app_note") setNotes((l) => [...l, String(m.text)].slice(-3));
  },
});

function Phone() {
  return (
    <main class="phone">
      <h1>Code Arena</h1>
      <Show when={state()} fallback={<p>Starting…</p>}>
        <p>The app's screens are not there yet in this version.</p>
        <p class="muted">Version {String(state()!.version)}</p>
      </Show>
      <For each={rows()}>{(r) => <p>{r.title}</p>}</For>
      <For each={notes()}>{(t) => <p role="status">{t}</p>}</For>
    </main>
  );
}

render(() => <Phone />, document.getElementById("root")!);
