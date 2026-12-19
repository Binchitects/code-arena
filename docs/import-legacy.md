# Chats of the older Code Arena (.NET)

Before this program there was a .NET Code Arena, released together with Arena (the numbers 5.x to 8.x). It kept each
chat as a file on your computer. Code Arena 2.0 reads those files and keeps the chats as sessions, so that they are
listed, searched, opened and resumed like any other, and carry on with any model.

## Bringing them over

```
code-arena import legacy --dry-run     # count what would come, write nothing
code-arena import legacy               # bring them over
code-arena import legacy --from DIR    # a folder (the old data folder, or its sessions/) or one .jsonl file
```

Without `--from` it looks in the places the old program used: the data folder's `sessions/`
(`~/.local/share/code-arena/sessions`, or `$XDG_DATA_HOME`; `%LOCALAPPDATA%\code-arena\sessions` on Windows;
`CODE_ARENA_HOME/data/sessions`) and the same places under the name `arena-code` (its first days). A copy on a USB
stick or another computer is named with `--from`.

It says counts and nothing else: how many chats were found and brought over, how many messages, how many were brought
over before, how many had no message, and how many lines or messages could not be read. It never prints a chat's words
or its folder.

When Code Arena finds old chats that were not brought over, the terminal says so once in a line, and the IDE offers it
(a banner in the window and the web page with **Bring over** and **Not now**; a notification in VS Code, and its command
**Bring Over Older Chats…**). Not now puts the offer away; `code-arena import legacy` still brings them over. Nothing is
brought over until you say so.

Only a click answers the offer. In VS Code, a notification that is closed without a click (its x, Escape, or left until
it moves into the notification list) is not "Not now": nothing is sent to the driver, the marker file `legacy-asked` in
the data folder is not written, and the offer is made again the next time the window starts (once per start, not again
while the window stays open). Clicking **Not now** writes the marker, and so do bringing the chats over and the
terminal's own line (the terminal says it once, then writes it).

## The rules

- The old files are only read: never changed, moved or deleted. You can remove them yourself once the chats are here.
- Once is once. Each chat is known by its file's name, kept in the session store, so a second run brings none again,
  and a chat you deleted here is not brought back.
- Nothing is sent to Arena. A chat that was kept with a chat in Arena comes over kept apart from it: it is not joined
  to that chat and none of its messages is sent. (What the chat in Arena holds stays in Arena.)
- A message that cannot be read is left out and counted; the rest of the chat comes over. A line cut short when the old
  program was stopped is the usual case.
- A chat that had no message is not brought over.

## Known limits

- **How a file is told from another.** A file with the old program's own name (`yyyyMMdd-HHmmss-xxxxxx.jsonl`) is known
  by that name, as ever. A file with another name (`session.jsonl`, a renamed copy, an export) is known by its name, its
  size and a hash of its first line, so two different files that share a generic name from different places are both
  brought over, and a second copy of the same file is not. A chat of a generic name brought over by an earlier version
  was kept by its bare name; a file of that name is taken for that one (it is not brought over again, even when it is
  a different file: a missed chat is the safer mistake, and `--from` on a copy renamed to the old form brings it).
- **A line of more than 32 MiB** is not read. A line holds one message, or a whole history after a compaction (with its
  pictures as base64), and one line is held in memory and again as a parsed value, so the bound is what a single line may
  cost. Such a line is passed without being held (the rest of it is read in 1 MiB pieces and dropped), counted apart
  from damaged lines, and said in the report ("N lines too long to be read (over 32 MiB) left out"). The chat's other
  lines come over.
- If the old program was told to keep its data somewhere else (the `home` key in its `config.json`), the usual
  places hold nothing: give the folder with `--from`.
- A chat is listed under the folder the old program was in. If that folder no longer exists on this computer, it is
  listed under the old path as it was written, not under another folder: open it with `code-arena --resume ID` (the id
  is the old file's name, without `.jsonl`).
- The markers the old program put in some messages (`<uploaded>`, quotes, mentions) are shown as they were written.
- A note or a message sent while the model worked is kept as a message of the person's, in its place.
- A compaction that began inside a turn keeps what followed it, so the model reads the summary and the steps after it,
  not the person's message that began that turn (it is still shown).
- Not verified: the program was not run against the old program's real chats of the reader; the formats are those of
  its source and of synthetic chats written from it. Windows paths are written from the old program's rules, not run.

## What comes across

| Old | Here |
|---|---|
| The person's messages, the model's answers, tool calls with their results, the model's thinking | The same, in order, with their times |
| Pictures in a message | The message's pictures |
| Tokens and time of each answer's request | The turn's footer (the sum, on its last answer), and `code-arena stats` |
| Ratings of answers | The same |
| Compactions (a summary of the earlier part) | The same: the whole chat is still shown, the model reads the summary and what follows it |
| What a rewind or the web's chat had cut back | The conversation as it stood at the end |
| The folder it was in | The folder it is listed under (as the real path when it still exists) |
| The model it ended with | Not kept as the session's model (the old one may be gone): the session goes on with the model you have chosen now, and each answer keeps the model that wrote it |
| The version that began it | `origin` of the session (`dotnet 7.8.3`), shown as "from the older Code Arena" in lists |

What is not brought over: the old to-do list, plan, goal, Arena project tag and tool switches of a session (their shapes
differ; the model can make a new plan), the sub-agents' work shown under a task call, the context gauge of each answer, an
answer that was half written when the old program was killed, and the old program's own settings and keys (use
`code-arena login`).

## Formats read

The .NET program wrote the same JSON Lines file in all of its releases, growing by lines: the earliest had a header,
messages, tokens, the model, to-dos and compactions; later ones added times and numbers on each message, the link to
Arena and the ids Arena had (`sync`, `sent`), `rewrite`, `rated`, `summary`, `plan`, `goal`, `project`, `tools`,
`assistant` and `results` (read from the program's source in its git history, v8.0.0 and v8.1.0 and the commits before;
the version a file carries in its header is kept in the session's origin). All are read, and a field that is missing, null or of another type is taken as absent.
