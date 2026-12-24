# The plan as a file

The agent's working plan (the `plan` tool, and the plan it proposes in plan mode) is also kept as a file in the
project: `.code-arena/plans/NAME.md`. You can read it, edit it and commit it. The plan kept with the session stays the
source of truth; the file is its readable copy, written after each change, and what you change in it is applied to the
plan as your own change.

Setting: `plan.file` (default true). Off: no file is written and the folder is not made.

## The file

```text
---
title: Make the parser stream
goal: Parse a file without holding it whole.
review: proposed
session: 1f3a9c
updated: 2026-12-22T10:00:00Z
---

- [x] 1. Read the parser
  check: the entry points are known
- [/] 2. Write the stream reader
  check: cargo test -p parser
  files: src/stream.rs, src/lib.rs
  after: 1
  notes: keep the old reader until the tests pass
    a second line of notes is indented four spaces
- [ ] 3. Remove the old reader
  after: 2
```

- Front matter: `title`, `goal` (more lines indented by two spaces), `review`, `session`, `updated`.
- A step: `- [ ] 3. title`. The mark is `[ ]` to do, `[/]` doing, `[x]` done, `[!]` blocked. The number is
  optional when you add a step (it takes the next free one).
- Under a step, indented by two spaces: `check:` (what done means: a command, or words), `reproduce:` (a
  command that shows the fault the step mends), `files:` (separated by
  commas, always written with `/`), `after:` (the steps it waits for, by number) and `notes:`. `check:`,
  `reproduce:` and `notes:`
  may go on over more lines, indented by four spaces.
- What the file does not hold stays with the plan, by step number: a step's symbols, its impact, how its check went.
- How the command of `reproduce:` went is said with the step: `failed before, passes now`, `failed before, still fails`, or
  `never shown to fail`. "Before" is the first run that failed, and "now" the last run since the last change the
  agent's own tools made to code; a run that found no test shows nothing. Another command there starts it again. A version before 2.9 does not know the line
  and refuses a file that has it.
- Blank lines and lines starting with `#` between steps are left out when it is read.

The file's name is the plan's title in lowercase letters, digits and dashes. A session keeps its file for the whole
plan, also when the title changes. When another session of the folder has a plan of the same name, this one's name
has the session's in it.

## Editing

- Terminal chat: `/plan edit` writes the file if need be and says its path; no editor is started from the chat
  (it holds the terminal), so open the file yourself, then `/plan reload` reads it.
- IDE: the message `plan_open` answers `plan_open{file, path}` (the file below the folder with `/`, and its path on
  this system); the IDE opens it in its own editor and says `plan_reload` when it is saved, answered by
  `plan_reload{text | error}`.
- Approving a plan (`/plan approve`) reads the file first if it is not what was last written: what you changed is
  in the plan you approve. A file that cannot be read refuses the approval, naming the line.

## What a reload does

The plan is changed by what you wrote, as your change:

- steps are matched by number: a step the file lacks is removed (take it out of the `after:` of the steps that waited for it too), a step
  with a number the plan lacks, or with no number, is added, a renamed step is renamed; `check`, `reproduce`, `files`,
  `after` and `notes` are taken as written. A changed `check` starts again (how it went before is dropped).
- A step's status is taken from the file only where you changed it from what the file said when it was written.
  You can mark a step done or blocked by hand. One step is doing at a time: the one you began wins.
- The review stays as it is: a plan the agent proposed stays proposed until you approve it. The file's `review:` line
  is for reading.
- A file that cannot be read keeps the plan as it was and names the line (`line 12: after: names steps by number,
  not "soon"`). So does a plan that would break Arena's rules (a step that waits for one that is not there, steps
  that wait for one another in a circle, more than 200 steps).

After a reload the file is written again in order, so its formatting is the plan's.

When the plan changes while you have edited the file and not reloaded it, the plan's change is written over the file
and your version is kept beside it as `NAME.edited.md` (numbered copies: `NAME.edited.md`, `NAME.edited-2.md`, ...).

## What the model reads

The result of the `plan` tool for a plan proposed in plan mode says where it is kept: `Plan saved to
.code-arena/plans/NAME.md; the person may edit it (what they change is taken as theirs).` The Plan JSON of the
session has one optional field, `file`, with that path (with `/`, below the folder). Older sessions and plans have no
such field and work as they did.

A plan cleared or rejected leaves its file in place: it is yours to keep or delete. Nothing is written for an empty
plan.
