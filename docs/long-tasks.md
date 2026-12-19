# Long tasks: a run that goes on until the work is done

A big task takes hours. Code Arena's plain turn used to end the first time the model answered with words and no
tool call, which is also how a model ends with "next I will ..." and leaves the work half done. This page says
what keeps a run going now, what ends it, and how a run says which.

## What keeps an unattended run going

An unattended run is `-p` (also with `--goal`), a loop and a schedule: nobody is there to answer a question.
Three things apply to it; in a chat the first is off unless `agent.persistence` is `on`.

1. **Sent back to work.** When the model ends a turn with words and no tool call, and the plan has steps doing or to
   do (or a checklist has items not ticked), or its last words say it goes on ("next I will ...", "shall I
   continue?") after it did work in the turn, or it said nothing at all after work, it is sent back with a note
   from Code Arena (the note names what is open). It is sent back at most 5 times in a row with no tool call in
   between, and at most 100 times in a turn. A step marked `blocked` is a blocker said, not work left. A model that
   cannot go on begins a line of its answer with `BLOCKED:` and says what blocks it: the turn ends with its words
   and is not sent back.
2. **Waiting for the provider.** A 408, 429, 500, 502, 503, 504, 529 or a refused connection is tried again with a
   wait that doubles (2 s up to a minute, with jitter, and `Retry-After` honoured), and an unattended run goes on
   waiting past the 5 tries for `agent.outageWait` seconds for that one request (default 3600, one hour; the count
   starts again at every request that gets through, so a run can last days). The wait is shown: "the gateway
   answered 529: waiting for the gateway, trying again in 40 s (120 s of at most 3600 s waited)". Chat and the IDE
   keep the 5 tries, about a minute.
3. **Cut-off answers.** An answer cut at the output limit, or by a dropped stream, is carried on up to 40 times in
   a row (8 in a chat). A tool call cut at the limit twice in the same place is told to the model again, up to 4
   times (2 in a chat), before the turn fails.

The setting `agent.persistence` is `auto` (the default: on where nobody can answer, off in a chat), `on` (also in
a chat) or `off` (never).

## What ends a run, and how it says so

A run never ends silently half done. The result says which of these it was:

| End | `exit_reason` | Exit code |
|---|---|---|
| The model answered and nothing is left | `completed` | 0 |
| The turn ended with work left: the model did not go on after being sent back 5 times, an answer was still cut after 40 carries, or the model repeated the same steps (the repeat guard) | `unfinished` | 5 |
| A call needs a decision nobody can give | `needs_decision` | 3 |
| `--max-turns` or `--max-seconds` | `max_turns`, `max_seconds` | 4 |
| An error (a provider that stayed away past `agent.outageWait`, a refusal) | `error` | 1 |

`--output json` has `unfinished`: the sentence saying why ("stopped because the model ended its turn 5 times in a
row after being sent back to work, with no tool call: of your plan ..., 1 of 3 steps are done; open: 2 ..."). Text
output prints "The task is not done: ..." under the usage line. A model's own `BLOCKED:` is a normal end: its words
are the result.

There is no default cap on steps or time in `-p`; `--max-turns N` and `--max-seconds N` set one. A scheduled
prompt run is limited to 30 minutes (`schedules`), and a sub-agent to 40 steps: for hours of work give the task to
the main agent, with `--goal "TEXT --check COMMAND"` where it can be checked.

## What the run does not do

- A goal is still the way to say how the work is checked: the persistence above ends a turn only by the model's own
  words and the plan, not by a command.
- Permissions: a run that cannot ask still refuses a call that would ask (exit 3). Give it `--mode yolo` or
  `--allow-once` for what it needs.
