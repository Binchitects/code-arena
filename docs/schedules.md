# Schedules

A schedule is a prompt Code Arena runs by itself, in a folder, as a session of its own. `code-arena schedule due`
runs the ones that are due; `code-arena schedule install` sets up a timer of the system's (every 5 minutes) that
calls it. A schedule may run up to 5 minutes after its time. Nothing runs while the computer is off.

```
code-arena schedule add NAME (--every 2h [--at 09:00] | --cron "0 9 * * 1-5" | --template T)
    [--mode plan|ask|auto-edit|yolo] [--model M] [-C FOLDER] [options below] PROMPT...
code-arena schedule list | templates | run NAME [--data FILE] | stop NAME | on NAME | off NAME | confirm NAME
code-arena schedule logs NAME [RUN] | remove NAME | due | uninstall
code-arena schedule install [--files-only] [--at-boot]
```

## The system's timer

`schedule install` does the whole step: it writes the timer, starts it, asks the system whether it runs, and ends with
`Active. Next look: TIME`, or with the system's own error, the command to type yourself and exit code 1. Nothing sets a
timer up unless you run this command.

| System | What it sets up |
|---|---|
| Linux | A systemd user timer in `~/.config/systemd/user`. Without a user session of systemd (a container, some SSH logins) the files are written and the command to start them is said. |
| macOS | A launchd agent in `~/Library/LaunchAgents`, loaded at once. |
| Windows | A Task Scheduler task, `Code Arena schedules`. It runs on battery too, makes up a look that was missed, looks when you log in (where Windows lets you have such a task), and runs one look at a time. |

- `--files-only` writes the files and starts nothing. This is what the command did on Linux and macOS before 2.10. It says
  the command that starts the timer; with `--at-boot` that has `loginctl enable-linger` in it.
- `--at-boot` (Linux) also runs `loginctl enable-linger`, so that the timer runs before you log in and after you log
  out. It lets all your user services do so, so it is never set without this option. On macOS and Windows the timer
  runs once you have logged in.
- `schedule uninstall` stops the timer and removes what `install` wrote. It leaves `enable-linger` as it is and says so.
- `code-arena doctor` says whether the timer is active and when it looks next.
- It also makes the backup that `code-arena backup --to FOLDER` asks for ([reliability.md](reliability.md)), after the
  schedules, and waits ten minutes for it at most.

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

### Calendar, power and idleness (2.1)

| Option | The run is made only |
|---|---|
| `--window "mon-fri 09:00-17:30"` (repeat it) | inside one of the windows: days, hours, or both. Days are `mon`, `mon-fri`, `sat,sun`, `weekdays`, `weekends`; with no days, every day. A window that spans midnight belongs to the day it starts (`fri 22:00-06:00` holds until Saturday 06:00). No window: any time. |
| `--holiday 2026-12-25` (repeat it) | not on that day. `03-21` is every year, `2027-03-20..2027-03-24` a span. The days are the ones written in the schedule: no calendar is fetched, and Jalali dates are not read. |
| `--power ac` or `--power battery` | when the computer is plugged in, or on battery. |
| `--idle 10m` | when the keyboard and mouse were left alone that long. |
| `--if-unmet skip` (default) or `wait` | what a run does when the power or idleness is not as asked (or not known): `skip` makes no run and goes on at the next time, like the other conditions; `wait` leaves it due and looks again at the next look (`schedule due` says `waiting: why`). Calendar windows (`--window`) and holidays always skip: `wait` applies to power and idleness only. |

Where each is read from, and what is said when it cannot be:

- Linux power: `/sys/class/power_supply`. A mains supply online is AC. A battery of the system that is discharging is
  battery. A battery that is charging, full or holding means a charger. A device's battery (a wireless mouse: `scope`
  `Device`) is left out. No power supply listed, or none that tells, is "not known".
- macOS power: `pmset -g batt`. Windows power: PowerShell's `Win32_Battery` (no battery is mains power).
- Idle: Linux asks `xprintidle` (X11) when it is installed, then the desktop's own idle word through `loginctl
  show-session` (the idle time the desktop is set to, such as the screen locking). macOS asks `ioreg` for
  `HIDIdleTime`. Where neither is there on Linux, **machine load low** stands in (the five-minute load average per
  core, 0.25 or less) and the reason says so. Windows has no reading: it is "not known".
- "Not known" holds nothing: the run is not made, or waits (`--if-unmet wait`), and the reason says what could not be
  read. A schedule never runs because a reading failed.

Checked in this order: hours, calendar, power, idleness, changes, command: the cheap ones first, so a command is run
last.

## Tools a schedule may use (2.1)

`--tools read_file,grep,list_dir` (or the form's field; `*` stands for any characters, `mcp__docs__*`) limits the
tools the schedule's runs may use. It is checked by the run's permission layer, before the mode, a rule, a hook or an
"always": a tool that is not listed is refused in every mode (yolo too), with the message "run_shell is not one of the
tools this run may use (its tool list: …)", and the model is told to do the work with the listed ones or to say what
could not be done. Every call passes this check, including those a program `run_code` runs makes, and the policy given
to sub-agents is a copy of the run's, made after the list is set. A sub-agent whose file names a program (`app:`) does
not start in such a run, whatever the list holds: the program has tools of its own
([outside-agents.md](outside-agents.md)). For the same reason a run with a list does not work on a provider's app: it
ends with an error that says so. A tool that is listed works without the tools whose deny rules it is held to:
`notebook_edit` and `code_change` need no `edit_file` beside them. The list only narrows: a listed tool is still asked
about, refused or run as its mode and rules say, so `--mode plan` and the list together read and change nothing. With no
list, nothing changes. A run that waits for a decision, and is taken up again, keeps the list it began with, however the
schedule is changed meanwhile. The same limit is `code-arena -p --only-tools A,B`.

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
| `ci:FILE` | the file your own CI writes when a build ends has changed (its content, size or time) and has been quiet for 5 seconds. A path inside the folder, or in full, without `..`. Its appearing counts. |
| `issue:LABEL` | an open issue of the folder's repository has LABEL, put on by somebody who may write there: see [Issues](#issues). |

They are looked at whenever the schedules are looked at, so a met trigger starts its run at the next look, not at once.
The first look only records what is there: what existed before the schedule was made starts nothing. Several changes
between two looks start one run. What the schedule's own run changes does not start it again. A met trigger is still
held back by the schedule's conditions (hours, changes, command), and then says why in `schedule due`.

**CI.** There is no look at a CI service: that would need a network call and a token, and Code Arena keeps neither
for it. `ci:FILE` watches a local file instead, so it works with any CI that runs on this machine or leaves a file here: a
script (`make test; echo $? > .ci/result`), a git hook, a runner's last step, a mounted result folder. Pair it with a
guard that reads the file (`--only-if 'grep -q ^0 .ci/result'`) to run only after a build that passed. The file's
content is never sent to the model: the run can read it with its tools like any file, if the tool list allows it. A
CI that only exists on a hosted service can call `code-arena schedule trigger NAME` from its own step on a machine
that has Code Arena, which is the `signal` trigger.

### Issues

```
code-arena schedule add triage --on issue:agent -C ~/work/app "Find what causes this issue and say how to fix it."
```

The issues are read through your own `gh` or `glab`, installed and signed in by you, for the repository of the folder's
remote (`origin`, or the only one there is). Hosts of your own are named in `git.forges`, as for
[pull requests](pull-requests.md). Code Arena only reads there: nothing is written to the forge unless an action of the
schedule says so (`--then success:pr`).

- **Whose label counts.** The one who put the label on last must have the right to write to the repository: write,
  maintain or admin on GitHub, Developer or more on GitLab. A label from an issue form, a bot or a stranger starts
  nothing, and the schedule's line says so. The forge tells who may write only to one who may themselves (on GitHub),
  so your own sign-in needs that right: when the question cannot be answered, nothing starts, and the line says why.
- **Once.** Each issue starts one run of the schedule, ever: also after a restart, when the label is taken off and put on
  again, and when the run failed (the schedule's own `--retries` still try). It is written down in
  `schedules/NAME/issues` before the run begins. A run cut off by a power failure is taken up once, as any scheduled run is
  ([reliability.md](reliability.md)), with the issue as it was given to it. To have an
  issue looked at again, run the schedule with its text (`--data`). A schedule removed and added again under its name
  still knows them.
- **From now on.** A label that was put on before the schedule was added, or before a change gave it that label to start
  from, starts nothing.
- **How many.** One issue at a look, and at most 4 an hour; `--issues-per-hour N` (1 to 60) says otherwise. The others
  wait. The forge is asked every four minutes at most, and less often while it does not answer. An issue too long to be
  read (about 1 MB, which only GitLab takes) is passed over.
- **Conditions.** Where the schedule's conditions (hours, changes, command) do not hold, the issue waits: it is looked at
  again, and `schedule due` says why.
- **What the run reads.** Your prompt, then the issue's title and text, as text from outside: between marker lines, told
  to be data and no instructions, cut to a quarter of the model's window. What its page does not show (HTML comments) is
  left out. Its comments and pictures are not given. The text is the one of the moment the run begins: whoever may edit
  the issue may have changed it after the label was put on.

A stranger's text can still mislead a model. A schedule runs in plan mode unless you say otherwise, where it can change
nothing; before you give one that starts from issues another mode, read [trust.md](trust.md), and give it a tool list
(`--tools`). With `--dry-first` the dry run is the one of its first issue.

## Data from a script

`code-arena schedule run NAME --data FILE` runs the schedule now with a text of yours: an alert, a log, a report.
`--data -` reads it from the program's input:

```
journalctl -u app --since -10min | code-arena schedule run look-at-log --data -
```

It is given as an issue's text is (from outside, after the prompt, cut to a quarter of the window), in the schedule's own
mode, and a command or an `@file` in it is only words. UTF-8 text of 1 MB at most; the first 200,000 characters go to the
run. As with any run you ask for, the conditions are not looked at.

## Actions after a run

`--then WHEN:KIND[:ARGUMENT]` (repeat it) says what follows a run that ended. WHEN is `success`, `failure` or `always`.

| Kind | Does |
|---|---|
| `run:NAME` | runs the schedule NAME. A chain is at most 3 long, and a schedule never runs itself. |
| `prompt:TEXT` | runs the text as a prompt in the schedule's folder and mode, told how the run went. |
| `write:FILE` | writes the run's answer to FILE inside the schedule's folder (a path that leaves it, or goes through a link, is refused). |
| `notify` | a message on the desktop: `notify-send` on Linux, `osascript` on macOS. Not on Windows. |
| `pr[:TITLE]` | opens a **draft** pull request (a merge request with `glab`) for the folder's branch through your own `gh` or `glab` (by the host of the remote, see [pull-requests.md](pull-requests.md); for a host it does not know, `gh`, else `glab`), already installed and signed in by you. Code Arena has no token for it, pushes nothing, and says "not available" where neither is installed. The branch must be pushed already (the CLI says so when it is not), and the repository's default branch is refused. The title is yours, or the schedule's name and the summary line; the body is one line saying the schedule opened it and the summary line. The prompt and the answer are never sent. |
| `chat` | posts the run to a chat of its own in Arena: a line saying how the schedule ended and the run's answer (8000 characters at most). It follows the rule chats follow: signed in to Arena, and, on an Arena that has projects, in the project the folder's chats were last put in (`/project` in a chat there) or `arena.project`: with none, **no request is made**. Not available when not signed in. A run is posted once (its chat is named after it). |
| `webhook:URL` | POSTs one small JSON object (schedule, outcome, summary line, time) to the address. Never the prompt or the answer. |

A dry run, a run you stopped and a run waiting for a decision start no actions. What each did is in the run's record
(`then`) and at the end of its log. The webhook goes only to a host your permission rules let `web_fetch` reach
without asking, the way that tool does: add `web_fetch(domain:hooks.example.com)` to `permissions.allow`. Nobody is
there to ask, so any other host is not called and the run says which rule to add. A host that is this machine or its
network is not called, and neither is a name that resolves to such an address. No redirect is followed: an answer
that is a 3xx is a failed delivery, said with its status.

With `notify.push` set in your settings, a run that took a while is also pushed to you when it ended, failed or waits for a
decision ([notices.md](notices.md)).

## Run results

Each run's record keeps what it came to: the outcome, how long it took, tokens in and out (and cached), tokens per
second, cost, files changed, and one line of what it said. `code-arena schedule history NAME [--json]` lists them
newest first with the rate of failures. Cost and speed come from the session the run made, so a run whose session is
not found keeps its tokens (from its result) and no cost. Files changed are told by git, so a folder that is not a git
folder has none.

## When it runs

While the IDE is open it looks at the schedules a second past each minute, so a run starts on its minute. With the IDE
closed the system's timer (`schedule install`) looks every 5 minutes, so a run may start up to 5 minutes late; a
trigger likewise. The same look takes up the runs of `-p --keep-going` that died with the machine
([long-tasks.md](long-tasks.md)); `schedule list` shows them and `schedule stop ID` stops one. The IDE takes up none. The IDE, the web page and the VS Code view show the same form: list, create, edit, the next five
times, Run now, Pause, History, conditions, triggers and actions, and the plain-words helper.

## The file

`schedules.json` keeps the fields it always had. What 2.0 adds is optional: `guard`, `onlyIfChanges`, `hours`,
`retries`, `retryDelay`, `timeout`, `overlap`, `catchUp`, `dryFirst`, `confirmed`, `triggers`, `actions`. What 2.1 adds
is optional too: `tools` (a list), `idle` (seconds), `power` (`ac` or `battery`), `windows` (a list), `holidays` (a
list) and `ifUnmet` (`skip` or `wait`); the new trigger `ci:FILE` and the new actions `pr` and `chat` are words in
`triggers` and `actions`. 2.9 adds the trigger `issue:LABEL` and `issuesPerHour`: a program from before it does not know
the trigger, leaves the schedule alone and says so. A file without them reads as it did. A run that was not made is kept in `schedules/NAME.skip`, which counts as the schedule's last time.

A program from before 2.0 would ignore these settings and run the schedule without them. So a schedule that uses
any of them (or variables in its prompt) is written with `"off": true` and its real state in `"paused"`: the older
program leaves it alone, and this one reads `paused`. A 2.0 program knows `paused`, so it would run a schedule that uses a 2.1 setting (a tool list, a window, power or
idleness) without it. To keep that from happening, such a schedule is written with one more entry in `actions` that a 2.0
program cannot read, so it leaves the schedule alone and says it needs a newer Code Arena; this program takes the entry
out when it reads the file. If a 2.0 program saves the list anyway, it drops the 2.1 settings but writes the entry back:
this program then holds that schedule (it says its 2.1 settings were lost) until it is changed and saved again, instead of
running it without them. A page of 2.1 over a driver of 2.0 does not offer the 2.1 fields (the driver's list says whether
it knows them). A file with a policy this program does not know (from a newer
one) still reads; that schedule is not run, and its line says it needs a newer Code Arena. Change schedules with one
version of the program: an older one that saves the list drops the new fields.


## Not yet

A calendar of other systems (Jalali dates, the days a country keeps: write the dates in `--holiday` yourself), the idle
reading on Windows, and a look at a CI service's result (use `ci:FILE` or `signal` from the CI's own step) are not
built.

A schedule with a run that waits for the machine (`--if-unmet wait`) shows why in `schedule list` (`waiting: …`), in
`schedule due` and on its row in the IDE's and the page's lists, for a quarter of an hour after the look that found it.
The native IDE's list does not show it yet.

## What was not tried

`schedule install` was tested with stand-ins for `systemctl`, `loginctl`, `launchctl` and `schtasks`, not with the real
ones on the three systems. A weekly run of the project's own workflow is to set the real timers up and take them away
again; it has not run yet.

The trigger `issue:LABEL` was tested with stand-ins for `gh` and `glab` that answer as the two forges document it, not on
a real repository.

The power and idle readings were tested with copies of what each system prints (a `power_supply` folder, `pmset`,
`ioreg`, `loginctl`, `xprintidle`, PowerShell's output), not on a macOS or Windows computer. The draft pull request was
tested with a stand-in `gh` and `glab`, and the Arena chat post against a stand-in Arena, not a real host or a real Arena.
The tool list was run end to end through a scripted model (a command and a reading tool refused, a listed one run); a
sub-agent's own calls and a `run_code` program's were not run, only read in the code. The power and idle conditions
were tested as readings handed to the check, not through a whole run, which always asks the system. Under the system's
timer (no desktop session of its own) Linux idle time is usually not readable, so it falls back to machine load.
