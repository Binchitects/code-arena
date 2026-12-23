# eval: a small runner for measuring Code Arena on tasks

This is scaffolding for the benchmark work in the v2.0 plan. It runs a few tiny tasks of our own with one pinned model
and records what happened. It does not produce a public score: five tasks are a smoke test of the runner, not a
measurement of the agent. Python 3 standard library only; Docker is needed for real runs.

## Run

    EVAL_MODEL=<model id> EVAL_BASE_URL=<gateway address> EVAL_API_KEY=<key> \
      python3 eval/run.py --binary /path/to/linux/code-arena --runs 3 --out eval-out

- The model and its address come from the environment, never from a task file.
- Each run gets a fresh container (`EVAL_IMAGE`, default `python:3.12-slim`), a copy of the task's `files/`, and
  Code Arena started as `code-arena -p "<instruction>" --mode yolo --output stream-json --model M --max-turns N
  --max-seconds S`. The check command then runs in the same folder in a container with no network.
- The key is passed to the container by name (not on the command line) and is replaced in saved trajectories.
- `--prices prices.json` (`{"model": {"input": usd_per_million, "output": usd_per_million}}`) turns tokens into
  `cost_usd`. Without it no cost is claimed. `--max-cost-usd` stops starting runs once the suite has cost that much.
- `--agent-cmd` runs a command on this machine instead of Docker (tests and debugging only).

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
the agent starts in. All five were written for this repo. A task's check must fail before the work is done (the tests
check this). Add a task by adding a folder.

## Test

    python3 -m unittest discover -s eval

The tests start a fake model server and a fake agent on 127.0.0.1.
