# Speed and usage numbers

Code Arena measures each model call and keeps the numbers with the turn they belong to.

What is measured, per call: the wait for the first token, the generation time (from the first token to the end of the
answer, not the wall time), the tokens written in it, and the time and tokens spent thinking where the provider streams
or reports its reasoning. Tokens a second is the tokens written divided by the generation time; where there is no first
token, no time or no tokens, there is no speed, and nothing is shown in its place.

Where they are kept: in the stored usage of the turn (the same place as its time and tokens), as optional fields
`first_ms`, `gen_ms`, `gen_tokens`, `tok_s`, `think_ms`, `think_tokens` and `retries`. Sessions from before have none of
them and read as they always did.

Where they are shown: under each answer (`qwen · 12 s · 41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K) · 8.6K in ·
1.2K out`), in `/stats` in the chat for the session, and in `code-arena stats [--project DIR] [--since 7d] [--json |
--csv]` for the sessions kept on this machine.

Privacy (see [trust.md](trust.md)): the numbers stay on this machine, in the session store. The program sends them to no
server unless you name a collector of your own ([telemetry.md](telemetry.md)); only a page on another machine that you use the program through (Code Studio, an SSH host) is shown them, as it is the chat. An export
(`--json`, `--csv`) holds numbers, days, model names and a short mark of each project's folder; it holds no prompt, no
message and no path.

What a turn cost, where you wrote your models' prices, is kept there too, as `cost`, `currency` and `cost_approx` (an
estimate is in it). Costs in two currencies are not added up, and an export then has none. See [costs.md](costs.md).

## While a turn runs

Every face shows a live line beside the clock: the tokens written so far in the turn and the speed now, as `~1.2K
tokens · ~38 tok/s`. The session counts them from the words as they stream (four characters to a token), so they are
about right and the line says so with `~` (the arguments of a call the model writes, a whole file for one, are not counted, so a turn
that writes files is counted short); the exact numbers are the footer's, once the turn has ended. The speed is
over the time of writing only: it is left out while the model waits for its first words, while a call runs and while a
question waits for you, and for the first second of writing. The session says the line at most about once a second to
every face (the window's status bar, the page, the editor extension's page).

## The Metrics view

In the native window the Metrics view is in the panel beside the Terminal (View > Metrics, or the command "Show
Metrics"); in the page and in the editor extension it is the chart button in the status line. It holds, for this
session, this project or all time:

- the totals as one line (turns, time, tokens a second with its median and 95th percentile, the first token, tokens);
- the time of each of the last 40 turns, split into the model, the calls and the wait for you;
- the speed of each of those turns (a turn that measured none is a gap, not zero);
- the cost of each of the eight dearest sessions: "not known" where none of its turns has one ([costs.md](costs.md): you
  write the prices), never zero; a turn that asked a model with no price adds nothing to its session's;
- the six slowest tools by total time and their calls.

The session works them out when the view is shown and when a turn ends while it is shown, from the session store, and
the view draws what came back: nothing is counted while a turn streams. A tool's time is kept with the turn as the
optional field `slow_tools` (`[{tool, ms, calls}]`, the three slowest of the turn); a session from before has none and
shows no tools.

## The exports

`code-arena stats --json` and `--csv` are stable: the JSON has a `version` (now 1; it changes only when a key is renamed
or taken away, a key added does not change it) with `total`, `tool_calls`, `by_day`, `by_model` and `by_project`; the
CSV has a header row, one row for each day, model and project mark, and columns only ever added at the end. A model
served from a file is named by its file name, never its folder. Both are numbers, days, model names and a short mark of
each project's folder: no prompt, no message, no path.

Not done here: the metrics in the trajectory files of the benchmark runner (they use these same numbers, and the runner
is another lane's).
