# Long tasks: a run that goes on until the work is done

A big task takes hours. Code Arena's plain turn used to end the first time the model answered with words and no
tool call, which is also how a model ends with "next I will ..." and leaves the work half done. This page says
what keeps a run going now, what ends it, and how a run says which.

## What keeps a run going

1. **Sent back to work** (chat, IDE and `-p`). When the model ends a turn with words and no tool call, and
   - the turn worked on the plan (changed it, or wrote files or ran a check) and the plan has steps doing or to do,
     or a checklist has items not ticked, or
   - the turn did work and the model's last words say it goes on ("next I will ...", "I will continue",
     "shall I go on?"; English phrases only), or it said nothing at all,

   it is sent back with a note from Code Arena (it names what is open). It is sent back at most 5 times in a row
   with no tool call in between, and at most 100 times in a turn; then the turn ends and says why. Not sent back:
   a step marked `blocked` (a blocker said, not work left); a plan the turn did not work on (taken up from an older
   session and only asked about); a run that refused a call because nobody could ask (that is a blocker, exit 3);
   plan mode; and, in a chat, an answer that ends in a question to the person. A model that cannot go on begins a
   line of its answer with `BLOCKED:` and says what blocks it: the turn ends there with `exit_reason` `blocked`.
   Loops and sub-agents do not get this (a sub-agent has 40 steps and then reports).
   Setting: `agent.persistence` (default `true`); `false` ends a turn at the model's first answer with no tool call,
   as before.
2. **Waiting for the provider** (`-p`, loops, schedules). A 408, 429, 500, 502, 503, 504, 529 or a refused connection
   is tried again with a wait that doubles (2 s up to a minute, with jitter, `Retry-After` honoured), and the run
   goes on waiting past the 5 tries for `agent.outageWait` seconds for that one request (default 3600; the count
   starts again at every request that gets through, so a run can last days). The wait is shown: "the gateway
   answered 529: waiting for the gateway, trying again in 40 s (120 s of at most 3600 s waited ...)". A summary or
   other request on the side is not waited for through a limit or a server error. A request with fallback models
   asks them after the wait, as for an outage before. A chat and the IDE keep the 5 tries, about a minute.
3. **Cut-off answers.** An answer cut at the output limit, or by a dropped stream, is carried on up to 40 times in a
   row (8 where persistence is off). A tool call cut at the limit twice in the same place is told to the model again,
   up to 4 times (2 where persistence is off), before the turn fails. An answer still cut after the last carry is
   not reported as done: the turn ends `unfinished`.
4. **A session taken up again** (`-p --resume` or `--continue`) is told what its plan has left open: "this
   session's work was not finished before: of your plan ..., open: ... Go on with it."

5. **A file too big for the window is worked in parts.** A read of the start of a file that takes more than three
   reads of the window's size ends with a line that says so: older reads are cleared as new ones come in, so the
   file cannot be held whole, and the model is asked to write the code, or save notes, for each part before it reads
   the next. And a model that reads the same lines again three times with nothing written or run since (the
   sign of a file that does not fit) is told once, in a note, where to put what it takes from the file; the note comes
   up to four times in a turn, each stronger, and never ends the turn.

## What ends a run, and how it says so

| End | `exit_reason` | Exit code |
|---|---|---|
| The model answered and nothing is left (or the goal's check passed) | `completed` | 0 |
| The turn ended with work left: sent back 5 times and no tool call; an answer still cut after 40 carries; the repeat guard ended the turn; a goal stuck | `unfinished` | 5 |
| The model wrote `BLOCKED:` and what blocks it | `blocked` | 5 |
| A call needs a decision nobody can give | `needs_decision` | 3 |
| `--max-turns` or `--max-seconds` | `max_turns`, `max_seconds` | 4 |
| An error (a provider that stayed away past `agent.outageWait`, a refusal) | `error` | 1 |
| A goal's own budget (`--steps`, `--minutes`, `--tokens`) used | `completed`, as before: the limit was the person's | 0 |

`--output json` has `unfinished`: the sentence saying why ("stopped because the model ended its turn 5 times in a
row after being sent back to work, with no tool call: of your plan ..., 1 of 3 steps are done; open: 2 ..."). Text
output prints "The task is not done: ..." under the usage line. A schedule shows exit 5 as a failed run.

There is no default cap on steps or time in `-p`; `--max-turns N` and `--max-seconds N` set one. A scheduled prompt
run is limited to 30 minutes (`schedules`), and a sub-agent to 40 steps: for hours of work give the task to the main
agent, with `--goal "TEXT --check COMMAND"` where it can be checked.

## What is not done here

- A goal is still the way to say how the work is checked; the persistence above ends a turn only by the model's own
  words and the plan.
- A model that finishes but leaves a plan step unmarked is sent back 5 times and then reported `unfinished`: say in
  the task that the plan is kept up to date, or turn persistence off.
- A stalled stream (15 minutes with no byte) and a network error on sending are not retried; the goal loop still
  pauses on a failed turn. Permissions are as before: a run that cannot ask refuses a call that would ask (exit 3);
  give it `--mode yolo` or `--allow-once`.
