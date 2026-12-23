# Code Arena as an MCP server for another agent

`code-arena mcp serve` makes this program an [MCP](https://modelcontextprotocol.io) server on its standard input and
output, so that another agent, or an editor that speaks MCP, can give it a task in one folder of yours.

It was tested against a scripted client only, not with a real agent of another maker.

## Setting it up

Sign in once in a terminal (`code-arena login`), then add the server to the other agent's MCP servers. Most take this
shape:

```json
{
  "mcpServers": {
    "code-arena": { "command": "code-arena", "args": ["mcp", "serve", "-C", "/home/you/project"] }
  }
}
```

`-C FOLDER` is required: the other agent starts this in a folder of its own choice, so none is guessed. For a second
folder, add a second entry.

| Option | What it settles for every task |
|---|---|
| `-C FOLDER` | The folder the tasks work in |
| `--add-dir FOLDER` | A further folder the tools may use |
| `--mode MODE` | `plan` when left out: files are read and questions answered, and nothing is changed. `ask`, `auto-edit` and `yolo` as in the terminal |
| `--model`, `--thinking` | As in the terminal; your settings when left out |

## What the other agent gets

One tool, `run_task`, with one argument, `task`. Its result is the answer in words, with the plan when one was made and
the calls that were not run; and as data `status` (`completed`, `needs_decision`, `unfinished` or `failed`), `session`
and `not_run`. A caller that sends a progress token is told which tool runs, and that the task goes on.

- **Each call is a new conversation.** It knows nothing of the one before. It is kept as any session of yours is:
  `code-arena --resume ID` takes it up in the terminal. While it is worked on, `code-arena sessions` lists it as working, or
  as waiting while a form of its waits for an answer. A task cut off by a crash is not started again by itself.
- **A cancel ends the work**, with the commands it started. So does the other agent's end. A call that was cancelled is
  not answered, as the protocol has it.
- **At once**: four tasks in plan mode, one in every other mode, since two would write over each other's work. One more
  is refused with words.

## What the other agent cannot do

- Name a folder, a mode, a model or any other setting. A call with anything besides `task` is refused.
- Raise the mode. It is locked for the session, and where your organization's settings hold another, the stricter of the
  two is in force.
- Speak as you. An `@file` in a task sends no file by itself, and a `/NAME` runs no command or skill: both are words.
- Pass your rules. `permissions.deny`, the sandbox, a project's trust and `mcp.allowedServers` hold as in the terminal.

What it can do is read: whatever is in the folder may come back in an answer, and reaches the other agent's model. So may
what Code Arena remembers for you and for this project; your earlier chats are not searched. A file that may hold secrets,
by its name, is read only with a yes, but for `yolo`, which asks nothing. In `ask`, `auto-edit` and `yolo` a command that
runs reaches what your sandbox lets it reach, which can be more than the folder.

## Questions

In `ask` and `auto-edit` a call may need a yes. Where the other agent's program can show a form to its person (the
protocol calls it elicitation), the question goes there, whole: yes or no, for that one call. There is no "always". The
agent's own questions go there too. **The answer is that program's**: one that answers for its person gives the yes
itself, so use these modes only with a program you trust to ask you.

Where it can show none, the call is not run, and the result names it. A person who does not answer within ten minutes is
not waited for again in that task. A form nobody waits for any more is taken back (`notifications/cancelled`).

## An agent that would call itself

A task starts the MCP servers of your settings. Where one of them is this command again, that one offers no tool, so a
task cannot give itself tasks. The mark is an environment variable given to those servers, and to a provider's app that
is the chat's source. It is not passed on by a program that starts `code-arena mcp serve` with an environment of its own
making, nor given to a command: an agent that a task starts from the shell is not known here.

## When something goes wrong

- The first message must be `initialize`. Protocol versions 2024-11-05 to 2025-11-25 are spoken; any other is answered
  with 2025-11-25.
- What Code Arena prints goes to the standard error, which most agents keep in a log.
- Not signed in or no model: the result says so with `isError`. A model that is away is waited for first, for
  `agent.outageWait` seconds at a time (an hour when not set); a cancel ends the wait.
