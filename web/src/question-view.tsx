// The card of the questions the agent puts to the person, and its quiet row once they are closed. `question.ts` has
// what the card holds and sends; the options are the browser's own radio buttons and checkboxes, so the arrows, Space and
// a screen reader's names work as everywhere.
import { For, Index, Show, createSignal, createUniqueId, onMount } from "solid-js";
import { Glyph } from "./glyph";
import { type Answer, type Closed, type Question, answerMessage, answerWords, blank, closedRow, keyOf, pick, skipMessage, unanswered, write } from "./question";
import { send } from "./stream";

type Item = { id: unknown; questions: Question[]; closed?: Closed };

function Card(props: { item: Item; takesFocus: () => boolean }) {
  let card!: HTMLDivElement;
  const name = createUniqueId();
  const [answers, setAnswers] = createSignal<Answer[]>(blank(props.item.questions));
  const set = (i: number, f: (a: Answer) => Answer) => setAnswers((all) => all.map((a, n) => (n === i ? f(a) : a)));
  const group = (i: number) => card.querySelectorAll<HTMLElement>(".question")[i];
  const input = (i: number, n = 0) => group(i)?.querySelectorAll<HTMLElement>("input")[n];
  const go = () => {
    const missing = unanswered(answers());
    if (missing >= 0) input(missing)?.focus();
    else send(answerMessage(props.item.id, answers()));
  };
  // The keyboard goes to the question as it comes, but not from words being written.
  onMount(() => {
    if (props.takesFocus()) input(0)?.focus({ preventScroll: true });
  });
  return (
    <div
      ref={card}
      class="card ask questions"
      role="group"
      aria-label={props.item.questions.length > 1 ? "The agent has questions" : "The agent has a question"}
      onKeyDown={(e) => {
        const at = e.target as HTMLElement;
        // A button is pressed by its own Enter.
        if (at.closest("button")) return;
        const does = keyOf(e, at instanceof HTMLInputElement && at.type === "text");
        if (!does) return;
        e.preventDefault();
        if (does === "send") return go();
        const i = Math.max(0, [...card.querySelectorAll(".question")].findIndex((q) => q.contains(at)));
        if (does.pick >= props.item.questions[i]!.options.length) return;
        set(i, (a) => pick(props.item.questions[i]!, a, does.pick));
        input(i, does.pick)?.focus();
      }}
    >
      <For each={props.item.questions}>
        {(q, i) => {
          const a = () => answers()[i()]!;
          const id = (part: string) => `${name}-${i()}-${part}`;
          return (
            <div class="question" role={q.multi ? "group" : "radiogroup"} aria-labelledby={`${id("header")} ${id("words")}`}>
              <div class="question-head">
                <Show when={q.header}>
                  <span class="question-tag" id={id("header")}>{q.header}</span>
                </Show>
                <Show when={q.multi}>
                  <span class="muted">Pick any</span>
                </Show>
              </div>
              <strong class="ask-title" id={id("words")} dir="auto">{q.question}</strong>
              <div class="question-options">
                <For each={q.options}>
                  {(o, n) => (
                    <label class="question-option" classList={{ on: a().picked.includes(o.label) }}>
                      <input
                        type={q.multi ? "checkbox" : "radio"}
                        name={id("pick")}
                        checked={a().picked.includes(o.label)}
                        aria-describedby={o.description ? id(`about-${n()}`) : undefined}
                        aria-keyshortcuts={String(n() + 1)}
                        onChange={() => set(i(), (was) => pick(q, was, n()))}
                      />
                      <span class="question-words" dir="auto">
                        <span>{o.label}</span>
                        <Show when={o.description}>
                          <span class="muted" id={id(`about-${n()}`)}>{o.description}</span>
                        </Show>
                      </span>
                      <kbd aria-hidden="true">{n() + 1}</kbd>
                    </label>
                  )}
                </For>
              </div>
              <input
                type="text"
                class="question-own"
                dir="auto"
                placeholder={q.multi ? "Add something in your own words" : "Or answer in your own words"}
                aria-label={`Your own words: ${q.question}`}
                value={a().text ?? ""}
                onInput={(e) => set(i(), (was) => write(q, was, e.currentTarget.value))}
              />
            </div>
          );
        }}
      </For>
      <div class="buttons">
        <button type="button" class="primary" disabled={unanswered(answers()) >= 0} onClick={go}>Send answer</button>
        <button type="button" class="quiet" title="Let the agent go on without an answer" onClick={() => send(skipMessage(props.item.id))}>Skip</button>
      </div>
    </div>
  );
}

/** Closed: one quiet row that says what was chosen, opening to the questions with their answers. */
function Row(props: { item: Item; closed: Closed }) {
  const [open, setOpen] = createSignal(false);
  const row = () => closedRow(props.item.questions, props.closed);
  const answer = (i: number) => ("answers" in props.closed ? answerWords(props.closed.answers[i]) || "no answer" : "");
  return (
    <div class="answered">
      <button type="button" class="ask-row" aria-expanded={open()} onClick={() => setOpen(!open())}>
        <span class="chevron"><Glyph c={open() ? "▾" : "▸"} /></span>
        <span class="mark" aria-hidden="true"><Glyph c={row().mark} /></span>
        <span class="said">{row().said}</span>
        <span class="question-what">{row().what}</span>
      </button>
      <Show when={open()}>
        <div class="card ask questions asked" role="group" aria-label="The agent asked">
          <Index each={props.item.questions}>
            {(q, i) => (
              <div class="question">
                <strong class="ask-title" dir="auto">{q().question}</strong>
                <Show when={answer(i)}>
                  <span dir="auto">{answer(i)}</span>
                </Show>
              </div>
            )}
          </Index>
        </div>
      </Show>
    </div>
  );
}

export function QuestionItem(props: { item: Item; takesFocus: () => boolean }) {
  return (
    <Show when={props.item.closed} fallback={<Card item={props.item} takesFocus={props.takesFocus} />}>
      {(c) => <Row item={props.item} closed={c()} />}
    </Show>
  );
}
