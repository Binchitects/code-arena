// The questions the agent puts to the person (`question{id, questions}`): one to four, each with two to four options to
// pick from, one or several, and always room for an answer in the person's own words. What the card holds while it is
// filled in, what it sends (`question_answer`), and what its row says once it is closed (`question_closed`): answered
// here or by another face, skipped, or no longer asked. No imports: a test reads it.

export type Option = { label: string; description?: string };
export type Question = { header: string; question: string; options: Option[]; multi: boolean };
/** One question's answer: the labels picked, and the person's own words. */
export type Answer = { picked: string[]; text?: string };
/** How a set of questions ended. */
export type Closed = { answers: Answer[] } | { skipped: true } | { why: string };

/** Why the questions are closed when the turn ends and nothing else said so, in the session's own words. */
export const TURN_ENDED = "the turn ended";

const words = (v: unknown) => (typeof v === "string" ? v : "");
const list = (v: unknown): Record<string, unknown>[] => (Array.isArray(v) ? v.filter((x) => x && typeof x === "object") : []);

/** The questions of a `question` message; none when none of them has words. One without words among others keeps its
 * place: the answers are told apart by their order alone. */
export function questionsOf(m: Record<string, unknown>): Question[] {
  const all = (Array.isArray(m.questions) ? m.questions : [])
    .map((x) => (x && typeof x === "object" ? (x as Record<string, unknown>) : {}))
    .map((q) => ({
      header: words(q.header),
      question: words(q.question),
      options: list(q.options).flatMap((o) => (words(o.label) ? [{ label: words(o.label), description: words(o.description) || undefined }] : [])),
      multi: q.multi === true,
    }));
  return all.some((q) => q.question || q.header) ? all : [];
}

/** How a `question_closed` message says the questions ended. */
export function closedOf(m: Record<string, unknown>): Closed {
  if (m.skipped === true) return { skipped: true };
  if (Array.isArray(m.answers)) {
    return {
      answers: m.answers.map((a: any) => ({
        picked: Array.isArray(a?.picked) ? a.picked.filter((p: unknown): p is string => typeof p === "string") : [],
        text: words(a?.text) || undefined,
      })),
    };
  }
  return { why: words(m.why) };
}

/** The answers as the card opens: nothing picked, nothing written. */
export function blank(questions: Question[]): Answer[] {
  return questions.map(() => ({ picked: [], text: "" }));
}

/** Option `i` of `q` picked, or taken back where several may be. One pick stands instead of the person's own words. */
export function pick(q: Question, a: Answer, i: number): Answer {
  const label = q.options[i]?.label;
  if (label === undefined) return a;
  if (!q.multi) return { picked: [label], text: "" };
  const on = a.picked.includes(label);
  // Said in the options' order, whatever order they were picked in.
  return { ...a, picked: q.options.map((o) => o.label).filter((l) => (l === label ? !on : a.picked.includes(l))) };
}

/** The person's own words: where one answer is wanted they stand instead of a pick, else beside the picks. */
export function write(q: Question, a: Answer, text: string): Answer {
  return { picked: q.multi || !text.trim() ? a.picked : [], text };
}

/** The first question with no answer yet; -1 when all have one. */
export function unanswered(answers: Answer[]): number {
  return answers.findIndex((a) => !a.picked.length && !a.text?.trim());
}

/** The message that answers the questions. */
export function answerMessage(id: unknown, answers: Answer[]) {
  return {
    type: "question_answer",
    id,
    answers: answers.map((a) => {
      const text = a.text?.trim();
      return text ? { picked: a.picked, text } : { picked: a.picked };
    }),
  };
}

export const skipMessage = (id: unknown) => ({ type: "question_answer", id, skipped: true });

/** What was answered to one question: "Postgres, SQLite, or whatever is there". */
export function answerWords(a: Answer | undefined): string {
  return a ? [...a.picked, a.text ?? ""].filter(Boolean).join(", ") : "";
}

/** The row of closed questions: its mark, what happened, and what was chosen. */
export function closedRow(questions: Question[], c: Closed): { mark: "✓" | "⊘" | "ℹ"; said: string; what: string } {
  const heads = questions.map((q) => q.header || q.question).join(", ");
  if ("skipped" in c) return { mark: "⊘", said: "Skipped", what: heads };
  if ("why" in c) return { mark: "ℹ", said: c.why ? `No longer asked: ${c.why}` : "No longer asked", what: heads };
  const what = questions.map((q, i) => {
    const a = answerWords(c.answers[i]) || "no answer";
    return q.header ? `${q.header}: ${a}` : a;
  });
  return { mark: "✓", said: "Answered", what: what.join(" · ") };
}

/** What the person said, read from the result of the agent's `ask_person` call, for the call's own line: a thread read
 * again has that line alone. In the native window's words (`said_of`, crates/ca-native/src/agent/ask_person.rs). */
export function saidIn(result: string): string {
  if (result.startsWith("The person skipped it")) return "Skipped";
  const lines = result.split("\n");
  const said: string[] = [];
  for (let i = 0; i + 1 < lines.length; i++) {
    // An answer comes right after its question: words of the person's that look like one are not taken for one.
    if (!lines[i]!.startsWith("Q: ") || !lines[i + 1]!.startsWith("A: ")) continue;
    const a = lines[++i]!.slice(3).replace("in their own words: ", "");
    said.push(a.startsWith("(no answer") ? "no answer" : a);
  }
  const all = [...said.join(" · ")];
  return all.length > 80 ? all.slice(0, 79).join("") + "…" : all.join("");
}

/** Whether a question that comes may take the keyboard: the page has it (inside an editor it is often in the file being
 * written, whose next digits and Enter would answer), nothing is written in the box, and it is in the box or nowhere. */
export const mayTakeFocus = (at: { page: boolean; writing: boolean; place: "box" | "nowhere" | "elsewhere" }): boolean =>
  at.page && !at.writing && at.place !== "elsewhere";

/** What a key pressed in the card does: 1 to 4 picks that option (not while words are written), Enter sends. */
export function keyOf(
  e: { key: string; ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean; shiftKey?: boolean; isComposing?: boolean },
  writing: boolean,
): { pick: number } | "send" | undefined {
  if (e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return undefined;
  if (e.key === "Enter" && !e.shiftKey) return "send";
  return !writing && /^[1-4]$/.test(e.key) ? { pick: Number(e.key) - 1 } : undefined;
}
