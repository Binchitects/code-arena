# Questions about code and changes to it: `code_nav`, `code_change`

The agent's `code_nav` tool asks where a symbol is defined, who refers to it, what it is (`hover`), and what is wrong
in a file or in the project (`problems`). It only reads. It is one of the tools that are listed and loaded when needed,
so it costs a request nothing but its name.

- **In the window**, the answer is of the language server that runs there for the file (see the window's list of
  language servers). None is started for a question. A file you have open with changes that are not saved is asked
  about as you see it, and the answer says so.
- **In a terminal's chat, a `-p` run and an editor over ACP**, it is of a server the session starts for itself (below).
- **Where no server answers**, it is the code index's, by name only: another symbol of the same name may be among the
  lines. The answer says which of the two it is from and why. The index knows no problems: then the tool says to run the
  project's own check.

A question waits 5 seconds at most: a server that hangs, ended or is still starting leaves it to the index. While a
server is still indexing the project, its answer says that more may be found later.

A symbol is given by its name, with a line near it and its file; without them it is asked about where it is declared.
A long answer is cut to a share of the model's window, with the count of what was left out. A path outside the folders
the tools may use is refused as `read_file` refuses it, a place outside them is named without its code, and a file that
may hold secrets is left to `read_file`, which asks you.

## Language servers outside the window

In a terminal's chat, a `-p` run and an editor over ACP there is no window whose servers could be asked. There Code Arena
starts one itself, at the first edit of a file or question about one of its language:

- only in a folder you trust (docs/trust.md), as a language server runs the folder's code. `/trust yes` in the
  chat, `code-arena trust` in a shell, or the window's question trusts it;
- only a server that is installed on this computer. Nothing is fetched or installed. `code-arena doctor` names those it
  finds;
- at most two at once. A server for data (JSON, CSS, HTML, YAML, shell) gives way to one for code;
- none when less than 2 GB of memory is free. Only Linux says that; elsewhere it is not checked;
- in the sandbox your commands run in, without the network and without your keys.

An edit does not wait for a start: the language's own parser checks it, and later edits find the server there. All
servers stop with the session. A sub-agent that works in a git worktree of its own has parsers only.

`tools.languageServers` is `auto` (the default) or `off`. The window's switches (`codeArena.languageServers.enabled` and
`codeArena.languageServers.ID.enabled`) turn a server off here too. In benchmark mode none starts unless
`tools.languageServers` is given.

## What is told after an edit

After `edit_file` and `write_file` the agent is told the errors that were not there before the edit, in at most 2
seconds, with a count of the older ones. An older error is known by its message and by the line it moved to. When a
server answers, new errors in other files that use what was changed are named too, five lines at most.

Where no server answers, a parser says whether the file can be read at all: JSON, Python, JavaScript, Go (`gofmt -e`),
Rust (`rustfmt`, never for style) and TypeScript, each only where its program is installed. TypeScript is read by the
project's own `typescript` package, so only in a trusted folder; version 7 of it has no parser a program can call, and
then nothing is said. A file that could not be read before the edit is not reported.

## Changes: `code_change`

The agent can have the language server work out a change and Code Arena write it:

- `rename`: a symbol, in every file that uses it;
- `rename_file`: a file moved, with the imports of it;
- `fix`: a quick fix of the server's for a line. Where there are several, they are listed first.

It is asked about as an edit is, once, and the question names every file. A deny rule for `code_change`, `edit_file` or
`write_file` that fits one of the files refuses the whole. So do a file outside the folders the tools may use, one in
git's own folder, one that may hold secrets, one with changes in the window that are not saved, one that changed while
you were asked, and a server that is still indexing. Every edit is checked before the first is written, and what was
written is put back if a later file cannot be. `/rewind` undoes it with the turn.

The question shows the lines that change in each file, under the file's name: 40 files and 200 changed lines at most (24
lines in all in the terminal), then how many files more. A file that may hold secrets is only named. Once done, the call
has the same: "Changes to 3 files" with the lines added and removed, a row for each file, and its lines when it is opened;
a file that moved is one row with both names. An editor that speaks ACP is given a diff of each file. One of the files is
not taken back alone: rewind to before the request to take all of it back.

A `PreToolUse` hook written for `edit_file` or `write_file` is run for each file before anything is written, with the
file's path and no text; one that blocks a file blocks the whole. Once it is done, a `PostToolUse` hook written for them is
run for each file that was written, as after an edit of it: `tool_name` is `edit_file` (`write_file` for a file that only
moved, with its new path), `tool_input` has the file's `path`, `tool_response` the first line of the result, and `part_of`
says `code_change`. So a formatter that is given edits formats every file, and `/rewind` takes that back too. A hook that takes
every tool, or names `code_change` as well, is run once for the call and once for each file. The hooks have 120 seconds
for all files of a change; after that the agent and you are told how many files did not get them. What they say is given
to the agent once where it is the same, and cut as one. The same is true of `notebook_edit`, which names its one file
itself: a hook sees that file once.

A server renames code, not words. The lines that still have the old name (comments, strings, docs, settings, or another
symbol of that name) are listed afterwards, 20 at most with the total.

Where no server answers, a rename is offered from the code index: every whole word of that name in the files of that
language. It is listed first, done only when the agent calls again and confirms, and marked "by name only".
