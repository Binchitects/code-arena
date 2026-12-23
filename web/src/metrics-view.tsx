// The Metrics view and the live line, drawn from what metrics.ts holds. The view is made only while it is open; it
// draws what the session answered (worked out once, when asked), so a streamed token never redraws it.
import { For, Show, createMemo } from "solid-js";
import { duration, shortTime, speedWords, tokens } from "./answer.ts";
import { barOf, live, liveWords, metrics, moneyWords, ask, sparkline, toggle, totalsLine, type Scope } from "./metrics.ts";
import { Glyph } from "./glyph";
import "./metrics.css";

const SCOPES: [Scope, string][] = [
  ["session", "This session"],
  ["project", "This project"],
  ["all", "All time"],
];

/** "~1.2K tokens · ~38 tok/s" while the turn writes; nothing otherwise. */
export function LiveLine() {
  const words = () => liveWords(live);
  return (
    <Show when={words()}>
      <span class="live" title="Counted from the words as they come, so only about right; the speed is while it writes">
        {words()}
      </span>
    </Show>
  );
}

/** The status bar's button for the view. */
export function MetricsButton() {
  return (
    <button class="quiet small metrics-button" title="Metrics: time, speed and tokens" aria-label="Metrics" aria-expanded={metrics.open} onClick={toggle}>
      <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M3 13V8M8 13V3M13 13V6" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none" />
      </svg>
    </button>
  );
}

const W = 240;
const H = 36;

export function MetricsPanel() {
  const data = () => metrics.data;
  const turns = () => data()?.turns ?? [];
  const longest = createMemo(() => turns().reduce((a, t) => Math.max(a, t.ms), 0));
  const spark = createMemo(() => sparkline(turns().map((t) => t.tok_s), W, H));
  return (
    <section class="context-panel metrics-panel" aria-label="Metrics">
      <header>
        <strong>Metrics</strong>
        <label class="pick" title="Whose turns are counted">
          <span class="sr">Scope</span>
          <select value={metrics.scope} onChange={(e) => ask(e.currentTarget.value as Scope)}>
            <For each={SCOPES}>{([id, name]) => <option value={id}>{name}</option>}</For>
          </select>
        </label>
        <span class="grow" />
        <button class="small" disabled={metrics.loading} onClick={() => ask()}>
          Refresh
        </button>
        <button class="quiet small" aria-label="Close" onClick={toggle}>
          <Glyph c="✕" />
        </button>
      </header>
      <Show when={metrics.error}>
        <p class="muted">{metrics.error}</p>
      </Show>
      <Show when={data()} fallback={<Show when={!metrics.error}><p class="muted">Counting…</p></Show>}>
        {(d) => (
          <Show when={d().total.turns > 0} fallback={<p class="muted">No turns kept in that time.</p>}>
            <p class="totals">{totalsLine(d().total)}</p>
            <p class="muted small-heading">Time in each turn: the model, the calls, waiting for you</p>
            <ul class="timeline">
              <For each={turns()}>
                {(t) => {
                  const b = barOf(t, longest());
                  return (
                    <li title={`${duration(t.ms)}: the model ${shortTime(t.model_ms)}, the calls ${shortTime(t.tools_ms)}, waiting ${shortTime(t.wait_ms)}`}>
                      <span class="bar" style={{ width: `${b.whole}%` }}>
                        <span class="m" style={{ width: `${b.model}%` }} />
                        <span class="t" style={{ width: `${b.tools}%` }} />
                        <span class="w" style={{ width: `${b.wait}%` }} />
                      </span>
                    </li>
                  );
                }}
              </For>
            </ul>
            <Show when={spark().max > 0}>
              <p class="muted small-heading">Speed by turn (top {speedWords(spark().max)})</p>
              <svg class="spark" width={W} height={H + 4} viewBox={`-2 -2 ${W + 4} ${H + 4}`} role="img" aria-label="Tokens a second by turn">
                <For each={spark().lines}>{(p) => <polyline points={p} fill="none" stroke="currentColor" stroke-width="1.5" />}</For>
                <For each={spark().dots}>{([x, y]) => <circle cx={x} cy={y} r="2" fill="currentColor" />}</For>
              </svg>
            </Show>
            <p class="muted small-heading">Cost by session{d().cost_known ? "" : " (no model's price is known)"}</p>
            <ul class="rows">
              <For each={d().sessions}>
                {(s) => (
                  <li>
                    <span class="num">{moneyWords(s.cost, s.currency, s.cost_approx)}</span>
                    <span>{s.day}</span>
                    <span class="muted">
                      {s.turns} {s.turns === 1 ? "turn" : "turns"} · {duration(s.ms)} · {tokens(s.prompt + s.completion)} tokens
                    </span>
                  </li>
                )}
              </For>
            </ul>
            <Show when={d().tools.length}>
              <p class="muted small-heading">Slowest tools</p>
              <ul class="rows">
                <For each={d().tools}>
                  {(t) => (
                    <li>
                      <span class="num">{duration(t.ms)}</span>
                      <span>{t.tool}</span>
                      <span class="muted">{t.calls} {t.calls === 1 ? "call" : "calls"}</span>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </Show>
        )}
      </Show>
    </section>
  );
}
