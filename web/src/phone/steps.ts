// A call of a tool as one row of an opened step: its sign, its words with what they are about told apart (a file, a
// command), and how it ended. The words are the window's own (`calls.ts`).
import { type State, type Tool, lineOf, stateOf } from "../calls.ts";
import { DOES, ENDED } from "./signs.ts";

const KIND: Record<string, keyof typeof DOES> = {
  read_file: "read",
  grep: "search", glob: "search", list_dir: "search", code_search: "search", search_sessions: "search", session_search: "search",
  edit_file: "edit", write_file: "edit", notebook_edit: "edit", code_change: "edit",
  run_shell: "run", run_steps: "run", run_code: "run",
  web_fetch: "web", web_search: "web",
};

export type Step = { sign: string; state: State; before: string; about: string; after: string };

export function stepOf(t: Tool, running: boolean): Step {
  const state = stateOf(t, running);
  const sign = state === "running" || state === "done" ? DOES[KIND[t.name] ?? "other"] : ENDED[state];
  const line = lineOf(t, running);
  // The line has the subject's first line of words, as it is written.
  const about = (t.subject ?? "").split("\n").find((l) => l.trim())?.trimEnd() ?? "";
  const at = about ? line.indexOf(` ${about}`) : -1;
  if (at < 0) return { sign, state, before: line, about: "", after: "" };
  return { sign, state, before: line.slice(0, at), about, after: line.slice(at + 1 + about.length).trim() };
}
