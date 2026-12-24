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
   with no tool call in between, and at most 100 times in a turn; then the model starts afresh instead (see "A run
   that goes on" below), in a chat, the IDE, the web page and the VS Code extension as in `-p`. Not sent back:
   a step marked `blocked` (a blocker said, not work left; it is questioned once, below); a plan the turn did not
   work on (taken up from an older session and only asked about; in a chat only: where nobody can answer, every
   plan is the run's own); plan mode; and, where a person can answer, an answer that ends in a question to them:
   that is the turn ending as a question waiting for them, not a stop. A model that cannot go on begins a
   line of its answer with `BLOCKED:` and says what blocks it: the turn ends there with `exit_reason` `blocked`
   (after it is questioned once). Loops and sub-agents: a sub-agent has 40 steps and then reports to the agent that
   started it, which goes on; it does not start afresh on its own.
   Setting: `agent.persistence` (default `true`); `false` ends a turn at the model's first answer with no tool call,
   as before, everywhere.
2. **Waiting for the provider** (every entry point: `-p`, loops, schedules, a chat, the IDE, the web page, the VS Code
   extension; with `agent.persistence` off a chat keeps the old five tries). A 408, 429, 500, 502, 503, 504, 529 or a refused connection
   is tried again with a wait that doubles (2 s up to a minute, with jitter, `Retry-After` honoured), and the run
   goes on waiting past the 5 tries for `agent.outageWait` seconds for that one request (default 3600; the count
   starts again at every request that gets through, so a run can last days). The wait is shown: "the gateway
   answered 529: waiting for the gateway, trying again in 40 s (120 s of at most 3600 s waited ...)". A summary or
   other request on the side is not waited for through a limit or a server error; in a chat (a person is there to see
   nothing happen) it is not waited for through any outage, and fails soon as it did before. A request with fallback models
   asks them after the wait, as for an outage before. In a chat the wait is a notice in the thread with its reason
   and "Stop ends the wait"; Stop, Ctrl+C or the IDE's stop button end it at once.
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
   up to four times in a turn, each stronger, and never ends the turn. A file the turn wrote itself (its notes file,
   its code) is read as often as the model needs with no such note.

## A run that goes on: no end while work is left

A run that persists (`agent.persistence`: `-p`, with or without `--goal`, a schedule's prompt run, a chat, the IDE, the
web page and the VS Code extension) does not give up on its own while work is left. Each point where a turn used to
end with work left becomes a recovery. Two things are kept apart: whether the run goes on (every entry point, unless
persistence is off), and whether anybody can answer a question in it (`-p` and a loop with no asker: nobody). Where
nobody can answer, a call that would ask is refused and counted, and what waits for the person ends the run (exit 3).
Where a person is there, the call asks them and the turn waits for the answer (waiting for them is not stopping), and
the notes the model gets say so: it may ask a real question as plain words ending in `?`, which ends the turn as a
question waiting for them. A refusal there (the question went unanswered) is told the model without "this run has
nobody to answer".

| Where a turn used to end | What a run that goes on does now |
|---|---|
| Sent back 5 times in a row with no tool call, or 100 times in a turn | The model's context is started afresh (below), told it ended its turn again and again while work is left, and how to mark a step done, or blocked with why; the counts start again |
| The repeat guard's third level (the same calls again and again) | The model still gives its last word with no tool to call (what it tried); then its context is started afresh, quoting that word, told to go another way |
| An answer still cut after 40 carries | Started afresh, told to keep answers short and put long text in files, in parts |
| A tool call cut at the limit 4 times in the same place (the turn failed) | Started afresh, told to write in parts of about 100 lines (`append: true`) |
| The window refused a request again after compacting (the turn failed) | Started afresh once; refused again straight after, the turn fails (the instructions and the tools alone do not fit: a person must change them) |
| A provider still away after `agent.outageWait` (or its line still full, an answer stalled, a connection lost or timed out, a 408, 429 or 5xx) (the turn failed) | Waited for again and asked again, the wait doubling from 2 s to 10 minutes, for as long as it takes |
| The engine's cache shared by its requests still full after the one 2 s wait (the turn compacted, then failed) | Waited for again 3 times, the wait doubling from 2 s; then compacted, then started afresh (the request filling it may be the run's own: a single slot, a cache all requests share); still full after both, waited for without end |
| The model wrote `BLOCKED:` | Questioned once: "check again, look for another way"; said again (with nothing written since), the turn ends `blocked` |
| The plan's only open steps are marked `blocked` (the turn ended `completed`) | Questioned once as a `BLOCKED:` is, and again after a write since; still so, the turn ends `blocked` (exit 5), naming the steps |
| A call refused because nobody could ask (the turn ended, exit 3; in a chat: the question went unanswered) | Sent back while work is left, told the refused calls wait for the person and not to get round them, to do the rest; with nothing written since the refusal, the repeat guard's last word, a `BLOCKED:`, or 5 send-backs end the turn `needs_decision` (exit 3), never a fresh start |
| An error event in the stream, or a garbled one (the turn failed) | An overload, a server's or upstream's failure, a timeout or a full line is tried again before any of the answer, and waited for after it as a provider away is; a key, a quota, the safeguards or a bad request end the run |
| A goal stuck: 3 turns in a row with no tool call while the check fails | The goal carries on; its next prompt says the turns did nothing and asks for another way; each turn more that does nothing waits longer first |
| A goal stuck: no check written in 3 turns | Code Arena writes the check itself: a fresh reader judges whether the goal is met, from the goal's own words |
| A goal's turn ends `blocked`, or with calls that wait for the person, and wrote nothing (the goal used to carry on) | The goal stops (`stuck`) and the run ends `blocked` or `needs_decision`: the turns after it would do the same |

**Started afresh** means what the model reads is made new: the session's opening notes, the run's first message whole
(its task, a goal's first prompt), what else came before the turn as far as 8,000 characters hold it (the last summary
and the person's last messages, so a session taken up with `--continue` keeps its task; a goal's next prompts are
Code Arena's own and are left out), the person's words of the turn with any sent while it worked (whole within half
the window; past that cut, the whole of it put in a `.code-arena/task-*.md` file and named), and a note that says why, lists
the files the turn wrote and the calls refused because nobody could ask, and holds the plan and the checklist. The rest is
gone from what the model reads; the session keeps every message. No file counts as read any more, so a file is read
again before it is rewritten whole. The note asks the model to read the files and the workspace to see where the work
stands, and to go on with a tool call.

**No busy loop.** Recoveries in a row with no file written between them wait first: none for the first, then 2 s,
doubling to 10 minutes (the base is the gateway's first wait before a try again; tests set it to zero). A provider
waited for starts at 2 s too. Each wait is shown, and Stop or Ctrl+C ends it.

**Many-turn chats.** A fresh start in a chat keeps the session's first task whole, the last summary and the person's
last messages within 8,000 characters, the words of this turn (those sent while it worked too), the plan and the files
this turn wrote. The stored session is not touched: the thread and the record keep every message and none of the
fresh start's own notes, and a session taken up again (`--resume`) reads its stored messages, not the short context.
A compaction after a fresh start counts what the session keeps from its end, so it folds at most as much as it did.

**What still ends such a run:** `--max-turns`, `--max-seconds` and `--max-cost` ([costs.md](costs.md)); a goal's own
budget (its steps, minutes, tokens and cost end the turn where they are used, and then the goal); Stop or Ctrl+C; a call that needs a decision nobody can
give (exit 3); a refusal waiting cannot cure (a key refused, a bad request, a missing model, a quota or plan spent, a
malformed answer outside the stream, a name that does not resolve or a certificate not trusted at a server that never answered in the
run, the safeguards refusing again after the plain summary; at a server that answered before, those are an outage,
waited for); a window refused again right after a fresh start; a `BLOCKED:` said twice; and a hook that stops the
session. A provider that never comes back is waited for without end: give an unattended run `--max-seconds`.

Also ending a turn: a real question to the person that only they can answer (the turn waits for their answer; they
send the next message). Sub-agents keep their 40 steps and then report to the agent that started it. Their waits for a
provider show in the parent as a line, and the parent's Stop ends them at once. `agent.persistence: false` ends a turn
at the model's first answer with no tool call and turns all of this off, in every entry point.

**A reply of thinking alone.** A model can plan the whole work in its thinking and end there, with no words and no
tool call; the thinking is not kept, so the next request would plan it all again. Where persistence is on, such a
reply is followed at once by a request to act, with thinking off; after the second in a turn, thinking stays off for
the rest of the turn.

## What ends a run, and how it says so

| End | `exit_reason` | Exit code |
|---|---|---|
| The model answered and nothing is left (or the goal's check passed) | `completed` | 0 |
| The turn ended with work left (a run with persistence off): sent back 5 times and no tool call; an answer still cut after 40 carries; the repeat guard ended the turn; a goal stuck | `unfinished` | 5 |
| The model wrote `BLOCKED:` and what blocks it, or left only plan steps marked blocked (where nobody answers: twice, questioned between) | `blocked` | 5 |
| A call needs a decision nobody can give | `needs_decision` | 3 |
| The session could not be saved (with `--keep-going`, only for a cause that will not pass) | `unsaved` | 6 |
| `--max-turns` or `--max-seconds` | `max_turns`, `max_seconds` | 4 |
| `--max-cost`, or a goal's `--cost` with the goal not met | `max_cost` | 4 |
| A run with `--keep-going` whose program died four times, or whose session somebody took up after it died | `crashed` | 1 |
| An error (a refusal waiting cannot cure; with persistence off, a provider that stayed away past `agent.outageWait`) | `error` | 1 |
| A goal's own budget (`--steps`, `--minutes`, `--tokens`) used | `completed`, as before: the limit was the person's | 0 |

`--output json` has `unfinished`: the sentence saying why ("stopped because the model ended its turn 5 times in a
row after being sent back to work, with no tool call: of your plan ..., 1 of 3 steps are done; open: 2 ..."). Text
output prints "The task is not done: ..." under the usage line. A schedule shows exit 5 as a failed run.

There is no default cap on steps, time or money in `-p`; `--max-turns N`, `--max-seconds N` and `--max-cost N` set one. A scheduled prompt
run is limited to 30 minutes (`schedules`), and a sub-agent to 40 steps: for hours of work give the task to the main
agent, with `--goal "TEXT --check COMMAND"` where it can be checked.

## Going on after a crash: `--keep-going`

    code-arena -p "PROMPT" --mode yolo --keep-going

The command is then a small parent, and the run a process of its own. When the run's program dies (killed, out of
memory, a crash), the parent starts it again from its session, at most 3 times, after 2, 15 and 60 seconds. The model
is told that its turn was cut off and which of its calls gave no result, each of which may have taken effect, so that it looks
before it makes one again. That is a request to the model, not a guarantee: for work that must never be done twice, give no
mode that does it unasked. What is said of a restart goes to standard error, and is a `notice` line with
`--output stream-json`; one result is printed at the end, for all starts together.

**What is never started again:** a run that finished, failed with an error, reached a limit, needs a decision, or was
stopped (Ctrl+C, Ctrl+\, `code-arena schedule stop ID`, or on Linux a TERM while the system and your session run on).

**A terminal that closes** or a connection that drops (a HUP) stops nothing on Linux and macOS: the run and its parent work
on. What they would have written to that terminal goes to `kept-runs/ID.log` in the data folder; output that you sent to a
file stays there, and output into a pipe goes to the log once nobody reads the pipe. The run says so as it starts, with
its ID. To stop it, press Ctrl+C before you close the terminal, or run `code-arena schedule stop ID` afterwards. On Windows
the console ends its programs: the run's record stays, and the timer below takes it up. A TERM or a shutdown is treated that
way too on macOS and Windows, and on Linux when it comes with a HUP, as at the end of a login; `schedule stop` keeps the
run from being taken up. One that dies after its work, while it sends its messages on and
closes its servers, is over too: its parent says the result. A `kill -9` of the run is a crash like any other.

**Limits count over all starts:** the steps of `--max-turns`, the seconds of `--max-seconds` (with the pauses, and up to the
last 5 seconds written down when the machine went down), and the money of `--max-cost`. A request that was on its way
when the program died is taken to have cost what it might have, since the provider may bill it. A goal's own budget goes on counting too, and the
goal is not set anew. The call of `--allow-once` is allowed once over all starts. What
sub-agents spend counts, those in worktrees too. You are told of the run once ([notices.md](notices.md)), at its end.

**Where to see it:** `code-arena schedule list`, and the IDE's Automation view and the page's Schedules, which show
each such run with its folder, how it stands and Stop. The page also shows the output of a run that has lost its
terminal; the native window names the file.

**After a restart of the machine** the run is taken up only where you set the system's timer with
`code-arena schedule install`: `code-arena schedule due`, which it calls, finds the run and gives it a parent again. The time the
machine was off counts toward no limit. The output of such a run goes to `kept-runs/ID.log` in the data folder, since its terminal is gone. The timer's process has the
environment of the timer, not of your terminal: a key given only as a variable there is not known (as for schedules). The mode is the one the run was started in,
`CODE_ARENA_MODE` included. Without a timer
nothing starts it; its session is there for `--resume` or for Continue in the chat.
In `code-arena sessions` such a run is at work, also in the pause before a start. `code-arena schedule list` shows the runs that are kept going, and `code-arena schedule stop ID` stops one, or keeps a
dead one from being started again.

**Never two at once.** The run holds a lock while it lives, whatever became of its parent, and nothing starts it while the lock is
held. A session that you opened or went on with since the run died is yours, and the run is not started again.

After the third restart a run that dies again ends with exit code 1 and `exit_reason` `crashed`. What was asked, the prompt too, is kept in
`kept-runs/ID/` in the data folder, readable by you alone, until the run ends.

Known limits: the
calls that an earlier start could not ask about are not in the result's `needs_decision`, and its `usage` (the tokens) is
that of the last start alone, while `steps`, `duration_ms` and `cost` are those of all.

**In a chat** nothing goes on by itself. Opening a session whose last turn was cut off shows the offer: `/continue` in the terminal,
Continue in the window and on the page.

## What is not done here

- A goal is still the way to say how the work is checked; the persistence above ends a turn only by the model's own
  words and the plan.
- A model that finishes but leaves a plan step unmarked is sent back 5 times and then, where nobody answers, started
  afresh and told to mark it, the wait growing each time with no file written (shown, and Stop ends it): say in the task that the plan is kept up to date, or
  turn persistence off.
- A stalled stream (15 minutes with no byte) and a network error on sending are not retried by the gateway; a run
  that goes on waits and asks again (above); with persistence off a turn fails.
- A sub-agent does not start afresh by itself: it reports what it could not do and the agent that started it goes on.
  Loop runs show their waits in the Tasks view only.
- The check Code Arena writes for a goal with none is judged by a model, which may find the goal met when it is not. Permissions are as before: a run that cannot ask refuses a call that would ask (exit 3);
  give it `--mode yolo` or `--allow-once`.
