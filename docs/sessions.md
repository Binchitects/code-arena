# All sessions in one list

Every conversation Code Arena keeps on this machine, whatever its folder, with what it does now: newest first.

```
code-arena sessions                        # the 30 newest, and every one a program has open
code-arena sessions cart tests             # those with both words in their title or folder
code-arena sessions --state waiting        # working, waiting, idle or interrupted
code-arena sessions --here                 # this folder's (-C names another)
code-arena sessions --limit 200 --json     # for a script
code-arena sessions --open ID              # in a window of its own
code-arena sessions --stop ID              # end one that goes on without its window
```

In the native window it is **All Folders** in the Sessions view (**Show the Sessions of All Folders** in the command
palette). It is read again every three seconds while it is on screen. A click opens a session in a window of its own, and the
one worked in stays as it is.

| State | What it means |
|---|---|
| working | a turn of it runs |
| waiting for you | it asked you something (a permission, a question, sudo's password) and goes on once you answer |
| interrupted | its last turn never ended: the program was closed, killed or crashed during it |
| idle | none of these; `idle, open` in the terminal's list when a program has it open |

A run with `--keep-going` ([long-tasks.md](long-tasks.md)) whose program died is `working` in the pause before it is
started again too, and `interrupted` only once nobody is left to start it: after a restart of the machine until the timer
takes it up. A task that another agent gave ([mcp-serve.md](mcp-serve.md)) stands as any other session; one that was cut
off is `interrupted`, and nothing takes it up but you. Sub-agents, those in worktrees too, are part of their session's work
and have no line of their own.

A session is not opened in a second place while a program has it open, since both would write it: the list says where it
is open instead. `--open` prints the command that takes the session up when there is no screen to open a window on (over
ssh, on a server), or when Code Arena was built without its window.

A session of this machine that was worked with from a window on another computer goes on by itself for a while when that
window's connection drops ([reliability.md](reliability.md#remote-window-ssh)). The list says so and since when
(`open.held_since` with `--json`). `--stop ID` ends it, as closing its window would; one whose window is connected is
stopped there. On the computer of the window, `--stop ID` brings the host a Stop that was pressed while the connection was
down; Code Arena starts that by itself.

The cost is what the session's turns cost by the prices you wrote ([costs.md](costs.md)): `about` when some of it is an
estimate, a `+` after it when some turns' cost is not known. It is added up from a session's next turn on, so an older
session has none until you go on with it. Money spent on turns you went back over with `/rewind` stays in it. What a
turn had cost when its program was killed is not known and not in it, but for a run with `--keep-going`, whose cost is
that of all its starts once it has gone on.

A paired phone shows the same sessions, with tasks, loops, schedules and Arena's chats in one list with them. One that a window,
the page or an editor has open is followed and written in there, together with it; one nobody has open is taken up by the process
that answers phones, three at most at one time, and goes on in the window when you open it there between two turns. One that is open
in a terminal, a `-p` run, a task another agent gave, a schedule's run at work, a window on another computer and a session of a folder
you do not trust can only be read on the phone ([phone.md](phone.md)).

The page in a browser and the editor extension show the states in the list they had, which is their own folder's sessions.
They are not told of other folders'. Sessions of another computer (an SSH host) are listed by the window that is on it.

## Where a session's time went: `code-arena trace`

```
code-arena trace                           # this folder's last session, as trace-ID.html here
code-arena trace ID --out slow.html        # another, by its id (code-arena sessions lists them)
```

It writes one HTML page to open in a browser. Each turn is a line of time with a bar for every answer of the model's and
every tool call: how long it took, whether it failed or was not allowed, and how long its question waited for you before
it ran. A click on a call shows [who decided it](trust.md#who-let-a-call-run) and the start of its result. At the top are each tool's calls and times, and the ten slowest
calls. A file that is there already is not written over without `--force`.

- The model's bar is all the time between two steps, so it has in it what Code Arena did there too (a hook, a
  compaction).
- Calls that ran at once overlap, and so a tool's times added up may be more than the turn's.
- What a sub-agent did is within the bar of the call that began it; its own calls are not drawn.
- The times of the calls are kept from 2.10 on. In an older session, or for a call that was cut off, they are told from
  when the messages were written, marked "about", and a call that failed may not be marked as failed.

The page has no script and loads nothing from anywhere. Secrets of the kinds Code Arena knows are hidden in it even where
`tools.hideSecrets` is off, but not every secret is of a known kind: **look through it before you share it**. The folder's path is
not in it unless a call, a message or a rule of yours that decided a call names it.

## How a session's state is known

A running program says it itself. Each has one small file in `live/` beside the session store (`sessions.db` in the data
folder), which only you can read: its process, what it is worked with (`terminal`, `window`, `browser`, `editor`, `run`,
`served task`, `held window`),
the ids of its sessions and what each does. No title and no text of a session is in it. The file is written when a state
changes and every 15 seconds, and goes when the program ends.

A program that was killed leaves its file. Whether it still runs is told by a lock it holds for as long as it lives, which
the system lets go of however the program ends, on Linux, macOS and Windows; another program that is later given the same
process id does not hold it. Where the file system has no locks, a file not written for a minute is taken for a dead one's.

The list is read through a connection of its own to the store, by an index, and only as far as it is shown: a running
session does not wait for it. Nothing of it is sent anywhere.

## The JSON

`{"version": 1, "sessions": [...], "more": false}`. `more` says that the limit left some out. A session has `id`, `title`,
`folder`, `model`, `state` (`working`, `waiting`, `idle`, `interrupted`), `updated` (milliseconds since 1970), `age`,
`messages`, `turns` and `resume` (the command that takes it up in a terminal), and where they are known:

- `open`: `{"pid", "face"}`, the program that has it open;
- `since`: since when it is in its state;
- `cost`: `{"words", "by": [{"currency", "amount"}], "approx", "partial"}`.

`version` changes only when a key is renamed or goes.
