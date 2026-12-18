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

## The file

`schedules.json` keeps the fields it always had. What 2.0 adds is optional: `guard`, `onlyIfChanges`, `hours`,
`retries`, `retryDelay`, `timeout`, `overlap`, `catchUp`, `dryFirst`, `confirmed`. A file without them reads as it
did. A run that was not made is kept in `schedules/NAME.skip`, which counts as the schedule's last time.

A program from before 2.0 would ignore these settings and run the schedule without them. So a schedule that uses
any of them (or variables in its prompt) is written with `"off": true` and its real state in `"paused"`: the older
program leaves it alone, and this one reads `paused`. A file with a policy this program does not know (from a newer
one) still reads; that schedule is not run, and its line says it needs a newer Code Arena. Change schedules with one
version of the program: an older one that saves the list drops the new fields.

## Not yet

Triggers other than time (file, git, after another schedule, a signal), actions after a run (chain, branch, PR,
notification, webhook), a form to edit all this in the IDE, the web and VS Code, the calendar conditions (weekends,
holidays, Jalali), battery and idle conditions, a per-schedule tool allow-list, and run results as data (tokens,
cost) are planned and not built.
