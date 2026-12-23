# Catalogues of plugins and skills

A catalogue is a list of plugins and skills that somebody keeps in a git repository or a folder. You add one by its
address, search it, read what an entry holds, and install it at that very commit. The list of catalogues starts empty,
and nothing is fetched until you ask.

## In the terminal

The words are the same after `code-arena plugin` and, in a chat, after `/plugin`.

| Words | What it does |
|---|---|
| `catalogue add ADDRESS [--name NAME] [--ref BRANCH]` | Adds a catalogue: `https://…`, `http://…`, `ssh://…`, `git@host:path`, or a folder |
| `catalogue` | The catalogues you added |
| `catalogue refresh [NAME]` | Reads them again, and says which of what you installed has another version there |
| `catalogue remove NAME` | Removes one. What you installed from it stays |
| `search [WORDS]` | The entries that have every word |
| `show NAME[@CATALOGUE]` | All an entry holds; `--all` with the text of its files, or a file's path after it for that one, as it was shown last |
| `install NAME@CATALOGUE` | Shows it, and says how to install it: `--yes` installs what was shown to you last, `--sha256 HASH` that content only |
| `update` | Reads the catalogues you installed from, and says what has another version |
| `update NAME` | Shows what changed; `--yes` or `--sha256 HASH` puts it in its place |

`plugin list`, `enable`, `disable`, `remove` and `install PATH|GIT_URL` are as they were. A command or a skill of your
own that is named `plugin` goes on being what `/plugin` starts.

In the window, the **Catalogues** section of the Extensions view has the same: **Add Catalogue…** (also in the … menu),
**Show…** for an entry, and **Install…** or **Update…** over what is shown. The page in the browser and in VS Code has no
section for it; `/plugin` works in its chat.

## What you are shown

- where it is from: the repository, the folder in it, the whole commit, and the SHA-256 of all its files;
- what runs on your computer once it is on: each hook with its command, each MCP server with its command and what it is
  given (and whether it asks for its tools to run without a question), and each script or program among its files;
- its skills, commands, sub-agents and output styles, and every file with its size;
- what to look out for: hidden characters (written out as `<U+202E>`), a name much like that of a plugin you have, of
  another catalogue's entry or of what comes with Code Arena, a skill that takes the place of a built-in one, an address
  with no encryption;
- what was left out: links and submodules are never made or followed;
- for one you have: what changed, first of all in its hooks, servers and programs.

## What is installed

Exactly what was shown. Showing an entry puts its files together in Code Arena's data folder; installing takes those
files, and only when their hash is still the one you were shown. Nothing is fetched while installing, so what the
catalogue has by then makes no difference.

A new plugin is off. `plugin enable NAME` trusts it as it is ([trust.md](trust.md)). A yes to the update of a plugin you
have on is also the trust in what was shown. When the files of a plugin from a catalogue are no longer the ones you
trusted, nothing of it is used: not its hooks and servers, and not its skills, commands and sub-agents.

A skill is installed as a plugin that holds just it. A plugin you installed from elsewhere is not replaced by an entry of
its name: remove it first.

## Keeping a catalogue

Put a `catalogue.json` at the top of the repository or folder:

```json
{
  "name": "team",
  "plugins": [
    {"name": "kit", "description": "Checks what is written", "version": "1.2", "source": "./plugins/kit"},
    {"name": "other", "source": {"url": "https://example.com/other.git", "path": "sub", "commit": "40 hex digits"}}
  ],
  "skills": [{"name": "tidy", "description": "Tidies a file", "source": "./skills/tidy"}]
}
```

`source` is a folder of the catalogue, or a repository of its own: `url`, and `path`, `ref` or `commit` when they are
needed. Name the `commit`: without it, what is shown is what that repository has at that time. The `marketplace.json` of
an agent named in `compat.agents` is read as well. With no index at all, each folder in `plugins/` and in `skills/` is an
entry. A name has letters, digits, `-` and `_`, at most 64, and is the name in the plugin's own `plugin.json`.

## What a catalogue cannot do

It is written by people you may not know, so:

- an address may only be https, http or ssh. One that starts a program (`ext::…`), reads as an option, or holds a
  password is refused. git runs with no prompt, no template and no hook, and checks nothing out: files are read from
  its store as they are;
- no entry leads out of its folder, and a file's name must be one that every system takes;
- sizes are bounded: 200 MB for a repository, 20 MB, 2,000 files and 4 MB a file for an entry, 2,000 entries, and three
  minutes for a fetch.

What it does not cover: whether a plugin is good. Code Arena shows what it holds and says what stands out; a script can
do harm in ways no list says. Read what runs before you turn it on.

Tried with git repositories on the same computer. A repository that asks who you are is read with git's own credential
helper or your ssh agent; that was not tried with a real server.
