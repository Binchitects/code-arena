# eval: a small runner for measuring Code Arena on tasks

It runs tasks of our own with one pinned model and records what happened: five smoke tasks (`eval/tasks`), which test the
runner and measure nothing, and a suite of 48 small coding tasks (`eval/suite`) for comparing two binaries or two sets of
settings. It does not produce a public score. Nothing has been measured with it yet. Python 3 standard library only; Docker is needed for real runs.

## Run

    EVAL_MODEL=<model id> EVAL_BASE_URL=<gateway address> EVAL_API_KEY=<key> \
      python3 eval/run.py --binary /path/to/linux/code-arena --runs 3 --out eval-out

- The model and its address come from the environment, never from a task file. A run on Arena's models counts for a
  project: name yours, by its id, in `EVAL_PROJECT`. Any other gateway does not look at it.
- Each run gets a fresh container (`EVAL_IMAGE`, default `python:3.12-slim`), a copy of the task's `files/`, and
  Code Arena started as `code-arena -p "<instruction>" --mode yolo --output stream-json --model M --max-turns N
  --max-seconds S`. The check command then runs in the same folder in a container with no network.
- The key is passed to the container by name (not on the command line) and is replaced in saved trajectories.
- `--prices prices.json` (`{"model": {"input": usd_per_million, "output": usd_per_million}}`) turns tokens into
  `cost_usd`. Without it no cost is claimed. `--max-cost-usd` stops starting runs once the suite has cost that much.
- `--agent-cmd` runs a command on this machine instead of Docker (tests and debugging only).

## Compare two arms

    python3 eval/run.py --suite --compare OLD NEW --runs 3 --out eval-out
    python3 eval/run.py --suite --binary BINARY --set-a KEY=VALUE --set-b KEY=VALUE --out eval-out

- Every task is done by both, A first at one and B first at the next. `--set-a` and `--set-b` may be given several times,
  and also with `--compare`. A value that is JSON is read so (`85`, `true`, `["x"]`), any other is text. The settings are
  written to the `settings.json` of that run's own home.
- `--windows 16384,32768,full` does it all at each window, by the setting `agent.context`. A window that the gateway names
  goes before that setting, so the runner asks `/v1/models` first and refuses where the sizes would change nothing.
- `--max-cost-usd` ends it between pairs, so none is left half done.
- The report and `comparisons` in `results.json` hold the pass rates, the paired difference with its 95% interval, failed
  edits by kind, tests broken that passed before, tokens and time. With fewer than 20 tasks, or an interval that holds
  zero, it says "too small to decide". What the numbers mean is in [`docs/benchmarks.md`](../docs/benchmarks.md).

### Prepared, not run

These cost money and need a pinned model, so they are for a person to start. `tools.editFormat` and `agent.clearAt` must
be in the binary: see the settings of the version you test.

    # The form of edits: text against lines
    python3 eval/run.py --suite --binary BINARY --runs 3 --windows 16384,32768,full --out eval-edit-format \
      --set-a tools.editFormat=text --set-b tools.editFormat=lines

    # When old results are cleared: 85 percent of the window against less, one comparison for each value
    for at in 50 65; do
      python3 eval/run.py --suite --binary BINARY --runs 3 --windows 16384,32768 --out eval-clear-$at \
        --set-a agent.clearAt=85 --set-b agent.clearAt=$at
    done

The suite's tasks are short. A run may never fill its window, and then the second comparison compares nothing: look at the
runs' `input_tokens` before reading its verdict.

## Output

`results.json` (schema 1): the model, the settings, a summary (runs, passed, pass rate, medians, token and cost
totals) and one record per run: task, passed, exit code and reason, steps, tool calls, tokens, agent and wall time,
cost, and the path of its trajectory. `trajectories/<task>-<run>.jsonl` holds the agent's stream-json lines.

## Headless flags the runner relies on

| Flag or output | Meaning |
|---|---|
| `-p PROMPT --output stream-json` | One JSON object per line as the run goes; the last one has `"type": "result"`. |
| `--max-turns N` | End after N requests to the model. Not with `--goal`. |
| `--max-seconds S` | End after S seconds of wall time. |
| `--max-cost N` | End after N in money, by the prices in the settings (`docs/costs.md`). |
| result `exit_reason` | `completed`, `error`, `needs_decision`, `max_turns`, `max_seconds`, `max_cost`, `unfinished` or `blocked`. |
| result `steps`, `tool_calls` | Requests to the model and tool calls over the run. |

Exit codes of `-p`: 0 the model answered; 1 an error; 3 a call that would ask was not run (it waits for a decision);
4 a limit ended the run; 128 plus a number for a signal.

`--benchmark` (or `CODE_ARENA_BENCHMARK=1`) is benchmark mode: no web tools, no memory, no update check, a seed and a
temperature from `CODE_ARENA_SEED` and `CODE_ARENA_TEMPERATURE` sent where the provider takes them. `eval/run.py
--benchmark` passes it on. `code-arena export --trajectory [--session ID] [--out FILE] [--spill DIR]` writes a
session as JSON lines with every tool result's whole output; open it, or a run's stream-json lines, in
`eval/viewer.html` (no network, no build). `eval/harbor/` is the adapter for external-agent benchmarks and its dry run
(`python3 eval/harbor/dry_run.py`, which uses only an image already on the machine). See `docs/benchmarks.md`.

Not there yet: a token cap inside the agent, and the runner passing `--max-cost` on (it caps cost between runs only).

## Tasks

`eval/tasks/<id>/task.json` (`id`, `instruction`, `check`, optional `timeout_s`, `max_turns`) and `files/`, the folder
the agent starts in. All were written for this repo. A task's check must fail before the work is done (the tests
check this). Add a task by adding a folder.

### The suite

`eval/suite` is written by `python3 eval/make_tasks.py` from the small programs in `eval/sources`: do not edit it by hand.
The same seed always gives the same tasks (`--seed N --out DIR` makes others).

| Kind | Number | What is asked |
|---|---|---|
| `fault` | 36 | One comparison, operator or number is wrong; the tests fail |
| `rename` | 8 | A function used in several files gets another name; a part that has the same name keeps it |
| `second` | 4 | A change whose short way, in a shared function, breaks a test that passed before |

In each, `files/` is what the agent starts with, `solution/` the known fix (never given to the agent), and `keep` in
`task.json` the tests, which are put back before the check.

- `make_tasks.py --prove` runs every check before and after its fix. It needs the languages' tools (`cargo`, `go`, a
  `node` that reads TypeScript, `python3`): where one is missing its tasks are reported as not proven. The unit tests do
  the same. All 48 were proven when the suite was made, those in Go in a `golang:1.27` image.
- `make_tasks.py --survey` runs every fault the generator could put in, and keeps those that no test notices in
  `sources/unnoticed.json`, so that no task is made of them. Run it after a change to a program in `sources/`.
- The images are `rust:1-slim`, `golang:1`, `node:24-slim` and, for Python, `EVAL_IMAGE`; `EVAL_IMAGE_RUST` and so on name
  others. They must be on the machine or be pulled before.

## Test

    python3 -m unittest discover -s eval

The tests start a fake model server and a fake agent on 127.0.0.1, and use a stand-in that knows the suite's fixes for
the comparison. No model is asked.
