# The backlog

The plan (`docs/plan.md`) holds the verified steps of the job at hand. The backlog is the longer list: what is left to
do, who is at it, and what waits for what. It is kept in a file of the project, so it is there after a restart, a
resumed session finds it, and the sub-agents of a session work on the same list.

## The tool

`backlog` is one tool with an `op`:

| op | arguments | what it does |
| --- | --- | --- |
| `add` | `tasks: [{subject, description?, blockedBy?: [id], owner?, activeForm?}]` | adds up to 50 tasks; their ids are said back |
| `update` | `id`, then any of `status` (`pending`, `in_progress`, `completed`), `owner`, `blockedBy`, `subject`, `description`, `notes` | changes one task |
| `list` | `status?`, `owner?` | the tasks, in progress first, as many as fit the window's share; the rest are counted |
| `get` | `id` | one task whole, with what it waits for |
| `remove` | `id` | takes a task out, and out of what waited for it |

The tool only reads and writes its own list file, so it works in plan mode and never asks. It changes a list the
session shares, so the crews that may only read (the explorer, the checker and a review's sub-agent) are not given it.

### The rules

- At most one task is `in_progress` for each owner (a task with no owner counts as one owner). A second is refused,
  naming the first.
- A task whose `blockedBy` has a task not yet completed cannot be completed. A task that is no more (removed, or
  dropped as old) is not waited for.
- A task cannot wait for itself, or for a task that already waits for it, however far round.
- An id is never given twice, not even after its task is removed.
- A call that is refused changes nothing.
- A list holds at most 500 tasks; text fields are cut (subject 200 characters, description and notes 1,000).
- Tasks completed more than 7 days ago are dropped when the list is read (the file is rewritten at the next change).

## Where it is kept

`<project>/.code-arena/backlog/<list>.json`:

```json
{"version": 1, "next_id": 3, "tasks": [
  {"id": 1, "subject": "...", "status": "pending", "owner": "ann", "blockedBy": [2],
   "description": "...", "activeForm": "...", "notes": "...", "created": 1766400000, "updated": 1766400000}
]}
```

Times are seconds since 1970. A file that is not a list, or is of a version above 1, is refused and left as it is. The
file is made by the first change.

Writes take `<list>.lock` (made with `create_new`; its words are the writer's token and the time), read the list
again, change it, write it to a temporary file and rename that over the list, so two writers (two sessions, a
session and its sub-agents) lose nothing. A lock older than 10 seconds belongs to a writer that died: it is moved
aside and taken over. The time and the wait between tries are given to the code, so the tests use neither the clock
nor sleeps.

### Which list

1. the setting `backlog.list` (or the environment variable `CODE_ARENA_BACKLOG`, which the setting's own rule puts
   before the settings file);
2. else the session's: `s-<session id>`, found again when the session is resumed.

A name becomes a file name: letters, digits, `-`, `_` and `.` are kept, anything else is a `-`. Several sessions that
name the same list share it.

## Settings

| key | default | |
| --- | --- | --- |
| `backlog.enabled` | `true` | `false`: the tool is not offered, nothing is reminded of |
| `backlog.list` | empty | the list's name (above); also `CODE_ARENA_BACKLOG` |

## What the model is told

- One line in the system prompt, where it has the tool: the plan is the verified steps of the current job and the
  backlog is the longer list shared with sub-agents; when both are open, use the plan for the current step.
- Every third step with tool results, while tasks are open and the plan is empty, a note
  `(Code Arena: your backlog, 1 of 5 done; open: ...)` names the open tasks (six the first time in a turn, then the
  next one). A call of the tool restarts the count. The plan's reminder is as it was; a sub-agent is not reminded.
- `ca_tools::backlog::backlog_note(root, list, max_chars)` gives the notes a fresh start and the one after a
  compaction can carry: the open tasks, in progress first, cut to fit `max_chars`. It only reads.
- Sizes follow the window: a result holds at most half of the result budget (between 1,500 and 8,000 characters).

## The board

In the browser and in the editor extension, `/backlog` opens the backlog as a board; so does **Backlog** in the **More**
menu at the bottom. It has three columns, To do, Doing and Done, and a card for each task with its owner and what it
waits for.

- Move a card by dragging it, by the menu on the card, or with Alt and the left or right arrow key on its title.
- A new task is typed in the line at the top. A click on a card's title opens it: its description and notes, the form that
  changes it, and Remove, which asks once more.
- What you change goes by the same rules as the agent's changes (above). A move the rules refuse, such as a second task of
  one owner in Doing, is said and changes nothing. What you typed in the form or in the new line stays, to be sent again.
- A task the agent changed after you saw it is left as it is, you are told, and the board shows how it stands. Times
  are kept in whole seconds, so two changes of one task within the same second are not told apart.
- You can change the board while the agent works. It is read again after each call of the tool and at the turn's end.
- Where the project has more than one list, a menu picks which is shown: the 50 changed last. The session goes on using
  its own.
- The board shows 200 tasks, the open ones first, and says how many more there are. In a very long list the long
  descriptions of the last ones are left out.
- Tasks in Done leave the list 7 days after they were last changed.

The native window has no board: `/backlog` there, as in the terminal chat, shows the list as text and where it is kept.
A command or a skill of yours named `backlog` goes before the browser's and the editor's.

The messages behind it are in the [editor protocol](editor-protocol.md).
