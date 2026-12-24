# Sub-agents done by another program

A sub-agent's file can hand its tasks to another agent program on your computer. The program does the task in a git
worktree of its own, each of its questions comes to you with its name, and what it changed is put back into the folder as
any other sub-agent's change is.

Off until you turn it on. **No program has been checked with this yet**: it was built and tested with stand-ins. Run the
check below for the one you use before you rely on it.

## Turning it on

Two things are needed, in two places.

1. **Your own settings** name the program. A project's settings cannot.

   - One of the provider apps ([app-sources.md](app-sources.md)): `"apps.enabled": ["copilot"]` (or `claude-code`,
     `codex`).
   - Any program that speaks the [Agent Client Protocol](https://agentclientprotocol.com):

     ```json
     { "apps.acp": { "helper": { "command": "helper", "args": ["--acp"], "folders": ["~/.helper"] } } }
     ```

     `command` is a whole path or a name on your PATH, never a relative path. `folders` are where it keeps its own settings
     and sign-in. A name is of small letters, digits, `-`, `_` and `.`.

2. **A sub-agent's file** (`agents/NAME.md` in your config folder, or a project's `.code-arena/agents/NAME.md`) says which:

   ```
   ---
   description: Gives a second opinion on a change
   app: helper
   model: a-model-it-knows
   minutes: 10
   ---
   What it is told before each task.
   ```

   `app` is a name and never a command. `model` is given to the program as it is; leave it out for the program's own.
   `minutes` can only shorten your own limit. `tools` does not hold it: it has tools of its own.
   `code-arena doctor` lists the programs named and says whether each is there, without starting your own ones.

You need a git repository with a commit. Without a worktree the task is refused, and never done in your folder.

## What it may do

It has no more rights than a sub-agent of the session's own, and in some places fewer.

- **A file that is not yours asks first.** Where the sub-agent's file is a project's, a plugin's or anything but one in
  your own folders, or a skill hands the task on, you are asked before the program is started, in every mode, also
  yolo. "Always" holds for this session and for that file as it is: changed, it asks again. With nobody to ask it is
  refused.
- **Its questions** go through the deny rules, the guards for secret files and your hooks for tool calls (`PreToolUse`
  may refuse or ask; that it would allow or change a call is not followed). Then the mode answers only what the mode by
  itself lets the session's own agent do: reads, edits in auto-edit, everything in yolo. An allow rule, or an "always" you gave the
  session's agent, answers nothing here. All else comes to you as "helper (agent NAME) asks: ...", for that one call. A
  path outside its worktree, and what the program did not say clearly, asks in every mode; the second is shown with
  what the program gave. A file that may hold secrets asks in every mode but yolo, whatever you allowed the session's
  agent.
- **What it did without asking**, by its own rules, is shown as it happens, counted and named in the result. Changes to files it
  did not ask about are asked about once before they go into the folder, in modes that ask about edits. A change that a
  deny rule forbids, or that you refused and it made anyway, is not put back: the worktree is kept and named. So is
  one that changes again after you were asked. A link is judged by its own name and by what it leads to.
- **The sandbox** the session's commands run in holds the program too: it writes in its worktree and in its own
  `folders`, cannot see what the sandbox hides, and reaches only the hosts you allow. Its own `folders` are shown to it
  since its sign-in is there. It does not start where one of them is a folder Code Arena reads your own sub-agents and
  hooks from (`compat.agents`): what it wrote there would run as yours.
- **Its environment** is a list of variables (the system's, the locale's, your home, a proxy without a password), and
  `OUTSIDE_RUN`, a mark by which what it started is found and ended. No key or token of Code Arena's is in it.
- **One at a time** in each Code Arena process; the next waits. It counts as one of the message's sub-agents.
- **Twenty minutes** for a task (`apps.taskMinutes`), its start included; the time a question waits for you is not
  counted. At the limit, when you stop it, when it crashes, or when it says more than 16 MB (64 MB with all that is
  not shown), it is ended with what it started, and nothing of it is put back. A worktree with changes is kept and
  named. Should something it started not end, its change is not put back either.
- In plan mode it works in a copy that is thrown away.
- In a run with a tool list (`-p --only-tools`, a schedule's `--tools`) it does not start, also when `task` is listed: it
  has tools of its own, which the list would not hold.
- With a limit in money (`--max-cost`) it does not start: the program does not say what it costs.
- It is told its file's instructions and the task. It does not see the chat, your system prompt or your memory. Pictures
  of the task are not given to it.
- Its report comes back marked as outside content, as a web page's text is.

## What does not hold it

Read this before you name a program.

- **Where there is no sandbox** (Windows, a machine without bubblewrap, `tools.sandbox` off) the program does not start
  until you set `"apps.sandbox": false` in your own settings. It then runs as you. It is asked to stay in its worktree
  and nothing makes it: it can read and write what you can. A file it says it wrote elsewhere is named in the result;
  one it does not mention is not known.
- Without bubblewrap a process it starts can outlive it: on Linux one that leaves its process group and also drops its
  variables, on macOS one that leaves the group and whose parent ended before the program did. Inside bubblewrap
  nothing does.
- What it runs without asking is by its own rules. A deny rule stops only what it asks about.
- It may load settings, servers and hooks that a project holds. Whether it does is up to the program: the check below
  looks for some.
- A sign-in kept in the desktop's keyring cannot be read from inside the sandbox, and a program that makes a sandbox of
  its own may not be able to inside ours. `"apps.sandbox": false`, in your own settings, runs it outside. It is then
  held as where there is no sandbox. It does not start if you limited the hosts commands may reach.
- `/best`, `/upgrade` and a chat's `model` in a sub-agent's file do not use these programs; only `app:` does.

## Checking a program

`scripts/quality/outside_agent_check.sh` in Code Arena's repository tries one in a throwaway repository: that it starts
and is signed in, asks before a command and an edit, keeps to a no, that its change comes back and `/rewind` undoes it,
that the limit and a stop end it, and that planted project settings are not loaded. You run it, signed in inside the
program; it uses your plan for about seven short tasks.

```
scripts/quality/outside_agent_check.sh copilot
FOLDERS=~/.helper scripts/quality/outside_agent_check.sh helper /usr/local/bin/helper --acp
scripts/quality/outside_agent_check.sh --selfcheck
```

The provider's terms for your account apply to what you let run here; see [app-sources.md](app-sources.md).
