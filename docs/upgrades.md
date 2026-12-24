# Upgrading dependencies: `/upgrade`

`/upgrade [PACKAGE]` in the terminal's chat, or `code-arena upgrade [PACKAGE] [--list]`, first shows what is known of the
project's dependencies, and then upgrades those that are due, one at a time, each checked, in a copy of the folder.

```
code-arena upgrade --list          # only what is known; no model is asked, nothing is changed
code-arena upgrade serde           # this one, whether or not anything says it is due
/upgrade                           # all direct dependencies that are out of date or have an advisory
```

## What is known

This part is done by the program. No model is asked.

- **What is held**: from `Cargo.lock`, `package-lock.json`, `go.mod` and `go.sum`, `requirements.txt`, `poetry.lock` and
  `uv.lock`, in the folder itself. A file that cannot be read is named, and the others are used. A file that `requirements.txt` takes in
  (`-r other.txt`, `-c limits.txt`) is not read, and that is said.
- **What is newer or has an advisory**: from the tools you have: `cargo outdated`, `cargo audit`, `npm outdated`,
  `npm audit`, `go list`, `pip-audit` and `osv-scanner`. They run under your permission rules and in the sandbox. Most
  ask the network. One that is missing, was not allowed, or got no answer is named, and the rest goes on. **None is ever
  installed for you.**
- **Where it is used**: every file that uses the package, from the code index; with a package named, every line.

A package others bring along is listed only when it has an advisory; it moves with those that bring it.

A package with nothing beside it is not one that is known to be current: look at which tools said nothing.

## The upgrades

1. A git worktree is made ([worktrees.md](worktrees.md)). Your folder is not touched until you say yes.
2. The project's check (your `verify.command`, or else the one its files call for) runs there as things stand. When it fails already, or there is none, nothing could say whether an
   upgrade broke something: you are told, and asked whether to go on. If you do, no check decides.
3. For each package an agent changes the manifest and the lock file with the project's own package manager, and what the
   new version breaks in the code. Then the check runs. When it fails, the agent is given what it said, three tries in all.
   A lock file that git ignores is there too, and comes back with the rest, but is in no commit.
4. A package that passed is a commit of its own. One that did not is taken back, and named with the reason; **the next
   package goes on from there**.
5. You are asked whether what was upgraded comes into the folder. Where the folder has no changes of yours and the branch
   has not moved, also not while you were asked, the commits go onto your branch; otherwise the changes come in without a commit, and it says so. If you
   changed one of the same files, nothing comes in, and the worktree is kept.

`/rewind` takes the files back. The commits stay on the branch until you undo them with git.

A package counts as upgraded only when the lock file still names it and no longer holds the old version, whatever the
agent says. Commits the agent makes itself are not kept.

What tools and changelogs say is other people's text. It is given to the agent marked as such. The agent reads a changelog
from the web only where your settings let it use `web_fetch` ([web-fetch.md](web-fetch.md)).

Major versions are not left out: a package's row says what is newest, and the agent is asked for that. Name packages one
at a time where you want to choose.

## Words and flags

| | |
|---|---|
| `PACKAGE` | Only this one |
| `--list` | Only what is known |
| `--max-cost N` | End when it has cost this much, by your prices ([costs.md](costs.md)). What was upgraded by then is offered |

With nobody to answer (`-p`, or no terminal) nothing comes into the folder: what was upgraded stays in the worktree, whose
folder is named. A check that is red at the start ends it there. Ctrl+C takes back the package at work and keeps those
that were finished in their worktree.

The exit code is 0 when all went well, 1 when a package was left or nothing was upgraded, 4 when a limit in money or time ended it.

In the window's chat, the page and an editor the command answers with where to run it.

## Not covered

Other lock files (`yarn.lock`, `pnpm-lock.yaml`, `Gemfile.lock` and more), workspaces whose lock files stand in folders
below, and base images. The skill `dependency-upgrade` helps the agent with those. The readers of the tools' answers were
tested on answers written for the tests, not against every version of each tool.
