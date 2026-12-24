# Several tries at one task: `/best`

`/best N TASK` in the terminal's chat, or `code-arena best N "TASK"`, has the same task done two to four times, each
time from the same start in a git worktree of its own ([worktrees.md](worktrees.md)). You then see what each try came to,
and pick the one that goes into your folder, or none. Only you start it: the model is not told of it and cannot.

```
/best 3 make the parser accept trailing commas
code-arena best 3 "make the parser accept trailing commas" --all
code-arena best 2 "fix the failing test" --take-best --max-cost 1.50
```

**It may take N times the tokens and the time of doing the task once**, and says so before it starts. Whether several
tries give better work than one has not been measured here.

## What happens

1. The tries are made one after another, not at once. None knows of the others.
2. After each, the project's check runs in its worktree: your `verify.command`, or else the test command that Code Arena
   finds for the project, under your permission rules and in the sandbox like any other command. Files the check itself
   makes are not part of the try.
3. It stops at the first try that passes. With `--all`, all of them are made.
4. They are put in order: those that passed the check before those that did not; among equals, the one in which the
   reviewer found less; then the smaller change.
5. You see a table with, for each try, the check, the files and lines changed, tokens, time and, where your prices are
   known ([costs.md](costs.md)), the cost. Below it is what each try says of itself, and the end of a check that failed.
   While you decide, every try's worktree is there to be looked at.
6. You name a number, or `none`. The try goes into the folder whole or not at all, and all worktrees are removed.
   `/rewind` takes it back. Nothing is committed.

A project with no check that is known, or whose check may not run, is told so: then only the review and the size of the
change put the tries in order.

If you changed one of the same files while the tries ran, nothing is written. You are told which file, and the try stays
in its worktree, whose folder is named.

## Words and flags

| | |
|---|---|
| `N` | How many tries, 2 to 4 |
| `--all` | Make all of them, though one has passed |
| `--take-best` | Do not ask: put the first in the order into the folder, unless it failed the check or changed nothing |
| `--max-cost N` | End when all tries and their reviews together have cost this much, by your prices. What was finished by then can still be picked |

In the chat the flags stand before the task: `/best --all 3 TASK`.

## When nobody can answer

`code-arena -p "/best 3 TASK"`, and `code-arena best` with no terminal, print the table and put nothing into the folder,
unless `--take-best` is given. A command that would ask is not run there, as everywhere under `-p`; one a try needs has to
be allowed by your rules or the mode. `--only-tools`, `--max-cost`, `--max-seconds` and `--output` hold for all the tries
together. An option for a single run of the model (`--max-turns`, `--goal`, `--keep-going`, `--allow-once`, `--plan`,
`--resume`, `--continue`) is refused before anything starts. The same goes for `/upgrade` and `/test-strength`.

The exit code is 0 when a try passed (or, with no check, when tries were made), 1 when none did or the one picked could
not be put into the folder, 4 when a limit in money or time ended it with none that passed.

Ctrl+C stops the try that is at work and throws all of them away; the folder stays as it was.

## What it does not do

- It needs a git repository with a commit, for the reasons in [worktrees.md](worktrees.md#when-there-is-none). Without a
  worktree it does not start.
- What git ignores is not in a worktree: a check that needs a `.env` or a build made before fails there for every try.
  Installed `node_modules` of the project are lent to the check as they are.
- A Python package installed from this folder (`pip install -e .`) is imported from the folder, not from a try's worktree:
  the check then says nothing of the try.
- In plan mode nothing can be tried, and it says so.
- In the window's chat, the page and an editor (`code-arena acp`) the command answers with where to run it.
- A model that is a provider's own app has its own tools and cannot be used for it: it is refused before a worktree is
  made. The same holds for `/upgrade`.
