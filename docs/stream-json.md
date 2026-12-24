# The lines of a run: `--output stream-json`

`code-arena -p PROMPT --output stream-json` writes what a run does to its standard output as it happens, one JSON object
a line, for another program to read. The format is number 1. This page is what a reader may count on.

Two small clients that read it are in [`sdk/`](../sdk/README.md), for TypeScript and for Python.

```
{"type":"start","format":1,"session":"20261223-…","model":"qwen","edition":"standalone"}
{"type":"text","text":"I read the file "}
{"type":"text","text":"first."}
{"type":"step_end"}
{"type":"tool_start","id":"c1","name":"read_file","subject":"a.txt"}
{"type":"tool_end","id":"c1","name":"read_file","subject":"a.txt","is_error":false,"output":"hi","ms":2,"by":{"word":"read-only","words":"no question needed: it only reads"}}
{"type":"text","text":"It says hi."}
{"type":"step_end"}
{"type":"result","result":"It says hi.","is_error":false,"exit_reason":"completed","session":"20261223-…", …}
```

## How to read it

- Each line is one JSON object in UTF-8 that ends with a line feed. `type` says its kind. The order of the fields in it
  says nothing.
- **Pass over what you do not know**: a line whose `type` is new to you, a field that is new, and a line that is not JSON.
- `start` comes first and `result` comes last, once each. With `--keep-going`, a run that died and was started again says
  `start` once more, most often of the same session, after a `notice` of the restart; what the run said before stands, a
  tool call that had no `tool_end` by then gets none, and there is one `result`, for all starts. A run that ends before its work begins (not signed in, a
  folder that is not there, a prompt that is `/pr`, which must ask) has no `start`, and the `session` of its `result` is
  most often null.
- A run that is stopped from outside (Ctrl+C, a signal) says **no** `result`: its exit code is 128 and the signal's
  number. A command given wrongly says nothing on the standard output at all, and exits with 2. So wait for the end of
  the process too, not for `result` alone.
- Nothing else is written to the standard output. What is meant for a person (hints, warnings, the reason of an error)
  goes to the standard error, in words that may change at any time: do not read them with a program.
- The lines hold what the tools read and what the model said, whole or in part. Treat them as you treat the project.

A prompt that is `/best`, `/upgrade` or `/test-strength` is work of its own, not one answer of the model
([best.md](best.md), [upgrades.md](upgrades.md), [test-strength.md](test-strength.md)). It says `start`, its answer in one
`text` and a `step_end` as it ends, and `result`; the tools its tries call have no lines here. In its `result`, `usage` is
that of all it asked of models, and `steps` and `tool_calls` are null. How it ended is in `exit_reason` as for a run, and
the exit code is the one its own page names.

## The lines

### `start`

The session began: the first line. The prompt is sent after it.

| Field | |
| --- | --- |
| `format` | The number of this format: `1`. A program from before 2.9 leaves it out, and writes the same lines |
| `session` | The session's id. `--resume ID` takes the session up again |
| `model` | The model that answers |
| `edition` | `managed` (signed in to an Arena), `standalone` (a provider of your own) or `not set up` |

### `text`

A piece of the model's words, as they come. The pieces up to the next `step_end` make up one step's words; put them
together as they are, with nothing between them.

| Field | |
| --- | --- |
| `text` | The piece |

### `thinking`

A piece of the model's thinking, where the model shows it.

| Field | |
| --- | --- |
| `text` | The piece |

### `notice`

Something Code Arena says of the run: the conversation was summarized, a provider is waited for, what a review found.

| Field | |
| --- | --- |
| `text` | The words, for a person |

### `tool_start`

A tool call begins, after it was allowed. A call that was not allowed has no line of its own: those that wait for a
decision are in the result.

| Field | |
| --- | --- |
| `id` | The call's id, the same in its `tool_end` |
| `name` | The tool: `read_file`, `run_shell`, `mcp__docs__search` |
| `subject` | What it is about, by its tool: the path, the command, the address |

### `tool_end`

A tool call ended. Calls that only read may run at once, so match them by `id`.

| Field | |
| --- | --- |
| `id` | The call's id |
| `name` | The tool |
| `subject` | What it was about |
| `is_error` | Whether it failed |
| `output` | What it gave, its first 2,000 characters |
| `ms` | How long it ran, in milliseconds |
| `by` | Who let it run: `{"word", "words"}`. `word` is one of [a fixed set](#who-let-a-call-run), `words` says it to a person and may change. A program from before 2.11 leaves it out, and so does a call that a provider's app made without asking |
| `old_chars` | Only for `edit_file`: how many characters its edits take away, all together. With an edit by line number, those of the lines it names ([edits.md](edits.md)); with `replace_all`, those of the text once |
| `new_chars` | Only for `edit_file`: how many characters its edits put in |

### `step_end`

The model's answer to one request is complete. The tool calls it asked for run after this line. It has no fields.

### `result`

How the run ended: the last line. `--output json` prints this object alone, without `type`.

| Field | |
| --- | --- |
| `result` | The answer: the model's last words. After an error, the error |
| `is_error` | Whether the run failed. A run that ended at a limit, or with work left, did not fail: read `exit_reason` |
| `exit_reason` | Why it ended: see [below](#how-a-run-ends) |
| `session` | The session's id. Null where the run failed before it began, and where `--max-seconds` ended it: the one of `start` holds then |
| `model` | The model. Null where the run ended before its work began, where `session` is, and with `crashed` |
| `needs_decision` | The calls that were not run because this run could not ask: a list of `{"tool", "subject", "title"}`. `--resume ID --allow-once "TOOL SUBJECT"` lets one of them run |
| `unfinished` | With `unfinished` and `blocked`: what was left, or what blocks it, in words. Else null |
| `usage` | `{"input_tokens", "cached_tokens", "output_tokens"}`: the tokens of the run's last turn |
| `duration_ms` | How long the run took, in milliseconds. Null where it failed before its session began |
| `steps` | How many requests went to the model. After an error, those of the turns before it. Null where that is not known (as for `model`) |
| `tool_calls` | How many tool calls ran. Null as `steps` is |
| `cost` | What the run cost, a number. Only where every model it asked has a price ([costs.md](costs.md)) |
| `currency` | The currency of `cost`. Only with it |
| `cost_approx` | True where part of `cost` is an estimate. Else left out |
| `benchmark` | Only with `--benchmark`: what that mode was set to |

## Who let a call run

`by.word` of a [`tool_end`](#tool_end). `by.words` holds more: which rule, which file, what asked. A rule is shown as you
wrote it. A new version may add a word: read one you do not know as "something else".

| `word` | What let it run |
| --- | --- |
| `read-only` | It only reads, and nothing asks about it |
| `mode` | The mode (`auto-edit`, `yolo`) |
| `allow-rule` | A rule of yours in `permissions.allow` |
| `always` | Your "always", said in this session |
| `set-to-allow` | You set the tool to Allow |
| `safe-code` | It is a `run_code` program in the safe sandbox |
| `hook-allows` | A hook's word |
| `nothing-to-change` | It would change no file, so there was nothing to ask |
| `person` | You, asked about it. In a run that cannot ask, the call you named with `--allow-once` |
| `not-as-given` | Nothing: it could not run as the model gave it (a place in a file that is not there), and `is_error` is true |

## How a run ends

| `exit_reason` | Exit code | |
| --- | --- | --- |
| `completed` | 0 | The model answered and nothing is left |
| `error` | 1 | The run failed |
| `crashed` | 1 | With `--keep-going`: it died each time it was started ([long-tasks.md](long-tasks.md)) |
| `needs_decision` | 3 | It wanted to do something that a person must allow |
| `max_turns`, `max_seconds`, `max_cost` | 4 | A limit you gave ended it |
| `unfinished`, `blocked` | 5 | It ended with work left: see [long-tasks.md](long-tasks.md#what-ends-a-run-and-how-it-says-so) |
| `unsaved` | 6 | The session could not be saved (a full disk), so the run stopped ([reliability.md](reliability.md)) |

## What may change

Without a new number, in any release:

- a new kind of line, anywhere between `start` and `result`;
- a new field in a line that exists;
- a new value of `exit_reason`, with an exit code that is not 0;
- the words in `text`, `notice`, `subject`, `output` and `title`, and how the words are cut into pieces.

Only with a new number in `format`: a kind or a field that is taken away or renamed, a field whose meaning or type is
another, another order of `start` and `result`. The changelog says so when it happens. A reader that meets a higher
number than it knows should stop and say so, and not guess.

In the program, every kind and field is named once, in `crates/ca-cli/src/stream_json.rs`, and a test compares that with
this page.
