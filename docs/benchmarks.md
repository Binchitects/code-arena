# Benchmarks

What we measure, how, and where the numbers are. **Nothing on this page has been measured yet.** Every row of the
results table says so, and none will carry a number until a run's raw files can be shown beside it.

## Method

- **One model, pinned.** A run names its model with `EVAL_MODEL` (and its gateway with `EVAL_BASE_URL`); the model is
  never chosen by a task. The table says which model and which version of Code Arena were used. Frontier models and
  local models go in separate tables.
- **A container per run.** Each run starts from a fresh container and a fresh copy of the task's files. The agent is
  `code-arena -p "<instruction>" --benchmark --mode yolo --output stream-json` with `--max-turns` and `--max-seconds`
  limits. The task's check runs afterwards in a container with no network. A run passes when the check passes.
- **Benchmark mode** (`--benchmark`, or `CODE_ARENA_BENCHMARK=1`; off by default, and then nothing changes):
  the model has no `web_fetch` or `web_search` (Code Arena's own or an MCP server's) and no browser; no memory is
  read, offered or written; the Arena's skills, agents and chat sync are not asked; nothing looks for a newer Code
  Arena; `CODE_ARENA_SEED` and `CODE_ARENA_TEMPERATURE` are sent to the model where its provider takes them (a
  temperature to every kind of provider except while thinking is on for Anthropic's kind; a seed only to those of
  OpenAI's kind, since Anthropic's messages take none). The sandbox is **not** switched by the mode: `tools.sandbox`
  is respected as set, and the result object records the setting, whether the process is in a container, and the
  seed and temperature that were asked (`"benchmark": {...}`). A run in a container with no sandbox of its own should
  say so by setting `tools.sandbox` to `off` itself; the record keeps that fact.
- **Records.** `code-arena export --trajectory` writes a session as JSON lines, with every tool result's whole output
  (in a file of `--spill DIR`, or inline when small), so that a reader sees what the model saw cut and what the tool
  really said. `eval/viewer.html` opens such a file (or a run's stream-json lines) in a browser with no network.
  `eval/harbor/adapter.py` runs one task in a container and writes an ATIF-like document (see below).
- **Repeats.** Each task is run several times (`--runs`); we report the pass rate over all runs with the counts, not
  only the best run. "First try" and "final" are different columns where a task allows a second attempt.
- **Tokens and cost** come from the provider's usage fields, as `code-arena stats` stores them. Cost is claimed only
  with a price list given to the runner (`--prices`); without one the cell says "not claimed".

## Comparing two arms

`eval/run.py --suite --compare A B` (two binaries), or `--binary X --set-a KEY=VALUE --set-b KEY=VALUE` (one binary, two
sets of settings), has every task done by both, in the same order, turn about.

- **The tasks** are the 48 of `eval/suite`: one mechanical fault in a small Rust, Python, TypeScript or Go file (36),
  renames over several files (8), and changes whose short way breaks another test (4). A seeded program makes them from
  code written for this repo, so another seed gives tasks that nobody has seen. Each check was seen to fail before the
  known fix and to pass with it.
- **The pair is the unit.** A task's runs count once, as its share of passes, since they are not independent. The report
  has the difference in pass rate with a 95% interval for paired shares, and which tasks went only one way.
- **It says when it cannot decide**: with fewer than 20 tasks, and whenever the interval holds zero, the verdict is "too
  small to decide", with the difference that would have shown. That is not a finding that the two are equal.
- Also for each arm: failed edits by kind, tests that passed before the run and do not after, tokens and time.
- **The tests are put back** as they were before the check runs, so a run gains nothing by changing them. The check runs
  in a container with no network.
- `--windows 16384,32768,full` repeats the comparison at each window. Looking at several windows is looking several times:
  one interval of three that leaves zero out is weak evidence.

These tasks are small and mechanical. A difference on them is a difference on such tasks.

Two comparisons are prepared and **have not been run**; the commands are in [`eval/README.md`](../eval/README.md).

## Pinned model, version, settings

| Item | Value |
|---|---|
| Model | not yet pinned |
| Code Arena version | not yet pinned |
| Seed, temperature | not yet set |
| Limits (`--max-turns`, `--max-seconds`) | per task; see each `task.json` |
| Machine and container image | not yet recorded |

## Cost

Not yet measured. The plan is a pilot of five tasks first: it gives the real cost of one run on the pinned model, and
only then is a larger suite sized. No estimate is published before the pilot. The runner's `--max-cost-usd` stops
starting runs once a suite has cost that much (checked between runs, not inside one; `code-arena -p --max-cost` ends a
single run, [costs.md](costs.md), and the runner does not pass it on yet).

## Failures

A failed run is counted as a failure, never left out. The result keeps why: `exit_reason` (`completed` with a failing
check, `error`, `needs_decision`, `max_turns`, `max_seconds`, `max_cost`, `unfinished`, `blocked`, or a timeout of the run's container), the exit code, and
the tail of the check's output. Runs that could not be made at all (no gateway, a missing image) are reported as
"not run", not as failures of the agent. Every trajectory is kept so that a failure can be read.

Known limits of what is measured:

- The suite is small and its tasks were written for this repo. A pass rate on it is a test of the runner and a
  trend over versions, not a standing against other agents.
- A seed does not make a hosted model repeat itself; where a provider ignores it, runs differ.
- Harness defaults differ between agents, so a table that has other agents in it compares agent plus model, not the
  model alone. Rows for other agents appear only where we ran them with the same model, limits and tasks.

## Harbor-style external agent and ATIF-like export

`eval/harbor/` holds an adapter for benchmarks that run an external agent in their own task containers.

- `adapter.py` runs one instruction with a pinned binary in a container of an image already on the machine (it is
  never pulled), in benchmark mode, and writes `stream.jsonl`, `trajectory.jsonl`, `spill/` and `atif.json`.
- `atif.py` converts the exported trajectory into an ATIF-like document. **It was written from memory of the format
  and has not been checked against the current specification** (no network was used), so its `schema_version` says
  "ATIF-like". `code_arena_agent.py` (the class for a Harbor installed agent) is likewise unverified against Harbor.
  Both must be read against the live documents before any submission, and the tests then show what to change.
- `dry_run.py` runs the adapter with a stand-in program (no model, no network) in a local image, and checks the
  mounts, the export, the spill folder and the conversion. It proves the plumbing only; it says nothing about Code
  Arena's ability.

A submission to any public board is a decision for the owner, made after the current rules are re-read. Nothing is
sent anywhere by any of these tools.

## Results

Every row is **not yet measured**. This table is a template; a number goes in only with the raw `results.json` and
trajectories beside it, the model, the version and the command that made it.

| Suite | Model | Runs | Pass rate | Median steps | Median tokens out | Median cost (USD) | Median time |
|---|---|---|---|---|---|---|---|
| eval/ (five small tasks) | not yet pinned | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured |
| eval/suite (48 coding tasks, two arms) | not yet pinned | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured |
| Terminal-style subset (30 tasks, 3 runs each) | not yet pinned | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured |
| Exercism-style polyglot (first try, final) | not yet pinned | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured |
| Public board entry via an external-agent adapter | not yet pinned | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured | not yet measured |
