# Going back: `/rewind`, `/plan undo` and the agent's changes

Before one of the agent's own tools writes a file, what the file held is kept. That is what is put back.

| What you say | What goes back |
|---|---|
| `/rewind` | Nothing: your questions are listed, each with a number |
| `/rewind N` | The files and the conversation, to before question N |
| `/rewind N code`, `/rewind N chat` | Only the files, or only the conversation |
| `/plan undo N` | The files, to before step N of the plan began (in the run that began it only) |
| **Rewind to here** beside a question | As `/rewind N`, with what would change shown first |
| **Revert** under **Agent changes** (the window) | One file, to before the agent first wrote it or to what you accepted |

**What shell commands change is not covered.** Only files that the agent writes with its own tools are kept: what a
command, a build or a formatter changed stays as it is. Git, or a copy of your own, is what brings that back.

## The last passing state

When a check passes (a test, a build, a lint, a step's check), the files are marked as they are then. When the same
check fails later, after more than one write, its result names what was written since, and the agent can put that back
with its tool `restore_passing`, which only the session's own agent has. The tool is asked about as any edit is, leaves
a file that you changed meanwhile and says so, and says plainly when no check has passed. The change is the turn's:
`/rewind` takes it back too. The marks are kept in memory for the last eight checks, so they end with the run, and
`/rewind`, `/plan undo` and **Revert** clear them. What commands changed is not covered here either.

## Files changed since

What the agent left in each file is known by its length and a hash. A file that holds something else when you go back
was changed since, by you or by a command, and you are told before it is written over:

- In the terminal `/rewind N` names such files and does nothing yet. `/rewind N keep` goes back and leaves them as they
  are; `/rewind N overwrite` puts them back too, and those changes are lost.
- The window and the page name them, with a box to put them back too. Where nobody is asked (**Edit**, **Answer
  again**), they are left, and the chat says which.
- `/plan undo N` leaves them and says so; `/plan undo N overwrite` puts them back too.

A link put where the file was counts as such a change: `overwrite` puts the file in the link's place, and what the link
leads to is never written. A file whose folder has become a link is not put back, and you are told.

A change of yours that the agent wrote over later is told as well, when going back would go past it.

## After a restart

The copies are kept with the session, so all but `/plan undo` works when the session is resumed, in the terminal, the
window or the page. They are in `undo/` beside `sessions.db` in the data folder, in files that only you can read (as
your account's other files, on Windows).

- **Files that may hold secrets are never copied to the disk**: by name (`.env`, keys, key stores, sign-in files, names
  with `secret` or `credential` in them, what is in `.ssh` or `.aws`) or because their text holds what looks like a key,
  an address with a password in it, or a value given to a name such as `password` or `token`. Their copy is in memory only,
  so they go back in the run that changed them and not after a restart. You are told which. Nor is their hash written
  down: one the agent made is taken for changed since after a restart, and left unless you say `overwrite`.
- The same goes for a file over 32 MB, and for a new copy once a session keeps 256 MB.
- The last 50 questions of a session are covered. The copies of a session not used for 30 days go, and past 1 GB in all
  those of the sessions used longest ago. This is done at most once a day, in the background.
- A fork takes the copies with it. When only the conversation is cut back, the copies of the questions cut belong to
  the question before them, since the files still hold what those answers wrote. A session deleted takes its copies with
  it: they cannot be reached from then on, and their files go with the next daily cleaning once they are a day old.
- A full disk or a folder that cannot be written never stops the work: the copies are then in memory only.

A file is put back whole or not at all: a crash in the middle leaves it as it was or as it should be, and the rewind can
be asked again. If the copy of a file is damaged or gone, the file is left alone and named.
