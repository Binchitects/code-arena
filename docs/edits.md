# How a file is edited

The agent changes part of a file with `edit_file`. The tool has two forms. In the **text** form the model writes the old
text again and the new text in its place. In the **lines** form it names line numbers of the text it read. Which one a
model is given is a setting; the text form is the default for every model.

No gain of the lines form has been measured on our models yet. `scripts/quality/edit_bench.py` compares the two, and
[scripts/quality/README.md](../scripts/quality/README.md) says when a model may be given lines by default.

## The setting

| Setting | |
|---|---|
| `tools.editFormat` | `text`, `lines` or `auto` (the default). `auto` looks the model up in a list inside Code Arena, which is empty, so it means text |
| `tools.editFormatByModel` | The format for some models: `{"qwen3-coder": "lines"}`. The key is a part of the model's id, in any case. Where several fit, the longest counts. It goes before `tools.editFormat` |

Both are your own settings: a project's file cannot set them. The format is chosen when a session starts and again when
its model changes, at no other time, since the tools stand at the start of every request and a change there makes the
engine read everything again.

## By text

```json
{"path": "src/a.rs", "old_string": "    let n = 1;\n", "new_string": "    let n = 2;\n"}
```

`old_string` must be in the file once, or `replace_all` is set. `edits` takes several changes at once: all are found in
the file as it is, and all are made or none. An empty `old_string` makes a new file.

**Leaving lines out.** A line of `old_string` that holds only `…` stands for the lines between what is before it and what
is after it. All of the span is replaced by `new_string`:

```json
{"path": "src/a.rs", "old_string": "fn old(a: u32) {\n…\n    done(a)\n}\n", "new_string": "fn old(_: u32) {}\n"}
```

Each part must be in the file once, whole lines, in that order, at most 200 lines apart. It is refused when:

- a part is not there, is there more than once, or comes before the one it should follow;
- the lines left out were not shown to the model by a read, or that read was cleared from its context;
- one of them holds what looks like a secret, which is hidden from the model;
- the file has a line of `…` of its own among them, or `new_string` has one.

The question before the edit, the hooks and an editor's diff show the lines written out, where they can be told.
A change of several files (`code_change`) shows the lines of each, in its question and under its call:
[code-questions.md](code-questions.md#changes-code_change).

**What is forgiven.** When `old_string` is not there as written, these are tried in turn, and one is taken only when
exactly one place fits. The result always says which: line numbers pasted from a read, whitespace at the ends of lines,
indentation, the line break at the end of the file, typographic quotes, dashes and no-break spaces, and `\n` written out
where the file has a line break. Lines that the edit leaves as they were keep the file's own characters. An `\n` is not
guessed at when the new text has one beside a quote, where it may be meant.

## By line

A read ends with one line more, the tag of the text it read:

```
    12	    let n = 1;
    13	    run(n);
tag k7fd
```

An edit gives that tag, the lines, and how the first of them begins:

```json
{"path": "src/a.rs", "tag": "k7fd", "edits": [
  {"at": "12", "first": "let n = 1;", "new_string": "    let n = 2;"},
  {"at": "13+", "new_string": "    stop();"}
]}
```

- `at` is a line (`"12"`), lines (`"12-14"`), or a place after a line (`"12+"`; `"0+"` is the start of the file).
- `first` is needed to replace or delete: the opening text of line `at`, 8 characters or more, or all of a shorter line.
  Whitespace at its ends does not count.
- An empty `new_string` deletes the lines. Else it is written as it is given, as whole lines, in the file's line endings.
  Line numbers pasted from a read are taken off, and the result says so.
- All numbers are those of the tagged text, also when one edit moves the lines of the next.
- An edit with `old_string` may stand in the same list, and the text form works as it does above.

The result has the new tag and says how lines moved, so the next edit needs no read:
`Edited src/a.rs (2 edits, lines 12-12, 14-14). tag m2qx; lines after 13 moved by +1.`

**What the tag is.** Four characters that stand for one text of one file in this session. It is not a hash: Code Arena
keeps the text itself (the last 4 of each file, 32 MiB in all) and compares all of it, so two texts are never taken for
each other. The tags are gone when the session is compacted to a summary, cleared or restarted; a read gives a new one.
`grep` gives none. A file over 4 MiB has none.

**An older tag.** After the agent's own edits, those of `code_change` too, the lines are followed exactly, and the edit is made when none of them was
changed. After a change by someone else (you, a formatter, a command) it is made only when the lines and the one on each
side are untouched and that text is in the file once, and was there once before: of two blocks that read the same, one of
them gone, nobody can tell which is left. Nothing is put after what was the last line, or at the start, when someone else
has put lines there.

**What is refused.** Nothing is written, and in most cases the error shows the lines as they are now with their tag:

- line `at` does not begin with `first`. When one line the model was shown does, the error names it. The edit is never
  moved there by itself;
- the place is said in two ways that do not agree or may not: `line`, `end_line` or the like beside `at`, or a `first`
  pasted with the number of another line;
- the lines changed since the tag, or cannot be told from others that read the same;
- lines the model was never shown, whose read was cleared from its context, or that were cut at 2,000 characters;
- lines that hold what looks like a secret, and any line of a file whose name says that it may hold secrets (`.env`).
  No line of such a file is shown in an error;
- two edits that overlap;
- the file changed between the question and the answer, or while the edit was made.

After two refusals for one file in a turn, the error says to use `old_string`.

**What you are asked.** The lines are looked up before anyone is asked: the question in the terminal, the window and an
editor (ACP), and the hooks, get the old text of the lines as `old_string` beside `at`. After a yes the edit is made only
in that same text.

The question shows what would change: the lines taken away in red and the new ones in green, with their numbers in the
file, in the window, the browser's page and VS Code's panel, for `edit_file` and `write_file` alike. An edit by its old
text has no numbers. A long change scrolls in the question; past 200 changed lines, how many more there are is said. The
terminal shows the first 24 changed lines and how many more there are, and the row of a background task or a loop that
waits, in the Automation view, the first 12. A file that may hold secrets is not read for this:
only the text the call itself has is shown, and that it was not compared is said. An edit whose arguments cannot be read
is shown as the model gave it.

## Notebooks

A Jupyter notebook (`.ipynb`) is JSON, and a model that edits its text by hand breaks it easily. So the agent works with
its cells.

**Reading.** `read_file` shows a notebook's cells: each with its number, its kind, its id where the notebook has ids
(nbformat 4.5 and later), its source, and the start and end of its outputs. A picture is named by its type and size.
`offset`, `limit`, `tail` and `around` count cells. A file that is not a notebook of nbformat 4 is read as the text it is,
and a program that `run_code` runs always reads the file itself. `grep` searches the file's own text, so its line
numbers are not cell numbers.

**Changing.** `notebook_edit` changes one cell. It is listed to the model by name and loaded when it is used.

| Argument | |
|---|---|
| `action` | `replace`, `insert` or `delete` |
| `cell` | The cell's id, or its number from 1. For `insert` the new cell comes after it: 0 is the start, left out is the end |
| `first` | How the cell's source begins, 8 characters or more. Needed to replace or delete a cell named by its number |
| `kind` | `code`, `markdown` or `raw`: of a new cell, or to change one |
| `source` | The cell's whole new text |

Only the touched cell is written. Every other byte of the file stays, with its indentation, its line endings and what
Python writes that is not strict JSON (`NaN`). A changed code cell loses its outputs and its count, since they are of the
old text; a new cell gets an id where the notebook has them. No cell is run.

A cell is replaced or deleted only when the agent was shown it as it is now. One you changed since, in Jupyter for
example, is refused, and the agent reads it again. After a session is resumed it reads the cells first too. A cell too
long to be shown whole is not replaced, since what the agent did not see of it would be lost: it changes a part of it
with `edit_file`.

It is asked about as an edit is, with the cell's text before and after, and `/rewind` takes it back. A deny rule for
`edit_file` or `write_file` holds for it too; an allow rule and a run's tool list are to name `notebook_edit` itself. A
`PreToolUse` hook written for `Edit` or `notebook_edit` sees it once, with the cell's text before and after; one written
for `edit_file` alone is run with the file's path and no text. When the cell changed between the question and the
answer, nothing is written.

**What is refused.** `edit_file` and `write_file` do not turn a notebook into a file that is none: nothing is written,
and the error names `notebook_edit`. A file that was not a whole notebook before (a new one, a broken one) may be
written, and the result says when it is not one yet.

**In the window.** An open notebook is read again when its file changes on disk, as a text file is. One with changes of
yours is left alone: a notice above it offers Revert and Overwrite, and saving does not write over the file until you
choose.

## Limits

- `notebook_edit` does not run cells, and changes nbformat 4 only.
- A sub-agent shares the session's reads, unless it works in a worktree of its own. So lines that a sub-agent read count
  as shown to the agent that started it. It would need the tag and the beginning of the line to edit them.
- A sub-agent edits in the session's format, also when it runs on another model.
- Lines shown by an error or written by an edit count as shown until the context is started afresh, though the error
  itself may be cleared before.
