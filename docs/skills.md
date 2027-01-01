# Skills

A skill is a way of doing a task, written down in a folder: `skills/NAME/SKILL.md` with front matter and
instructions, and any files beside it (scripts, notes, templates). The model loads one with the `skill` tool when a
task matches it; the person starts one with `/NAME words`.

## Where skills are read from, and which wins

A skill is found by its `name:` (the folder's name when there is none). When several have the same name, the first
of these wins, and the others are skipped:

1. the project: `.code-arena/skills`, `.arena/skills`, and the folders of other tools named in `compat.agents`;
2. yours: the config folder, `~/.code-arena`, and the home folders of the tools `compat.agents` names;
3. extensions and plugins that bring skills (one from a [catalogue](catalogue.md) is a plugin);
4. Arena's skills, as Arena last gave them;
5. the skills that come with Code Arena (`skills.builtIn` turns them off).

A command (`commands/NAME.md`) of the same name wins over a skill for `/NAME`. Files are read again at each message,
so a skill added or changed works from the next one. A file over 200 kB is not read.

## The file

```
---
name: ship
description: How this project cuts a release.
when_to_use: When asked to tag, publish or ship a version.
argument-hint: [version]
parameters:
  - { name: version, description: "the tag to cut", required: false, default: "the next patch version" }
---
Cut the release {{version}}. The script is ${SKILL_DIR}/tag.sh ...
```

All keys but `description` are optional; a skill with none of the new keys reads and renders as it always did.

| Key | Meaning |
| --- | --- |
| `name` | The skill's name: lowercase letters, digits, `-` and `_` (a name that is shared must be so). |
| `description` | What it is for. The model reads it in every request: keep it under 400 characters. |
| `when_to_use` | When to use it. Follows the description on the skill's line of the note (the line is cut at 1,000 characters). |
| `argument-hint` | What the words after the name are, for a menu to show (`[version]`). |
| `disable-model-invocation` | `true`: the model does not see it in the note and the `skill` tool refuses it. The person's `/name` works. |
| `user-invocable` | `false`: left out of the slash menu. |
| `parameters` | Named values the body fills (below). |
| `title`, `learned`, `updated`, `sessions`, `metadata` | Kept as they are; written by Code Arena or other tools. |
| `context` | `inline` (as when there is none): the instructions are read in the session. `fork`: they run in a sub-agent (below). |
| `agent`, `model`, `allowed-tools` | How a forked skill's sub-agent runs. They do nothing without `context: fork`. |

`paths` is read and kept, with no effect yet. `code-arena doctor` says so for a skill that has it, says when a key
needs `context: fork`, and names any key that is not one a skill has.

## A skill that runs in a sub-agent: `context: fork`

```
---
name: audit
description: Looks for unchecked input in the handlers.
context: fork
agent: explore
allowed-tools: [read_file, grep, run_shell(git log*)]
---
```

The filled instructions are the task of a sub-agent, which works in a context of its own. Only its report comes back:
the instructions and all it read stay out of the session, so nothing of them is carried past a compaction either.

- `agent`: the sub-agent to use, of `agents/NAME.md` or the built-in `explore`; without it, a general one.
- `model`: its model. It wins over the sub-agent's own; `inherit`, or no key, leaves that one or the session's.
  When it is away or not there, or its window is too small for the task, the session's model does the work, and this is
  said.
- `allowed-tools`: what it may use of the tools the sub-agent has, by Code Arena's names. It takes tools away and
  never gives one. With a pattern, `run_shell(git log*)`, any other command is refused before you are asked. It gives
  no permission: the mode and your rules ask as they do for any sub-agent. When none of the names is a tool the
  sub-agent has, the skill does not run, and says so. A path with `..` in it matches no pattern.
- It is the same whether the model loads the skill or you type `/NAME words`. For yours, the turn begins with the
  sub-agent, before the model is asked anything. It is given what your message sent: the files, symbols and pages you
  named with `@`, and the pictures.
- Inside a sub-agent a forked skill is followed inline: a sub-agent starts none of its own. So it is where the `task`
  or the `skill` tool is turned off, refused by a rule or set to ask, and in a turn a provider's app runs; `agent`,
  `model` and `allowed-tools` do not hold there.

## Filling the body

What is written after the name (`/ship v2.3`, or `args` of the `skill` tool) fills the body:

- `{{name}}` for a declared parameter. With **one** parameter it takes all the words. With **several**, only
  `name=value` fills one (`version=v2.3 target="the docs site"`). A parameter nothing filled takes its `default:`,
  else the words `(not given: infer it or ask)`. A `{{...}}` that is not a declared parameter (such as a CI file's
  `${{ secrets.TOKEN }}`) is left as written.
- `$ARGUMENTS[N]`: the Nth word, counted from 0. `$ARGUMENTS`: all of the words. `$1` to `$9`: the words, from 1.
- `${SKILL_DIR}`: the skill's folder, with `/` in it on every system.
- Words that nothing took (the body has no placeholder for them, or several parameters were given as free words) are
  added after the body, as they always were.

A parameter is a map with `name` (letters, digits, `_`, `-`), and the optional `description`, `required` and
`default`. It may be written inline as above, as a block (`- name: version` with its keys indented under it), or as
a list of names (`parameters: [version, target]`).

## Built-in skills for a change over many files

`codemod` is for one edit that repeats (`/codemod CHANGE`): it uses `ast-grep` where that is installed, else a script
over the file tools, tries the edit on two files and shows their diff, runs the rest, and ends with the files changed, the
files skipped, the matches left and what the tests said. `refactor` points to it. `performance-investigation` uses the
[`profile`](profile.md) tool.

## Commits: `when-to-commit` and `commit-message`

With `git.autoCommit` on (it is off by default), and on `/commit`, the commit step gives the model the `skill` tool and
tells it to load two built-in skills first: `when-to-commit` (commit at a finished, working, self-contained point; split
a big change into logical commits; no half-done edits, secrets or build output) and `commit-message` (a Conventional-style
subject in the imperative, a body of what and why, the change itself and never the prompt, no trailer). The model chooses
to load them; Code Arena does not match words. A skill of the same name in the project (`.code-arena/skills/commit-message/`)
or yours wins over the built-in one, so a team can set its own commit style.

What holds whatever the model does: a subject over 72 characters, a past or continuous verb first ("added", "adding"),
a message that is or holds your words, and any `Co-Authored-By`, `Signed-off-by` or "Generated with" line are refused and
asked again; secrets (`.env`, keys, credentials) and build output (`target/`, `node_modules/`, `dist/`…) are left out; one
commit that mixes areas (two crates, or a crate and a web app) is split by area, docs and tests going with the first;
and nothing is committed while the turn's last check failed. Trailers are added only with `git.commitTrailer`.
## Compacting skills

`code-arena skill compact` (and `skill merge`, which only merges) makes your skills and the project's smaller. It is a
**preview unless you say `--apply`**; Arena's skills, a plugin's and the built-in ones are not read.

```
code-arena skill compact                  # the plan
code-arena skill compact --apply          # makes it, after a backup
code-arena skill compact --drop-unused 90 # also drops skills not used for 90 days (skills-usage.json)
code-arena skill undo skills-1798761600   # puts every folder back, byte for byte
```

| Change | What it is |
|---|---|
| `merge` | Skills that overlap (name, description and body alike, `--near`, default 0.55). The one used most (by `skills-usage.json`) stays; what the others say that it does not is added under `## From NAME`; a `metadata: merged_from=...` line says where it came from. Never merged: a skill with files beside its SKILL.md, a different `context`, `agent`, `model` or `allowed-tools`, or one with a parameter the stayer lacks. |
| `drop` | A skill that is the same as another but for its name; with `--drop-unused DAYS`, a skill the usage file says was last used longer ago than that. |
| `summarise` | A body with repeated paragraphs, blank runs or trailing spaces is trimmed (no model). A body over 6,000 characters is listed for a model to shorten with `--summarise`; the summary is refused when it is not shorter or lacks a `{{parameter}}`, `${SKILL_DIR}` or `$ARGUMENTS` the body had. |

Usage is of a whole skill, so it picks what stays and what is unused; it does not say which part of a skill is used, so
bodies are trimmed of repetition, not of rarely used sections. **The front matter is never trimmed:** `apply` checks
that every line of the old front matter (parameters included) is still in the new file, and skips a change that would
lose one. Backups are in `<data>/tidy-backups/ID/`, whole skill folders, and `skill undo ID` puts them back.

`--server` asks Arena to do the same for its own skills (`POST /api/code-arena/skills/compact/preview|apply|undo`); an
Arena without the routes is told plainly (exit 3, nothing changed).

## What the model sees

The note in the system prompt has a line `- name: description when_to_use` for each skill of the project's, yours,
Arena's and the plugins', and one line of names for the built-in skills. It is held to `skills.listChars`
characters; at its default it is the lower of 8,000 and 4% of the model's window, and never under 1,500 (about
2,300 in a 16,384-token window, 8,000 from a 200,000-token one). When it is too long, lines go out in this order:
Arena's, then the plugins' and extensions', then yours, the project's last; the built-in names stay. A last line says
how many went (`+3 more: skill{query}`). Skills with `disable-model-invocation` are in none of it.

### The `skill` tool

- `skill{name}`: the instructions, filled. With `args`, the words that fill them. When the skill has files beside it,
  the answer ends with its base directory and up to 10 of its files (two folders deep, sorted); `file` reads one of
  them by its path in the skill's folder (a path with `..` is refused).
- `skill{query}`: the five skills (built-in ones too) that best fit the words, as `name: description`, ranked by the
  stems they share with a skill's name (first), description and `when_to_use`; a word that few skills hold counts for
  more, and a tie goes to a skill that is not built in. It compares words, not meanings: a skill is found by the words
  its description uses. For when the note does not show one.

## What is kept of a session's skills

- The skills loaded in a session (by the model or by `/name`, in order, each once, the last load counted) are kept in
  a record the session shares with the model's tool and the person's commands. `skills_in_use_note(max_chars)` turns
  it into the text that keeps their instructions through a compaction or a fresh start: the newest ones, each cut to
  a quarter of `max_chars`, the oldest left out first. The turn puts it after the plan in the summary note each time
  it compacts or starts afresh, so a skill loaded earlier is still followed after its messages were summarized away.
  `max_chars` is a twentieth of the window in characters, between 600 and 25,000 (a small window keeps the plan first).
  A skill that runs in a sub-agent (`context: fork`) is not kept: its instructions never were in the session. The
  test `a_loaded_skills_instructions_survive_a_compaction_in_the_next_request` (`crates/ca-agent/tests/m1_context.rs`)
  compacts a session after a skill was loaded and reads the note in the history the next request is made from.
- `skills-usage.json` in the data folder keeps `{name: {count, last}}`. `code-arena doctor` lists the skills it knows
  were last used more than 60 days ago. A skill not in the file is not listed. The file is written whole (a new file
  moved over the old), and counts are kept by each session on its own, so sessions that run at the same moment may
  lose a count.

## Turning skills off, for a project or for all

The model chooses a skill itself: it reads the note of names and descriptions and loads the one a task needs with the
`skill` tool. You choose which skills it may choose from. A line in `skills-off.txt` turns a skill off: in the project's
`.code-arena/skills-off.txt` for that project, in your settings folder for every project. One name a line; `#` starts a
comment.

    code-arena skill off ship             # this project
    code-arena skill off debug --user     # every project (a built-in skill too)
    code-arena skill on ship
    code-arena skill list

An off skill is not in the model's note, the `skill` tool does not find it (by name or by query) and `/name` does not
run it. The skill's files stay where they are. It is read again at each message.

### The switch in the IDE and the window

The Skills view lists every skill, those that are off too (marked *off*), with a switch on each row: a checkbox in the
browser and the editor, **Turn Off** / **Turn On** on the row's buttons in the window. It writes the same files as
`skill off` and `skill on`: turning a skill off writes `.code-arena/skills-off.txt` of the project (as `skill off NAME`
does, so one project's choice does not take a skill from the others); turning on takes the name out of every file that has
it, the settings folder's too (`skill off NAME --user` is the terminal's way to turn one off for every project). The driver's messages (`ide_skills.rs`): `skills` gives each skill `off`, `off_project`
and `off_yours`; `skill_off{name, scope: project | yours, off}` answers `skill_off{…, changed}` or `{…, error}`.

The skills' note in the system prompt is made when the session begins and is not rewritten mid-session (its text is
what the provider's cache holds), so a skill switched off in a session that runs is still named in the model's note;
the `skill` tool and `/name` refuse it from the next message, and a session begun after the switch does not name it.

## Setting

`skills.listChars`: whole number, `0` (the default) is automatic as above.
