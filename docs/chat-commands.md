# Chat commands and rules worth knowing

`/help` in the terminal chat lists every command. This page says more about a few of them.

## `/compact [WORDS]`

Summarizes the older part of the conversation now, so the model's window has room again. Words after it say what the
summary should keep in mind: `/compact the port numbers and why we dropped the cache`. They are added to what every
summary is asked for (the goal, the decisions, what is done and what is left), and the plan, the files read and
changed and the skills in use are kept as always. It works in the terminal, the native window and the page.

A `PreCompact` hook is given `trigger` (`manual` or `auto`) and `custom_instructions` (those words, or empty).

## `/continue`

Goes on with a turn that was cut off because Code Arena ended during it (it was closed, killed, or the machine went
down). When such a session is opened again the chat says so, and nothing runs until you ask: `/continue` here, Continue
in the window and on the page (Not now sets the offer aside). The model is told which calls gave no result, so that it looks what they
did before it makes them again. A command or a skill of yours named `continue` is used in place of this one.

## `/queued`: while the agent works

A message sent while the agent works goes one of two ways, and you choose at each message:

- **Into this run**: the agent reads it at its next step and goes on with it. Until then it can be changed or removed.
- **Queued**: it is held until the work is over, then runs as a turn of its own. Several run in their order.

The setting `chat.whileWorking` says which of the two Enter does: `steer` (into this run, the default) or `queue`. The
other is Ctrl+Enter in the window, on the page and in VS Code (Cmd+Enter on macOS), where both also have a button, and
Ctrl+O in the terminal's chat. A command (`/name`) sent into the run waits for the answer to end, as before.

**The work is over** when the answer has ended; under a goal, when the goal is met or paused; with a plan proposed, once
you answered it. Commands in the background do not delay the queue. After Stop, or an answer that failed, the queue is
**held**: nothing starts by itself until you continue it.

The queue is the session's: the window, the page, VS Code and the terminal show the same one, and it is there after a
restart, held. The list over the box moves, changes and removes a message, sends one into the run that is going on, holds
the queue, continues it and clears it. The same by typing, while the agent works too:

| Command | What it does |
|---|---|
| `/queued` | the messages with their numbers, and how the queue stands |
| `/queued hold`, `/queued send` (or `continue`) | hold the queue; go on with it |
| `/queued now N` | send message N into the run, or with nothing running run it next |
| `/queued up N`, `down N`, `drop N` | move or remove one |
| `/queued edit N WORDS` | change one |
| `/queued discard` (or `clear`) | drop them all |

- A queued message runs with the mode, the model and the project in force **when its turn begins**, not those of the
  moment it was written: what you chose last holds. So a message queued in Yolo asks again once you are back in Ask.
- Its quote, pieces of files and attachments stay with it. The lines of a file named in it are read when its turn begins.
- After a restart a message's pictures and other attached files are gone, and its row says so. The queue is held before
  such a message rather than run it without them: run that one now to send it as it is, or remove it and send it again.
- At most 100 messages wait, 2 MB in all; one more is refused, and its words stay in the box.
- `/clear` begins a new session; the queue stays with the one it was made in. A queued `/clear` takes the messages after
  it along.

## `/trust [yes | parent | no]`

Shows whether this folder is trusted, and by which answer. In a trusted folder its installed language servers and the
project's own tools start by themselves; `yes` trusts this folder, `parent` the folder it is in with all in it, `no`
takes trust back and stops what runs. In a shell `code-arena trust` does the same ([trust.md](trust.md)). A command or a
skill of yours named `trust` is used in place of this one.

## `/review [security] [BASE]`

A sub-agent that only reads looks through the changes not committed yet, or through this branch over `BASE`
(`/review main`), and a second one tries to refute what it found. Their steps are shown while they work; then the
findings, the worst first, each with its `path:line` and why it is a problem. It is the reviewer of the native
window's Review view. Nothing is changed: the findings go with your next message, so you can write "fix 1 and 3". Ctrl+C
stops it, and the chat goes on.

In the window's chat and in the page `/review WORDS` is a message to the agent itself: it looks through the changes not
committed yet, with an eye to WORDS, and answers in the chat.

### `/review security`

The same two passes, looking for security faults alone: those that the changes bring in or lay open. `/review security
main` does it for this branch over `main`. Each finding says how it could be used and by whom, and how sure the reviewer
is of it (high, medium or low).

It is a review and **not a scan**: a language model reads the changes and the code around them. It asks no list of known
faults, looks at no dependency's version, runs nothing, and does not go through the code the changes leave alone. It can
miss a fault, and be wrong about one. That it found nothing does not say that the changes are safe.

- A branch that is called `security` is reviewed over with `/review refs/heads/security`.
- In the window's chat and in the page `/review security WORDS` asks the agent itself for the same, as `/review WORDS`
  does. The window's Review view has it under **Look for**.
- From a script or a pipeline: [`code-arena review --security`](review-requests.md#security-faults-alone).

### Which model reads

The model that reads is the session's, or the one the `review` kind of `agent.routes` names
(`/route review model=NAME`). The Review view of the native window can pick another for its reviews ("Read by").

A pull or merge request is reviewed the same way with `code-arena review --pr N`: see
[review-requests.md](review-requests.md).

### A review after each turn

Two settings, both off until you turn them on in your own `settings.json`:

| Setting | What it does |
|---|---|
| `review.afterTurn` | When a turn's tools changed files, the same reviewer reads what the turn changed, and what it finds is shown to you |
| `review.handBack` | With the first only: the findings also go back to the agent, which fixes what holds. Once a turn; what it changes then is not reviewed again |

- It is part of the turn: a notice says when it begins and which model reads, and Stop (or Ctrl+C) ends it. The turn's
  work and answer are kept.
- Its tokens and requests are the turn's. They count toward `--max-turns` and a goal's budget, and the review ends when
  one is reached. Two passes over a large change can cost more than the change did. What the agent does for findings
  handed back counts too: a limit reached there ends the run as that limit does.
- A review that fails, or takes longer than 20 minutes, is said and changes nothing: the turn ends as it would have. So
  it does when the agent cannot answer findings handed back (its model away, a call cut off).
- An answer that ends with a question to you is yours to answer: the findings are shown, and not handed back.
- It does not run in plan mode, in a sub-agent, for a turn that ended with work left, or when you have already sent the
  next message.
- It reads what the file tools wrote in the turn. A file changed only by a shell command is not in it, nor is one
  outside the working folder, one that holds secrets, a link to either, or Code Arena's own `.code-arena` folder. With an app as the
  chat's source it does not run: `/review` does.
- It also runs in an editor connected through [`code-arena acp`](acp.md), where the findings are among the thinking.
- A `-p` run follows the settings too, as does each turn of a `--goal` run. The findings go to standard error (to
  `notice` lines with `--output stream-json`), so standard output has the agent's answer alone. With `--max-seconds` the
  review ends 5 seconds before the limit, so that the finished work is not lost.

## `/pr [BASE] [draft|ready]`

Sends this branch and opens a pull request (a merge request) for it through your own `gh` or `glab`, after it showed
you what goes where and you said yes: see [pull-requests.md](pull-requests.md).

`/pr watch [N]` follows the checks of the branch's open pull request: what fails is given to the agent, `N` times at most
(3), and you are asked before each fix is pushed. `/pr stop` ends it. See
[Watching its checks](pull-requests.md#watching-its-checks).

## `/best`, `/upgrade` and `/test-strength`

Each works in a git worktree, in the terminal's chat only, and has a page: several tries at one task
([best.md](best.md)), upgrading dependencies ([upgrades.md](upgrades.md)), and whether the tests notice the change
([test-strength.md](test-strength.md)).

## `/resolve [PATH]`

With a merge, a rebase, a cherry-pick or a revert stopped by conflicts (or a stash that did not apply cleanly), the agent
is given the files in conflict: all of them, or those of one file or folder. It reads what both sides changed, edits the
files so that both hold, and runs the tests that cover them.

- **You finish it.** The agent does not stage, commit, continue or abort. While its turn runs, the git commands that do
  are refused in every mode, also where a rule of yours allows them, and `git.autoCommit` leaves the turn alone. The
  command is read by its words: a script that calls git itself is not seen, so the end of the turn also says when a file
  was staged or the branch moved. The question asked again is held in the same way.
- **What stays yours** is named before the turn: a binary file, one deleted on a side, a link, a submodule, one over 2 MB
  or outside the folder the agent works in, and one with no conflict marked in it.
- **After the turn** each file is read again. One with a marker line left is said, with the line. That none is left does
  not say the result is right: read it before you stage it.
- In plan mode it changes nothing and says so. It does not run with `-p` or in an editor connected through
  [`code-arena acp`](acp.md). A command or a skill of your own named `resolve` goes before it.

In the native window **Resolve with Agent** does the same: on Merge Changes in Source Control (all, a folder or a file),
above each conflict in the editor, in the merge editor and in the palette. A file with changes that are not saved is to be
saved first. In the page and in VS Code, type `/resolve` in the chat.

## `/export [FILE]` and `code-arena export`

Writes the session to read or to share. In the chat, `/export` makes a Markdown file named after the session in the
working folder, and `/export talk.html` an HTML page. From the command line:

```
code-arena export --markdown                          # the folder's last session, to the screen
code-arena export --html --session ID --out talk.html
```

Your messages and the answers are whole. Each tool call is one line, with its result folded under it, or cut where it
is long; a compaction's summary is marked as one. The page is one file with no script and nothing loaded from
elsewhere. A file that is there already is not written over without `--force` (in the chat, give another name).

**A session may hold secrets**: a key a command printed, a file the model read. Look through the file before you share
it. `--trajectory` is another format, for tools: see [benchmarks](benchmarks.md). Where a session's time went is
`code-arena trace`: see [sessions](sessions.md).

## `/share`

For a session kept with a chat in Arena (signed in, `arena.syncChats` on). `/share` says what the chat holds and warns
that any of it may be a secret; `/share yes` after that sends Arena the messages it lacks, prints the chat's address and
opens it in your browser. The chat is shared there, with the page's Share button: nothing is shared from here. A session
kept on this machine only is pointed to `/export`.

## Rules by path

Markdown files in `.code-arena/rules/`, folders in it included, are rules of the project. Your own go in `rules/` in
the config folder, beside your `ARENA.md`.

```
---
paths:
  - src/api/**/*.ts
  - "*.sql"
---
Every handler checks the token before it reads the body.
```

- With `paths`, the model reads the rule once it has read or changed a file that matches, right after that call's
  result, and not again while the conversation still holds it. After a compaction, or in a new session, the next match
  brings it back.
- Without `paths`, it is always read, as `ARENA.md` is.
- A pattern matches the path below the project's root, with `/` on every system: `*` within a name, `**` across folders,
  `{a,b}` for either. One with no `/` matches a name in any folder, and one that ends in `/` all that is in the folder.
- All rules together take a share of the model's window, as the instruction files do; a rule that does not fit is cut,
  and the model is told where to read it.
- A link that leads out of the project is not followed.

A file is brought in by the tools that name one: `read_file`, `write_file`, `edit_file` and the like, and by an `@` in
your message that sends it (`@src/api/a.ts`, `@sym:handler`): its rules go with the message. A search or a
command that touches a file does not bring its rules in, nor does a turn a provider's app runs.

`/context` lists the rules and which of them the model has read; `code-arena doctor` lists them too, with what is wrong
in one and which match no file.

## What it costs: `/cost` and a goal's `--cost`

`/cost` says what the session's requests cost by the prices you wrote in `models.prices`, and `/goal TEXT --cost N` ends
a goal once that much was spent on it. Both, and `--max-cost` for `-p`, are told in [costs.md](costs.md).
