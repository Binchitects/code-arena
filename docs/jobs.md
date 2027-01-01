# Jobs

A **job** is the work of one goal, kept as a file so that it can be listed, read, cancelled and taken up again, in the
terminal, in a `-p` run and in the IDE. It ties what Code Arena already had in pieces: the goal's words, the plan's
checklist, the skills in use and the session that works on it.

A job is `.code-arena/jobs/ID.json`:

```json
{
  "version": 1,
  "id": "j-3k9x2m1ab",
  "goal": "Make the parser stream",
  "status": "running",
  "plan": ".code-arena/plans/stream-the-parser.md",
  "skills": ["debug", "tagger"],
  "createdAt": "2027-01-01T10:00:00Z",
  "updatedAt": "2027-01-01T10:42:07Z",
  "session": "20270101-104200-ab12cd",
  "note": "the run ended: max_turns"
}
```

- `status` is `planned`, `running`, `blocked`, `done`, `failed` or `cancelled`.
- `version` is the file's format (1). A file of a newer format is not read, and nothing is written over it.
- The file is written whole beside itself and moved into place, so a reader never meets half of it.
- `id`: letters, digits, `-`, `_` and `.`, up to 64, not starting with a dot. One made by Code Arena is `j-` and nine
  letters and digits; one a program gives (below) is made fit: any other character becomes `-`.

## The steps are the plan's

A job has **no steps of its own**. `plan` names the plan's file (see [the plan as a file](plans.md)) and the job's
checklist *is* that file's steps: the model keeps them with the `plan` tool, you edit them in the file or in the Jobs
view, and both read the same list. Nothing is copied, so nothing can drift. A step is `todo`, `doing`, `blocked` or
`done`, as the plan says it.

What a job's status is follows the steps while it is not over: a planned job with a session begins running; a running
one is **done** when every step is, and **blocked** when a step is blocked and none is doing; a blocked one runs again
when no step is blocked. A job that is done, failed or cancelled stays so until it is resumed.

## In the terminal

```
code-arena job list [--json]      # the jobs of the folder, the last changed first
code-arena job show ID [--json]   # goal, status, session, plan, skills and the steps as the plan's file has them now
code-arena job new GOAL…          # a job that is planned
code-arena job resume ID          # a session with the goal, the steps left and the skills in use
code-arena job cancel ID [WHY…]   # ends it as cancelled (a job that is over is refused)
```

The jobs are those of the nearest folder above the current one (or `-C`) that has `.code-arena/jobs`, else the current one.

**Resume** makes the job `running`, carries its plan on in the new session (the plan file is read: every step and its
status), loads its skills again as `/name` would (their instructions are in the session and in the record a compaction
keeps, see [skills](skills.md#what-is-kept-of-a-sessions-skills); a skill that runs in a sub-agent is named to the model
instead), and begins with a message of the goal, the steps with their marks and the skills named. With a terminal it is
the chat's first message; without one it runs as `-p`. It is refused for a job whose steps are all done.

A session attached to a job follows it: each change of the plan, and each `job show`, says the plan's file, the session
and the skills loaded to the job's file. The chat draws the job's line above its prompt after each turn:

```
job j-3k9x2m1ab: Make the parser stream · running · 2/5
```

### A `-p` run records a job

`-p` with `--job-file F` where `F` has an `id` (see [headless runs](headless.md)) makes the job `.code-arena/jobs/ID.json`
from the run's prompt (or takes up the job of that id, with its plan), and follows it. When the run ends its status is
set from how: `completed` with every step done (or no steps) is **done**; `completed` with steps left, a limit
(`max_turns`, `max_tokens`, `max_cost`, `max_seconds`), `needs_decision`, `blocked`, `unfinished` or a stop by signal is
**blocked** (it can be resumed), with the reason in `note`; `error` and `unsaved` are **failed**.

## In the IDE and the window

The driver's messages (`ide_job_board.rs`); a reply says again the `id` of its request. A job in them is the file's keys
with `steps: [{number, title, status}]` and `line`.

| Message | Answer |
|---|---|
| `job_list` | `job_list{jobs}` |
| `job_get{id}` | `job_get{id, job}` or `{id, error}` |
| `job_new{goal}` | `job_new{job}` or `{error}` |
| `job_step{id, number, title?, status?}` | `job_step{id, number, job}` or `{…, error}`: the edit is written into the plan's file |
| `job_cancel{id, why?}` | `job_cancel{id, job}` or `{id, error}` |
| `job_attach{id}` (between turns) | this session works on the job; its plan is carried on |
| `job_resume{id}` (between turns) | the same, and the goal, steps left and skills are the next turn |

`tasks{job}` is the job this session works on, or null. A session that has a plan of its own takes no job whose plan is
another (start a new session). Cancel ends the job's record; it does not stop a turn that runs (Stop does).

The browser's and the editor's **Jobs** view (the "…" menu of the panel) lists the jobs with a status for each step and
its words in a text box: a change is sent on Enter or when the box loses the focus, and is kept in the plan's file.
The window has the **job bar** over the input (goal, status, how many steps are done; a click opens the steps; a mark
cycles a step's status and its pencil changes its words; Cancel this job) and the commands *Jobs: Resume a Job…* and
*Jobs: New Job…*.

What you change in a step reaches the model at its next `plan` call: the tool reads the file again when it changed
since it was written, and says so in its answer; a version of the file that cannot be read is kept beside it as
`NAME.edited.md`.

## What is not here

- A job is not started by a goal's own limits (`/goal --steps`, `--until-met`): goals go on as they did, and a job keeps
  the goal's words. Carrying a goal's budget and check in a job is not done.
- Jobs are kept in the folder: they go with the repository if you commit `.code-arena/jobs`. Nothing is sent anywhere.
