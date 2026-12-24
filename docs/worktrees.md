# Sub-agents in git worktrees of their own

Sub-agents that can change files work one at a time in a folder: the second waits until the first has ended. One that
asks for a git worktree works in a copy of the folder instead, at the same time as others, and what it changed is put
back into the folder when it ends. It is off unless it is asked for.

## Asking for it

- In a sub-agent's file, `.code-arena/agents/NAME.md`:

  ```
  ---
  description: Fixes one module
  isolation: worktree
  ---
  ```

- By the model, in a call of the `task` tool: `"isolation": "worktree"`. You can ask for it in words ("do these three at
  once, each in a worktree"). A model with a window under 40,000 tokens is not told of it, but its sub-agents' files are
  followed.

A sub-agent that only reads needs none and gets none, and so does one started in plan mode. One done by another program
(`app: NAME`) always works in one: [outside-agents.md](outside-agents.md).

## What it starts from

The folder as it is at that moment: every file git tracks or does not ignore, with what you have not committed and files
git does not know yet. The files are copied byte for byte, so files of git LFS and line ends are as they are in the
folder. In the copy, git is at your last commit and your changes show as not committed (what you had staged shows as not
staged).

Files git ignores are **not** there: built files, installed packages, a `.env` that is ignored. A build there starts from
nothing, and tests that need installed packages may fail. Other git repositories inside the folder are not there. The folders added with `--add-dir` are not there either.

Your index, stash, branches and hooks are not touched. While it works, git lists the copy in `git worktree list`.

## What comes back

When the sub-agent ends, the files it changed, made or deleted are written into the folder, all of them or none, and the
result names them. They are not committed and not staged, unless `git.autoCommit` is on, which commits what the turn changed. `/rewind` takes them back with the turn, like the agent's other
changes; a symbolic link that was changed is the exception, and the result says so.

- A file that **another sub-agent** changed meanwhile is joined when the two changes do not meet. The result says which
  files were joined: read them, since two changes that do not meet can still disagree.
- A file that **anyone else** changed meanwhile (you, or a command) stops it. So do two changes in the same place, a git
  repository made inside the copy, and a session switched to plan mode. Then nothing is written, the result begins with
  `NOTHING it changed is in the folder`, and the worktree is kept.
- Files git ignores stay behind, except those the sub-agent wrote with its file tools.
- What it committed in the copy comes back as changes that are not committed; the result names the commit.

A sub-agent that failed or was stopped is not put back: its worktree is removed when nothing was changed in it, and kept
and named otherwise.

## Other work in worktrees

`/best` ([best.md](best.md)), `/upgrade` ([upgrades.md](upgrades.md)) and `/test-strength`
([test-strength.md](test-strength.md)) use the same worktrees: the same start, the same limits, and the same rule that all
comes back or nothing. The tries of one `/best` all begin with the same files, also when you change the folder meanwhile.
The worktrees of `/best` and `/test-strength` are removed at the end, unless a try you picked could not be put back; that
of `/upgrade` is kept when you do not take what it did.

For the project's check there, and only for it, the folder's `node_modules` is lent to the worktree where git ignores it,
until something was changed that could change it. Links in it to packages of the project's own (npm workspaces) lead to the
worktree's copy of them there. The check runs at the worktree's top, also when the session began in a folder below it.

**One build folder for all your checkouts** (`CARGO_TARGET_DIR`, or `build.target-dir` in cargo's settings) is used by
builds in a worktree too: where the sandbox lets them write there they can replace what your folder built, and otherwise
they fail. Unset it for the session when you use worktrees.

## Kept worktrees

```
code-arena worktrees                        # each one, with the files its folder does not hold as they are there
code-arena worktrees remove PATH            # refused where something would be lost
code-arena worktrees remove PATH --force
```

They are in the system's cache folder (`~/.cache/code-arena/worktrees` on Linux, `~/Library/Caches/code-arena/worktrees`
on macOS, `%LOCALAPPDATA%\code-arena\worktrees` on Windows; `CODE_ARENA_HOME/worktrees` when that is set). A kept one is a whole copy, with the files
you have not committed, in a folder only you can open. To take a change over, compare a file with `git diff --no-index FILE WORKTREE/FILE` and copy what you want, or ask the agent to.

If Code Arena is killed while a sub-agent works, the worktree is left behind. It is looked at when the turn that was cut
off is gone on with (`/continue`, Continue, a run with `--keep-going`), or the next time a worktree is made in the same
folder: one with nothing in it, or whose changes the folder holds already, is removed; any other is kept,
and you are told once where it is. The model of the turn that goes on is told too, and that its changes are not in the
folder.

## When there is none

The sub-agent then works in the folder itself, alone, as without `isolation`, and the result says why:

- the folder is not in a git repository, or the repository has no commit yet;
- the repository has submodules checked out, or only a part of it is checked out (a sparse checkout);
- a hook that guards calls (`PreToolUse`) runs a script that git ignores, which would not be there to guard;
- it has more than 100,000 files or 4 GB of files to copy;
- the disk does not have room for the copy and 25% more, and 512 MB beside that.

At most four worktrees are there at once in one Code Arena; a fifth sub-agent waits for its turn.

## What holds there

The mode, your permission rules and the questions are the session's. A rule by a path relative to the folder, or by the
folder's whole path, holds for the same file of the copy. Rules by path (`.code-arena/rules/`) and the hiding of secrets
work as in the folder. Commands run in the same sandbox, but in place of the folder they may write in the copy; in the
folder they may write only in `.git`, whose settings and hooks stay read-only. **Where there is no sandbox** (Windows, or
`tools.sandbox` off) nothing keeps a command from writing in your folder by its whole path.

Hooks run in the copy, and the variables that name the project's folder name the copy. A script that git ignores is not
there: a hook that guards calls keeps the sub-agent out of a worktree then, and any other such hook fails.

The memory, the backlog, the browser's and the virtual machines' files stay those of the session. Commands in the
background are not offered, and there are no notes from language servers after an edit. An MCP server works where it
always does: one that writes files writes them in your folder.
