# Reliability and recovery

This says what Code Arena does so that work is not lost when the power, the disk, the program or the network fails, and
where it stops. It can only be as good as the disk: a drive or file system that reports a write as done before it is can
still lose it.

## Your files

`write_file` and `edit_file`, the IDE's Save, replace in files and the undoing of a shown change, work brought back
from a worktree, and memory files are written beside the target, flushed to the disk and then moved into its place.
After a power cut or a kill the file holds the old content or the new. On a full disk the write fails and the old
content stays. A symbolic link is followed to its file (a memory file rewritten by `/memory` is the exception: the link
is replaced, not followed), and permissions and owner are kept. A file that you may not write is not replaced.

Some files cannot be replaced and are written in place: one with a second name (a hard link), a read-only one that you
are still allowed to write, one whose folder takes no new file, one whose owner or group a new file would not have, and
on Windows a hidden or system file. There a full disk still leaves the old content (on file systems that write over a
file's own blocks), but a power cut in the middle of the write can leave a mix of old and new. Extended attributes and
access lists are not carried over to the new file. On Windows a second name of a file is not seen: after a write it
keeps the old content. A kill can leave a `.NAME.*.code-arena-tmp` file beside the target; it can be deleted.

Files written by shell commands, formatters run by your own tools, and `git` are theirs to keep safe.

## Sessions and /rewind

Every message, tool result and undo record is flushed to the disk when it is saved, so a power cut does not take back
work whose edits and commands already happened. The copy `/rewind` puts back, and a large result kept in a file of its
own, are flushed before anything refers to them, and the copy before the file is changed. The answer being streamed is
saved every few seconds; what came after the last save is lost.
A message that cannot be saved stops the turn (next section).

## Unsaved editor text

The IDE keeps unsaved changes aside about a second after you stop typing, replacing the backup whole. A backup that
cannot be read is named when the window opens, and left where it is.

## Settings

A change made through Code Arena replaces the settings file whole. A file that does not parse, or cannot be read, is
never written over. A copy of the last content of your own file that read well is kept beside it as `settings.json.bak`
(also when you edited it by hand, the next time Code Arena starts in a terminal or for the IDE); a project's files get
no copy. When your file is broken, the copy is used instead, deny rules and hooks included, and you are told. With no
copy, nothing the broken file set is in force, and you are told that too. An empty file beside a copy counts as broken:
to start over, delete the `.bak` as well, or write `{}`.

## A message that cannot be saved

A message is tried again briefly when the cause may pass (a full disk, another program's lock). If it still cannot be
written, the turn stops: no further tool runs and the model is not asked again. The error says so in the terminal, the
IDE and the other faces. A call of the same answer that had not run is answered "Not run".

What was not saved is held in memory, in order, and written first once the store takes writes again. It is lost if
Code Arena is closed before that. While messages are held, a compaction is not written.

`-p` ends with exit code 6 and `exit_reason` `unsaved`. With `--keep-going`, a cause that may pass is waited for (looked
at every 10 seconds, within `--max-seconds`), and the task then goes on in the same session.

## A newer store

A `sessions.db` of a newer version is refused with a message saying to update. Its files are left as they are. Versions
released before this change still move such a store aside.

## Snapshots and salvage

Once a day, when a program opens the store, it is checked in the background (`PRAGMA quick_check`) and, if it passes,
copied to `backups/` in the data folder. The three newest copies are kept. A copy is also made before an upgrade of the
store. A program that ends before the copy is done leaves it to the next one. A session you delete stays in the copies
until they age out.

A store that cannot be opened, or that the check or a write found damaged, is salvaged the next time it is opened while
no other program has it open. The rows that can be read go into a new store. If some cannot be read, the newest copy
fills them in, which can bring back sessions deleted since. The damaged files (with `-wal` and `-shm`) are moved into a
`damaged-DATE-TIME` folder, and the next session opened says what happened.

## Backup and restore

`code-arena backup [FILE]` writes a zip of the settings folder and of your part of the data folder: a consistent copy of
the session store, stored results, undo copies, memory, history, unsaved editor text, trust decisions and plugins. Logs,
caches, downloads and browser profiles are not in it, nor are the records of `--keep-going` runs, notices that wait to
be sent, and lock or half-written files. The notes of unsent chat messages and of the servers that answered are in it.

Without `--with-secrets`, `credentials.json` is left out, and keys and tokens written in the settings folder's JSON
files and their `.bak` and `.bad` copies (`env`, `headers`, the push address, values named token, key, secret or
password) are replaced by a note that
they were left out. A settings file that is not valid JSON is left out. Such rewritten files lose their comments.
Conversations are in the backup and may hold secrets. Sign-ins kept in the system's keyring are never in it.

`code-arena restore FILE` reads the whole archive first and refuses a damaged one, a store of a newer version, or a
store another Code Arena has open (versions released before this one are not noticed: close them). Files it replaces are
moved to `before-restore-DATE-TIME` in the same folder. Files the backup does not have stay. Where a key was left out,
the one in the file being replaced is kept. A scheduled run that was running or was to be taken up when the backup
was made is put back as interrupted, and is not run again. The issues that started a run since the backup stay noted
where the restore is made on the same computer; on another one, take the label off those that were done since.
Catalogues are in the backup by their addresses: `code-arena plugin catalogue refresh` reads them again.

The copy of the session store that goes into the zip is made in `backup-work/` of the data folder, never beside the
backup. The zip is copied to its place under a name that ends in `.part`, read again, and only then given its own name.

### A backup made by itself

`code-arena backup --to FOLDER [--every DAYS]` makes one every 7 days, or every 1 to 90 (`backup.folder` and
`backup.everyDays` in your own settings; a project cannot set them). The folder must be there; the best place is another
drive. The first is made at once. `code-arena backup --status` says when the last was made, when the next is due and
what went wrong; `code-arena doctor` says it too; `code-arena backup --off` ends it.

- **Your conversations are in these backups and may hold secrets.** Keys and tokens are left out, always. Choose no
  folder that others can read.
- It is looked at when a terminal chat or an IDE (the window, the web page, the VS Code view) starts and every hour
  while it is open, and by the system's timer (`code-arena schedule install`). With none of these nothing is made, and
  `-p` runs and editors over ACP make none. One process at a time makes it.
- A file `.code-arena-backups` marks the folder. Where the file is not there, the drive is taken as not connected:
  nothing is written, no folder is made, and the next look tries again. The timer says so at the first look that finds
  it so, not at each one after; `code-arena backup --status` and `doctor` say it as long as it lasts.
- The newest five of this computer are kept, told by their names (`code-arena-auto-COMPUTER-DATE-TIME.zip`). No other
  file is removed. Two computers of the same name that share a folder share the five.
- A copy that fails (a full drive) leaves the older ones and no half file. It is tried again at the next look, then once
  an hour. Closing the program or a power cut in the middle of a copy can leave a `.part` file and, in the data folder,
  `backup-work/`: the next one clears both away and makes the backup. The timer waits ten minutes for a copy at most:
  one that takes longer is made only while a chat or a window stays open.
- When two were missed it is said once in the next chat or IDE, and by `doctor` until one is made.

## What is kept when Code Arena ends

Code Arena can end at any moment: a power cut, a shutdown, a killed process. Nothing below is sent, started or stopped
without your word, except a scheduled run.

### Messages, loops, watches and commands

They are kept with the session, in the session store. A waiting message that a turn took and could not save stays
kept as waiting. When the session is opened again, you are told what was left.
The window, the web page and the VS Code view show it in the thread; the terminal chat shows it at the start.

- Messages that waited for a turn, those of the queue among them: they are the session's queue again, held, in their
  order. The list over the box has **Continue** and **Clear all**; typed, `/queued` shows them, `/queued send` goes on
  with them and `/queued discard` drops them ([more](chat-commands.md#queued-while-the-agent-works)). One whose turn had
  begun is marked so, as it may have done a part of its work. The words, the quote and the lines of files are kept;
  pictures and other attached files are not, and the message says so. The queue does not run such a message by itself:
  it is held before it, until you run that one now (it goes without its files) or remove it and send it again with them.
- Loops: `/loop again` starts them, `/loop forget` drops them.
- A pull request watch: `/pr watch N` watches again, `/pr stop` drops it. A watch that ended by itself is not offered.
- Commands run in the background or with no time limit: you and the model are told which processes of before may run
  still. The model is refused a second start of the same command while the first is seen to run. `/jobs stop-left`
  stops them; nothing is stopped before you ask. Whether a process is still the same one is told by when it began, on
  Linux and, since 2.11, on macOS and Windows; one of which that cannot be told is named and not stopped. What was
  noted by an older version on macOS or Windows has no such time and is only named too. On Windows what the command
  itself had started goes with it only while the command runs.

### Text typed and not sent

The window keeps it for the folder, while a turn runs too. The web page and the VS Code view give it to the program a
second after the last key, which keeps it for the session and puts it back in an empty box.

### Scheduled runs

A run is taken up once when the computer or the program ended while it ran: by `code-arena schedule due` (your system
timer) or an open IDE. It goes on in its session where it had said one, in the mode, folder and tools it began with,
and is told that its last calls may have taken effect. Where it had said no session yet, it begins again from its
prompt, with the issue or the data it was given. Its retries and `--then` actions follow as usual.

It is not taken up when you stopped it, when it is a dry run, when the schedule has `--catch-up skip` or is off, when
it began more than 7 days ago, when you have gone on with its session, or when it was itself a take-up that was cut
off. Closing the IDE, pressing Ctrl+C and `code-arena schedule stop` are a stop. A HUP (a terminal closed, a
connection dropped) is not. (A run with `--keep-going` works on through one, except on Windows; a scheduled run is
taken up afterwards.) A TERM is a stop on Linux unless the service manager says that the system or your session
is stopping; on macOS and Windows the two cannot be told apart, so the run is taken up. These are the rules of
`--keep-going` too.

### When no system timer is installed

`-p --keep-going` and `schedule add` say when nothing would take a run up after a restart, or only once you have
logged in, or when the timer is there but the system does not run it. `code-arena schedule install` sets the timer up,
starts it and says when it looks next ([schedules.md](schedules.md)); `code-arena doctor` says how it stands.

### Editors over ACP

A loaded session whose last turn was cut off says so, and offers `/continue`.

## Runs with --keep-going

See [long-tasks.md](long-tasks.md). The record of a run is flushed to the disk at each step. A run is taken up again
after its program died and after a power cut, once something starts it: its parent, or the system's timer
(`code-arena schedule install`). When its terminal closes or its connection drops it works on, its output in a log; on
Windows it is then taken up by the timer. Ctrl+C, Ctrl+\ and `code-arena schedule stop ID`
end it for good. A TERM does too on Linux, unless the service manager says that the system or your session is stopping;
on macOS and Windows a TERM or a shutdown cannot be told apart, so the run is kept.

## Network outages

### After a restart

The servers that have answered a model request (scheme, host and port) are written to `reached-servers` in the data
folder. A name that does not resolve, or a certificate that is not trusted, at one of those servers is waited for as an
outage (`agent.outageWait`). At a server that never answered it still ends the request after a few tries.

### Offline start

When the models cannot be listed, the list kept from the last answered listing is used, and said.

### A silent model server

`agent.stallTimeout` (seconds, default 900, at least 30) is how long a server may send nothing. When part of an answer
was already shown, the part is kept and the model is asked to carry on, as for a dropped stream.

### Unsent chat messages

A session kept with a chat in Arena is noted in `chat-backlog/` of the data folder. A later start with chat sync on
sends what such sessions of the same Arena still lack, in the background. It leaves alone sessions that are open, and
tries again while Arena is out of reach. Sessions from before these notes are sent when they are opened again.

### Push notices

A push that did not get through (no network, no answer, 408, 429, a server error) is kept in `notices-unsent/` of the
settings folder, without the address or token. It is tried again while the process lives, at the next start that has
notices set, and at `schedule due`, marked "(sent late)". After a day it is dropped. Desktop notices are not kept.

### Remote window (SSH)

How to work on a host at all is in [ssh.md](ssh.md). When the connection of a window to its host drops, the session goes
on there: its turn, the commands it runs, its background commands, a question that waits for you, and the terminals with
their shells. The window connects again and takes it up where it is. Nothing is run a second time.

- **How long.** `remote.keepAfterDrop` on the host, in minutes (60; at most 1440). After that the session ends as when
  its window closes, and offers Continue. 0 ends it with its connection, as before 2.11. A session with
  nothing left to do ends sooner: once neither a turn, a background command nor a sub-agent's task runs, after a few
  seconds, or after 30 minutes when terminals are open, whatever runs in them. A loop does not count as work.
- **A question** counts as a running turn and is shown again. Nothing is approved by itself. The two kinds that end
  after 5 minutes without an answer (a command you had allowed before text from outside came, and a host a command wants
  to reach) end so here too: the call is shown as not run.
- **The model waits where your computer asks it for the host**, which is how it comes
  ([ssh.md](ssh.md#who-asks-the-model)): there is no way to it while the line is down. Commands that run go on, and what
  the turn asks of the model waits, for `agent.outageWait` at most, and is asked once the window is back.
- **Where the host asks it itself**, with a sign-in of its own or a key you lent it, the turn works on, **and it costs
  meanwhile**: the model uses tokens with nobody at the window, for up to that time.
- **The window** says what goes on there and for how long at most. Stop, pressed while the connection is down,
  is sent once it is back, and ends the turn it was pressed in, never a later one. Closing the window then asks whether
  the task is let go on or stopped. The Stop is brought to the host as soon as it answers, by a process that works on
  after the window has gone, or at the next start of Code Arena here.
- **After the window is gone** (it crashed, or was closed with the task let go on), a window opened on the same host
  says that the task may still run, with Open, which takes it up. For that the key to it is kept on this computer, in a
  file of `remote-kept/` in the data folder that only you can read, until the session ends with its window or its time
  is past.
- **Messages** the host had not read go back into the box. Those it had read are not sent again. Where the session's
  process was killed meanwhile, nobody knows which were read: they go back with the words that it may have read them,
  and the thread shows whether it did.
- **On the host**, `code-arena sessions` lists such a session with `goes on by itself`, and
  `code-arena sessions --stop ID` ends it.
- **Another window** that you open the session in meanwhile keeps it: the first one, connecting again by itself, says so
  and waits for its Reconnect.
- A connection that says nothing for 15 s is taken as dropped. The host may think it open for many minutes more; the
  window's next one takes its place all the same. Where the session ends with its connection, a silence is waited for
  60 s while a turn runs.

What it does not do:

- Only the computer it was started from takes the session up as it is. Opened from another computer, picked in the
  session list of another window, or gone on with by `--continue`, it is taken over: its turn stops and can be
  continued.
- Where the host's login service ends what a login started (`KillUserProcesses=yes` of systemd-logind, or a container
  that ends with its connection), the session ends with the connection, as before.
- A host that restarts, or a Code Arena on it that is killed, ends the turn: Continue is offered.
- A Windows host ends the session with its connection, as before, and so does the editor extension's. The window may be
  on any system.
- An Arena key the window lent the host (`remote.sendKey`) stays in the memory of the host's process that much longer.
  Each new connection brings the key to use from the next turn on, or takes it back.
- While the host thinks a silent connection open, no [notice](notices.md) is sent for a question
  that waits.
- With the sandbox off, a program the agent runs on the host as you is not kept from reading that process's memory, and
  so the key that takes the session up.
- A session taken up again has the variables it began with: what you changed in `~/.bashrc` since is there once the
  window is closed and the folder opened again.

`scripts/quality/ssh_drop.sh` checks this with a real ssh and sshd on one Linux machine: a connection cut during a
command, one that is silent for 90 seconds, sshd's own process ended, and a window that closes; and that the agent, a
task and a language server there find what the login shell's files add, also after the session was taken up again. The
host has a key of its own in these checks: a model that waits for the window was not a part of them. No connection
between two computers was tried, and no login service that ends a login's processes. On a macOS host nothing of it was
tried: the tests of a session that goes on run on Linux alone, and only small parts of it are tested on macOS.

## Not covered

A provider app's turn runs its own tools and records at its end, so a save that fails is seen at its start and end, not
between its tools. Messages held unsaved are lost if Code Arena closes before the store takes writes. Desktop notices
are not sent again. A backup made by itself is not sent to another computer or a server, only to a folder. Background
commands are not ended with the program; they are recorded.
