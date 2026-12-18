# Schedules

A schedule is a prompt Code Arena runs by itself, in a folder, as a session of its own. `code-arena schedule due`
runs the ones that are due; `code-arena schedule install` sets a timer of the system's (every 5 minutes) that calls
it. A schedule may run up to 5 minutes after its time. Nothing runs while the computer is off.

```
code-arena schedule add NAME (--every 2h [--at 09:00] | --cron "0 9 * * 1-5" | --template T)
    [--mode plan|ask|auto-edit|yolo] [--model M] [-C FOLDER] [options below] PROMPT...
code-arena schedule list | templates | run NAME | stop NAME | on NAME | off NAME | confirm NAME
code-arena schedule logs NAME [RUN] | remove NAME | due | install | uninstall
```

## Safe by default

A new schedule runs in plan mode (it reads, it changes nothing) unless you give `--mode`. Ask mode refuses every
change, because nobody is there to allow it. `--dry-first` makes the first run a dry run in plan mode, whatever
`--mode` says. After it, the schedule waits: read the run (`schedule logs NAME`), then `schedule confirm NAME` lets
it run as it is set. Until then a run by hand is a dry run too. After the confirmation the schedule goes on from its
last run, so its first real run comes one interval after the dry one.

## Conditions

Checked when the timer finds a run due, before any model is asked, so a run that is not wanted costs nothing. A run
that is not made is not made up later: the schedule goes on at its next time, and `schedule due` and `schedule list`
say why. Not checked for a run you ask for (`schedule run NAME`, Run now).

| Option | The run is made only |
|---|---|
| `--only-if COMMAND` | if the command exits 0. It runs through the shell, in the schedule's folder, 60 seconds at most, its output dropped. |
| `--only-if-changes` | if the folder has changes (`git status` says something). A folder that is not a git folder cannot be told, so it counts as not met. |
| `--between 09:00-17:30` | inside these local hours. `22:00-06:00` spans midnight. |

The hours are looked at first, then the changes, then the command, so a command is not run outside the hours.

## Retries, time limit, overlap, catch-up

| Option | Meaning |
|---|---|
| `--retries N [--retry-delay 5m]` | a run that fails is tried again up to N times (at most 10), after the delay. Each try is a run of its own, numbered in its record. A run you stop, or one waiting for a decision, is not retried. |
| `--timeout 30m` | a run that lasts longer is asked to stop (TERM), ended 10 seconds later if it does not, and fails with exit code 124. Its log says so. At most a day. |
| `--overlap skip` (default) | a run due while the one before runs still is not made. |
| `--overlap queue` | it waits up to 4 minutes for the earlier run to end, then runs. Waiting in `schedule due` holds up the schedules after it. |
| `--catch-up once` (default) | a time that passed while nothing ran it (the computer off) runs once, late, however many passed. |
| `--catch-up skip` | a time that passed more than 10 minutes ago is not run: the schedule waits for its next time. |

## Variables in a prompt

Filled in when a run begins; the schedule keeps its prompt as written.

| Variable | Value |
|---|---|
| `{date}` | today, local, `2026-12-17` |
| `{branch}` | the folder's git branch (`(not a git folder)`, `(detached)`) |
| `{changed_files}` | the files git lists as changed, 40 at most, `(no changes)` |
| `{previous_run_summary}` | the end of the newest earlier run's output (600 characters), or `(this is its first run)` |

Any other `{word}` stays as written, and `{{date}}` is written as the words `{date}`. A prompt from before 2.0 that
had one of these four words in braces now gets them filled in; write it with double braces to keep it.

## Templates

`code-arena schedule templates` lists five ready schedules, all in plan mode: `daily-review`, `dependency-audit`,
`flake-hunter`, `changelog-draft`, `stale-branches`. `schedule add NAME --template T -C FOLDER` starts from one: its
prompt, its cron time and its mode, which `--every`, `--cron`, `--mode` and your own prompt words replace or add to.

## Plain words for the time

`schedule add NAME --when "every weekday at 9"` (and the form's When field) turns words into a cron and says what it
made. `schedule when WORDS...` shows the words, the cron and the next five times without saving anything. Understood:
`every 15 minutes`, `every hour`, `every day at 8:30`, `every weekday at 9`, `every monday and friday at 18:30`,
`on the 1st at 8`, `noon`, `midnight`, `9am`, `5:30pm`. What is not understood is said, never guessed.

## Triggers

A schedule may have triggers besides its time, or instead of it (`--every` left out, or `0`). `--on WORD` adds one
(repeat it):

| Trigger | Starts a run when |
|---|---|
| `files:GLOB` | a file inside the glob has changed (modified time or size) and has been quiet for 5 seconds. Files the folder's `.gitignore` leaves out and `.git` are not looked at; 20000 files at most. |
| `git:commit` | the folder's `HEAD` is a new commit. |
| `git:tag` | a new tag appeared. |
| `after:NAME` | the schedule NAME ended a run. A cycle of `after:` triggers is refused when saved. |
| `signal` | `code-arena schedule trigger NAME` was run (or Signal was pressed in the IDE). |

They are looked at whenever the schedules are looked at, so a met trigger starts its run at the next look, not at once.
The first look only records what is there: what existed before the schedule was made starts nothing. Several changes
between two looks start one run. What the schedule's own run changes does not start it again. A met trigger is still
held back by the schedule's conditions (hours, changes, command), and then says why in `schedule due`. Not done: a
trigger on the result of CI.

## Actions after a run

`--then WHEN:KIND[:ARGUMENT]` (repeat it) says what follows a run that ended. WHEN is `success`, `failure` or `always`.

| Kind | Does |
|---|---|
| `run:NAME` | runs the schedule NAME. A chain is at most 3 long, and a schedule never runs itself. |
| `prompt:TEXT` | runs the text as a prompt in the schedule's folder and mode, told how the run went. |
| `write:FILE` | writes the run's answer to FILE inside the schedule's folder (a path that leaves it, or goes through a link, is refused). |
| `notify` | a message on the desktop: `notify-send` on Linux, `osascript` on macOS. Not on Windows. |
| `webhook:URL` | POSTs one small JSON object (schedule, outcome, summary line, time) to the address. Never the prompt or the answer. |

A dry run, a run you stopped and a run waiting for a decision start no actions. What each did is in the run's record
(`then`) and at the end of its log. The webhook goes only to a host your permission rules let `web_fetch` reach
without asking, the way that tool does: add `web_fetch(domain:hooks.example.com)` to `permissions.allow`. Nobody is
there to ask, so any other host is not called and the run says which rule to add. A host that is this machine or its
network is not called, and neither is a name that resolves to such an address. No redirect is followed: an answer
that is a 3xx is a failed delivery, said with its status. Not done: a draft pull request, a message in Arena chat.

## Run results

Each run's record keeps what it came to: the outcome, how long it took, tokens in and out (and cached), tokens per
second, cost, files changed, and one line of what it said. `code-arena schedule history NAME [--json]` lists them
newest first with the rate of failures. Cost and speed come from the session the run made, so a run whose session is
not found keeps its tokens (from its result) and no cost. Files changed are told by git, so a folder that is not a git
folder has none.

## When it runs

While the IDE is open it looks at the schedules a second past each minute, so a run starts on its minute. With the IDE
closed the system's timer (`schedule install`) looks every 5 minutes, so a run may start up to 5 minutes late; a
trigger likewise. The IDE, the web page and the VS Code view show the same form: list, create, edit, the next five
times, Run now, Pause, History, conditions, triggers and actions, and the plain-words helper.

## The file

`schedules.json` keeps the fields it always had. What 2.0 adds is optional: `guard`, `onlyIfChanges`, `hours`,
`retries`, `retryDelay`, `timeout`, `overlap`, `catchUp`, `dryFirst`, `confirmed`, `triggers`, `actions`. A file without them reads as it
did. A run that was not made is kept in `schedules/NAME.skip`, which counts as the schedule's last time.

A program from before 2.0 would ignore these settings and run the schedule without them. So a schedule that uses
any of them (or variables in its prompt) is written with `"off": true` and its real state in `"paused"`: the older
program leaves it alone, and this one reads `paused`. A file with a policy this program does not know (from a newer
one) still reads; that schedule is not run, and its line says it needs a newer Code Arena. Change schedules with one
version of the program: an older one that saves the list drops the new fields.


## Not yet

The calendar conditions (weekends, holidays, Jalali), battery and idle conditions, a per-schedule tool allow-list,
a draft pull request and an Arena chat message as actions, and a CI result as a trigger are planned and not built.
