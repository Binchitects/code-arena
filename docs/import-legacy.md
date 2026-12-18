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
(a banner in the window and the web page with **Bring over** and **Not now**; a notification in VS Code, and the command
**Bring Over Older Chats…**). Nothing is brought over until you say so.

## The rules

- The old files are only read: never changed, moved or deleted. You can remove them yourself once the chats are here.
- Once is once. Each chat is known by its file's name, kept in the session store, so a second run brings none again,
  and a chat you deleted here is not brought back.
- Nothing is sent to Arena. A chat that was kept with a chat in Arena comes over kept apart from it (it remembers the
  chat and which messages Arena had); `/sync on` in that session joins it to its chat again.
- A message that cannot be read is left out and counted; the rest of the chat comes over. A line cut short when the old
  program was stopped is the usual case.
- A chat that had no message is not brought over.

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

The .NET program wrote the same JSON Lines file in all of its releases, growing by lines: the first (5.x) had a header,
messages, tokens, the model, to-dos and compactions; 5.6 added times, numbers, the link to Arena and the ids Arena had
(`sync`, `sent`), `rewrite`; later releases added `rated`, `summary`, `plan`, `goal`, `project`, `tools`, `assistant`
and `results`. All are read, and a field that is missing, null or of another type is taken as absent.
