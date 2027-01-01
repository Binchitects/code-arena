# Running Code Arena from a program

`code-arena -p` is a run with no person at the keyboard. A server that puts Code Arena in a sandbox (Farzan Arena's agentic
code review) gives it a job and reads what comes back. Everything here is for `-p`.

```
ARENA_URL=https://gateway ARENA_API_KEY=... CODE_ARENA_HOME=/run/home \
  code-arena -p "" --job-file job.json --result-file out/result.json --output json -C /workspace --benchmark
```

The sandbox sets `ARENA_URL` (the gateway), `ARENA_API_KEY` (the key of the run; never printed) and `CODE_ARENA_HOME`
(one folder for the run's settings and data). `--benchmark` keeps web tools, memory and the sync of the chat with Arena off.

## The job file

One JSON object. Every key is optional; a flag on the command line wins over the file's key. A key this version does not
know is refused (exit 2) before anything is asked. With no `-p` (or `-p ""`) the file's `prompt` is the prompt.

| Key | Meaning |
| --- | --- |
| `id` | The job's id. Sent to Arena's gateway as `X-Arena-Job` on every request, so its request log says which job a request was for. |
| `prompt` | What to do. |
| `skills` | The names of the skills the run may load. Every other skill, the built-in ones too, is left out of the note and the `skill` tool. Without it all skills are as they are. |
| `maxTokens` | The most tokens the run uses, prompts and answers together, its sub-agents' too. |
| `maxSeconds`, `maxTurns`, `maxCost` | As `--max-seconds`, `--max-turns`, `--max-cost`. |
| `onlyTools` | As `--only-tools`. |
| `model`, `mode` | As `--model`, `--mode`. |

## Flags

- `--max-tokens N`: checked before each request, so the last one may pass it. Needs no prices. Exit 4, `exit_reason` `max_tokens`.
- `--skills a,b`: as the job's `skills`.
- `--job-file FILE`, `--result-file FILE`.
- A job file with an `id` also makes the run a recorded job, `.code-arena/jobs/ID.json`, that `code-arena job show ID` reads and `job resume ID` takes up again: see [jobs](jobs.md).

## Exit codes and `exit_reason`

0 `completed`; 1 `error`; 3 `needs_decision` (a call that would ask; nobody can answer); 4 a limit: `max_turns`, `max_seconds`,
`max_cost` or `max_tokens`; 5 `unfinished` or `blocked`; 6 `unsaved`. A run ended by a signal exits 128 plus its number, with
`exit_reason` `stopped` in the result file.

## The result file

Written whole to a temporary name and moved into place when the run ends (also when a time limit or a signal ends it, with
what the run had found by then), so a reader never meets half of it. It is the `--output json` body with three more keys:

- `findings`: what the agent handed over with `report_finding`, which it is given only when `--result-file` is set. Each is
  `{path, line, cwe?, severity, title, evidence, fix?}`. `path` is relative to the workspace; a path that is absolute outside it
  or has `..` is refused to the model, which is told why. `severity` is `info`, `low`, `medium`, `high` or `critical`; `cwe` is
  like `CWE-79`. The same finding twice is kept once; at most 500 are kept.
- `checklist`: the plan's steps as the run ended: `{id, text, status}` with status `todo`, `doing`, `blocked` or `done`.
- `transcript`: the messages the model read and wrote, with its tool calls and their results.

Also `tokens_used` and `max_tokens`. A run ended from outside has `transcript` empty and `checklist` empty: the session
holds them (`code-arena --resume SESSION`), in the run's `CODE_ARENA_HOME`.

## Not done

`--keep-going` does not carry these options over to a start taken up again. The result file is not written where the program
dies before the run begins (a prompt that is empty, a settings file that cannot be read): it then exits 1 with the reason on
stderr and, with `--output json`, on stdout.

## What Arena's request log is told

Every request to Arena's gateway (not to a provider of yours) carries `X-Arena-Source: code-arena`, `X-Arena-Session` (the
session's id), `X-Arena-Agent` and, for a run with a job `id`, `X-Arena-Job`. `X-Arena-Agent` is `main`, the sort of a
sub-agent (`explore`, `verify`, `sub`, or the name of its kind), `compaction` (a summary), `review` (a second reading of
a plan or the changes) or what the request was for (`commits`, `memory`, `quick`, `inline`, `completion`). Only these: no words of
the conversation, no key, and the name a person gave an agent is never sent.
