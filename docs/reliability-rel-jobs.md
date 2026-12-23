# What is kept for a session when Code Arena ends, and what is taken up

Code Arena can end at any moment: a power cut, a shutdown, a killed process. This is what happens to work that was
waiting or running then. Nothing below is sent, started or stopped without your word, except a scheduled run.

## Messages, loops, watches and commands

They are kept with the session, in the session store. When the session is opened again, you are told what was left.
The window, the web page and the VS Code view show it in the thread; the terminal chat shows it at the start.

- Messages that waited for a turn: `/queued` shows them, `/queued send` sends the messages, `/queued discard` drops
  them. Commands among them are listed for you to type again. Only the words are kept, not their pictures.
- Loops: `/loop again` starts them, `/loop forget` drops them.
- A pull request watch: `/pr watch N` watches again, `/pr stop` drops it. A watch that ended by itself is not offered.
- Commands run in the background or with no time limit: you and the model are told which processes of before may run
  still. The model is refused a second start of the same command while the first is seen to run. `/jobs stop-left`
  stops them. Whether a process is still the same one can be told on Linux only; elsewhere it is named and not
  stopped.

## Text typed and not sent

The window keeps it for the folder, while a turn runs too. The web page and the VS Code view give it to the program a
second after the last key, which keeps it for the session and puts it back in an empty box.

## Scheduled runs

A run is taken up once when the computer or the program ended while it ran: by `code-arena schedule due` (your system
timer) or an open IDE. It goes on in its session where it had said one, in the mode, folder and tools it began with,
and is told that its last calls may have taken effect. Its retries and `--then` actions follow as usual.

It is not taken up when you stopped it, when it is a dry run, when the schedule has `--catch-up skip` or is off, when
it began more than 7 days ago, when you have gone on with its session, or when it was itself a take-up that was cut
off. Closing the IDE or pressing Ctrl+C is a stop. A shutdown is told from a stop on Linux only.

## When no system timer is installed

`-p --keep-going` and `schedule add` say when nothing would take a run up after a restart, or only once you have
logged in. `code-arena schedule install` sets the timer up.

## Editors over ACP

A loaded session whose last turn was cut off says so, and offers `/continue`.
