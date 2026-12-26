# Code Arena in an editor that speaks the Agent Client Protocol

`code-arena acp` is the agent side of the [Agent Client Protocol](https://agentclientprotocol.com), version 1. An
editor that speaks the protocol starts it, talks to it over its standard input and output, and shows the session in
its own panel. The sessions are the same as the terminal's and the window's.

It was tested against a scripted client only, not in a real editor, and its messages have not been checked against
the protocol's published schema. Please report what an editor shows wrongly.

## Before the first use

Sign in once in a terminal, as for every other use: `code-arena login --url https://YOUR-ARENA`, or
`code-arena login --provider NAME` for a provider of your own. The editor cannot do it for you: without a sign-in a new
session is refused with these words.

## Setting an editor up

`code-arena acp --print-config` prints the configuration, with this program's own path:

```json
{
  "agent_servers": {
    "Code Arena": {
      "args": ["acp"],
      "command": "/home/you/.local/bin/code-arena",
      "env": {},
      "type": "custom"
    }
  }
}
```

Merge the `Code Arena` entry with what the file already has.

| Editor | Where it goes |
|---|---|
| Zed | `agent_servers` of `settings.json` (Agent Settings, External Agents, Add Custom Agent opens it) |
| JetBrains IDEs with AI Assistant | `agent_servers` of `~/.jetbrains/acp.json` (AI Chat's menu, Add Custom Agent). Its documented form has no `type`: leave that line out |
| Neovim, Emacs and others through a plugin | the plugin's own setting for a custom agent: the command is `code-arena`, its argument `acp` |

VS Code has an extension of Code Arena's own, which does more than the protocol allows.

`--mode`, `--model` and `--thinking` in `args` hold for every session: `["acp", "--mode", "plan"]`. What
`code-arena acp` prints on its standard error, the editor keeps in its log.

## What works

| | |
|---|---|
| Sessions | New ones, and kept ones loaded with all that was said. Up to 24 open at once, each in the folder the editor names, which must be a whole path. `code-arena --resume ID` takes one up in the terminal |
| Prompts | Text; links to files and folders, sent as an `@mention` is when they are in the session's folders and only named otherwise; files with their text; pictures (PNG, JPEG, GIF, WebP, 5 MB each, 10 at most) unless the model's server refused pictures |
| Answers | Text, thinking, each call with its state and its output, the diff of an edit, and of each file of a change of several (40 at most; not of a file that may hold secrets, such as `.env`), the plan |
| Questions | Yes, no, and "always for this session" where the terminal offers it. Any other answer is a no |
| Modes | ask, auto-edit, plan and yolo, also while a turn runs. When your organization's settings hold the mode, only that one |
| Commands | Your own and the project's commands and skills, as `/NAME`; a skill that runs in a sub-agent does so here too |
| Cancel | The turn stops with the commands it started, also while a question waits. What was said is kept |

## What is different from the terminal

- **The agent's own tools do the work.** Files are read and written and commands run by Code Arena, under its rules
  and its sandbox. The editor's file system and terminal are not used, so what you have not saved in the editor is
  not seen.
- **The MCP servers the editor names are not used**, and the session says so. Each is a program to run, and Code Arena
  cannot tell whether you or a project named it. Add those you want to `mcpServers` in your own Code Arena settings.
- **A project is trusted as in the terminal.** Its settings loosen nothing, and its hooks stay off until you trust them
  (`code-arena chat` in the folder, then `/hooks trust`).
- **The agent asks you no questions of its own.** The protocol can show the yes or no before a call, not a question
  with several options, so the `ask_person` tool is not offered here. The agent decides, or asks in its answer.
- The terminal's own commands (`/model`, `/goal`, `/commit` and the others of `/help`) are not in the editor. Typed, one
  is answered with where it is done instead: `/pr` and `/review` in `code-arena chat`. A goal set in the terminal is not
  carried on, and `git.autoCommit` does nothing here.
- **The [review after each turn](chat-commands.md)** (`review.afterTurn`, and `review.handBack`) works here when it was on
  as the session began. What it finds is shown among the thinking, as every notice is. Cancel ends it and keeps the turn's work;
  the turn is then said to be cancelled.
- **An MCP server of yours that needs a sign-in** says so among the thinking, with the command to run in a terminal
  (`code-arena mcp login NAME`, see [mcp-sign-in.md](mcp-sign-in.md)). The session goes on without it, and takes it in
  once you signed in.
- A command left running in the background is stopped when the session is closed or the editor goes. One that ends is
  told to the model with your next message, since the editor begins every turn.
- Code Arena's own notices are shown among the thinking: the protocol has no message for them.
- With Farzan Arena, a folder needs a project before Arena's models are asked. Pick one in the terminal
  (`code-arena chat`, then `/projects`).
- Not offered: choosing the model in the editor, sound, the list of sessions, how full the window is.

## When something goes wrong

- An editor that speaks another version is answered with version 1, and ends the connection if it cannot speak that.
- A line that is not a message, or is longer than 64 MB, is answered with an error, and the session goes on.
- When the editor goes, or closes the pipe it reads from, every turn is stopped, its session kept, and the program ends.
  One that keeps the pipe and only does not read is waited for: what is said is held in memory for it.
