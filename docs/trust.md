# Trust

What Code Arena holds back until you say so, what an administrator can lock, and what is kept on disk. Each
section says what it does not cover.

## Managed settings (a file an administrator keeps)

An optional file that locks settings for the person using the computer. With no file, nothing is locked and every
setting reads as it always did.

Where it is:

| System | File |
| --- | --- |
| Linux | `/etc/code-arena/managed-settings.json` |
| macOS | `/Library/Application Support/CodeArena/managed-settings.json` |
| Windows | `%ProgramData%\CodeArena\managed-settings.json` |

`CODE_ARENA_MANAGED_SETTINGS` names a file for tests, or for a computer that keeps it elsewhere. It is read only
while the file at the system's place is not there: a variable cannot take the place of a real managed file.

The file is JSON (comments allowed), shaped as `settings.json`. It may hold these keys, and no others (any other is
said at the start and left out):

- `agent.mode`: the mode every session starts in and keeps. `--mode`, `CODE_ARENA_MODE`, `/mode`, Shift+Tab, the
  IDE's mode pill and a plan's approval cannot change it. `--mode`, `/mode` and the pill say which file locks it;
  `CODE_ARENA_MODE` and a plan's approval are held without a message.
- `permissions`: `allow`, when the file gives it, replaces the person's own; `deny` is added to the person's and the
  project's, so no rule of theirs lifts what the file denies. A rule that allows, said in a session
  (`/permissions allow`), is refused; one that denies is taken. An "always" said to a question is not a rule and
  stays the person's.
- `tools.sandbox`, `tools.sandboxNetwork`, `tools.sandboxWritable`, `tools.codeSafe`: the sandbox's settings.
- `mcp.allowedServers`: the names of the MCP servers that may start (the person's own, a plugin's, the Context7
  preset). The key being there is the list: `[]` allows none. Arena's and Core Intel's own tools are not in it.

```json
{
  "agent.mode": "ask",
  "permissions": { "deny": ["run_shell(curl *)", "read_file(.env*)"] },
  "tools.sandbox": "on",
  "mcp.allowedServers": ["tickets"]
}
```

A managed value wins over the person's settings, a project's, a variable and a flag. In the settings editor a locked
setting is shown as locked, with the file that holds it; a write to it is refused in words (the file's path and
which setting); a flag asking for something else is said as not used.

What it does not cover:

- It is as strong as the file's own permissions. Where the person using the computer can write the file (or, with
  no file at the system's place, can set the variable), it is a default they chose to keep, not a lock. Make it owned
  by an administrator and not writable by the person.
- A file that does not read as JSON is said at each start and locks nothing (it does not stop a session).
- Only the keys above can be locked. Hooks, other settings and the person's own files are not managed by it.
- It does not stop other programs on the computer, and the sandbox's own limits (see the sandbox notes) stay.

## Command rules

`permissions.deny` with a rule on `run_shell` (`run_shell(rm *)`) refuses a command in every mode. The rule is
compared with each command the line is seen to run, not only with how the line begins. It sees through:

- what starts another program: `env`, `timeout`, `nohup`, `nice`, `xargs`, `sudo`, `command`, `builtin`, `exec`,
  `flock`, `time`, `watch`, `busybox` and others of their kind, one inside another, with their options; `find -exec`,
  `fd -x`; `eval`, `trap`; git's own options before its subcommand (`git -C a push`);
- variables set and redirects before the program (`A=1 rm x`, `>log rm x`), the shell's own words, loops, groups,
  functions and `case` (`if true; then rm x; fi`, `(rm x)`), comments and here-documents beside it;
- how the name is written: `r\m`, `"rm"`, `$'\x72m'`, `/bin/rm`, `RM`, `rm.exe`, cmd.exe's `r^m`;
- what runs inside: `$(…)`, backticks, `<(…)`, the script of `sh -c`, `cmd /c`, `pwsh -Command` and `env -S`, and a
  text given to a shell on the same line (`echo 'rm x' | sh`, `bash <<< 'rm x'`, `bash <(echo 'rm x')`, a
  here-document).

Words that only mention a command are left alone (`echo "rm x"`, `git rm x`, `grep -rn 'rm x' .`). A command nested
more than 8 levels deep, or behind more than 32 such programs, is refused by any rule on `run_shell` that has a
pattern: what it runs is not known.

`permissions.allow` is not read this way. It passes a command only when every part of the line matches as it is
written and nothing runs inside it, so `run_shell(npm test*)` does not pass `env npm test`.

"Always for this session" on a command covers those that start with the same two words (`npm test`, `cargo build`).
Where the words after those decide what is run, deleted or written, it covers only exactly that command, and the
question says so: `find`, `xargs`, `env` and the like, `git -c`, `python -c` (any program given an option first, but
for a few that only read, such as `ls` and `grep`), `rm`, `mv`, `cp`, `curl`, `sed`, `ssh`, `docker run`, `git
checkout`, `git branch`, `git push`, `gh` and others of their kind. A later word that turns an ordinary command into
something else is not covered either (`git diff --output=x`, `make test SHELL=x`, `cargo build --config x`). It is not
offered for a chain, a redirect, a script given to a shell, or a command longer than 300 characters.

What it does not cover:

- A name made only as the line runs: `$X y`, `$(echo rm) y`, `eval "$(echo rm x)"`, `/bin/r? y`, `r{m,} y`, an alias,
  PowerShell's `-EncodedCommand`.
- What a program does itself: a script in a file (also one the line has just written), `make`, `npm run`,
  `python -c "…"`, `awk`'s `system()`, a git alias or hook, `git submodule foreach`, `ssh host "…"`, `docker exec`,
  `npx`, `uv run`.
- Options before the subcommand of a program other than git: `run_shell(npm publish*)` does not refuse
  `npm --prefix a publish`.
- On cmd.exe, a command between two single quotes (`echo it's & rm x & echo it's`): other shells take it for text.
- Another program with the same effect: `run_shell(rm *)` does not refuse `find . -delete`, `unlink x` or
  PowerShell's `del x`.

A deny rule keeps a mistake from happening; it does not hold back a program that means to get past it. The boundary is
the sandbox (`tools.sandbox`): what a command cannot reach or write there, it cannot whatever its line says.

## Hook and plugin scripts

- **A project's hooks** run only after you trust them (`/hooks` shows them, `/hooks trust` trusts them). What you
  trust is the hooks as declared and the content of each script of the project they run, by its SHA-256. `/hooks`
  shows each script with its path and hash. A script that changes asks again, though the declaration did not.
  A script is a file inside the project that a hook's command names: its program (`./hooks/check`) or an argument
  that is a path or ends in a script's extension (`bash scripts/lint.sh`).
- **A plugin's hooks and MCP servers** run only while the plugin is as you trusted it. Enabling a plugin
  (`code-arena plugin enable NAME`, or the Extensions view) trusts it and keeps a hash of its whole folder (every
  file's path and content; `.git` left out). A file changed, added or removed, or the plugin installed again with
  other content, asks again: its hooks and servers wait, and the start says the folder, its hash and the command that
  trusts it. Its skills, commands and sub-agents are text the model reads and are not held back.
- Trust given before this was kept (a plugin enabled earlier, hooks of a project with scripts) is asked once more.
- In the chat page (the browser, and the VS Code extension's view) these two are dialogs: the project's hooks, each with
  the scripts they run and the hash of each, and the plugins not as you trusted them, each with the hash of its folder
  and what it would run. The first and default button is "Not now"; nothing is trusted until you press the button that
  trusts, and what you trust is exactly what was listed. A dialog you put off is not asked again until the list changes.

What it does not cover:

- Your own hooks (in your own `settings.json`) are yours and are not held back.
- Programs outside the project or the plugin (the system's `bash`, `python3`) are not hashed.
- What a script itself runs or reads (a file it sources, a program it downloads) is not hashed; a command a shell
  line builds at run time is not found.
- A project that says a script is at a path through a link out of its folder: the link is not followed.

## Results kept in files

A tool result over 8 MB is kept in a file in `results/` beside the session store, and its session reads it from
there. These files are cleaned up (at most once a day, when a session starts):

- A file no session names is removed once it is a day old.
- A result of a session not used for 30 days is removed; the session still lists it, in words, as taken off the disk.
- Over 4 GiB in the folder, the least recently used are removed first.
- A fork shares its parent's file: it stays until every session that names it has expired.

Only files named as the store names them (`SESSION-rN.txt`, regular files, not links) in that folder are ever
removed. Anything else you keep there, or anywhere, is never touched.

## Copies of files for `/rewind`

What a file held before the agent wrote it is kept in `undo/` beside the session store, in files only you can read (as
your account's other files, on Windows), so that `/rewind` works after a restart. It is never sent anywhere. A file that
may hold secrets, by its name or by what looks like a key in it, is not copied there: its copy is in memory only. The
copies of a session not used for 30 days are removed. What is left out, and the sizes, are in [undo.md](undo.md).

What it does not cover: a secret whose file has an ordinary name and whose text does not look like a key is copied as
any other file is.

## Where API keys are kept

Read from the code, not from your files:

- **The Arena key, and the keys of providers you added** (`code-arena login`, the IDE's providers) are kept as plain
  text in `credentials.json` in the settings folder (`~/.config/code-arena/` on Linux, the system's config folder
  elsewhere). On Linux and macOS the file is mode 0600 in a folder of mode 0700, written to a temporary file and
  renamed. On Windows no permission is set: the file relies on the profile folder (`%APPDATA%`) being yours
  alone. It is not encrypted, and a backup or a copy of the folder carries the keys.
- **A key given by a variable** (`ARENA_API_KEY`, `ANTHROPIC_API_KEY`, …) is used for that run and never written
  to the file.
- **`settings.json`** holds no key. An MCP server's header may name a variable (`${TOKEN}`), which is read from the
  environment; a key typed into a server's `headers` or `env` by hand stays in the file as typed.
- **The system's keyring** (Secret Service through `secret-tool`, the macOS Keychain, Windows Credential Manager) is
  read for the sign-ins of virtual machines and for an optional Context7 key, and holds your sign-ins to MCP servers
  ([mcp-sign-in.md](mcp-sign-in.md)), which are kept nowhere else. It is not used for the Arena key or the providers'
  keys.

The gap: the keys in `credentials.json` are readable by anything running as you. Using the keyring for them needs no
new crate (the program that reaches it is already called for the sign-ins above), but it has not been built: it
adds a process start to each launch, a key passed on a command line is visible to other programs, and it could not
be tried here against a real keyring. The proposal is an opt-in setting that keeps new keys in the keyring first and
falls back to the file, never moving or removing a key already in the file, tested against a fake program.

### What stays on this machine

### The numbers about your use

The speed and usage numbers (time, tokens, tokens a second, the first token, thinking, which tools were slow, what a
session cost) are measured by the program on your machine and kept in the session store beside the chat, as optional
fields of each turn. They are shown to you in the answer's footer, in `/stats`, in `code-arena stats` and in the Metrics
view, and the Metrics view reads them from that store when it is shown.

The program sends them to no server: they are not uploaded to Arena or to anyone, and a model provider is told only
what a request needs (the messages and the settings of the call); the timings are worked out on your side from the
stream and are not part of it. Syncing a chat to Arena, when you turn it on, sends the chat as it did, not these numbers.

One thing to know: when you use the program through a page on another machine, the numbers travel to that page as the
rest of the chat does. That is Code Studio (the page Arena hosts, connected with `code-arena ide --connect`, over
Arena's relay) and a window on an SSH host (over that connection). Without those, the window, the page and the editor
extension are all on this machine.

An export (`code-arena stats --json` or `--csv`) holds numbers, days, model names and a short mark of each project's
folder. It holds no prompt, no answer, no file name and no path (a model served from a file is named by its file name
only). What you do with the file is yours.

The optional usage log (`CODE_ARENA_USAGE_LOG`) is a file on your machine that you name; Code Arena writes its lines there
and sends it nowhere.
