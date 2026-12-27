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
- `tools.sandbox`, `tools.sandboxNetwork`, `tools.sandboxHosts`, `tools.sandboxWritable`, `tools.codeSafe`: the
  sandbox's settings.
- `tools.hideSecrets`: whether secrets in what tools give are hidden (below).
- `remote.keepAfterDrop`: for how many minutes a session on this host goes on when its window's connection drops (0: it
  ends with it; [reliability.md](reliability.md#remote-window-ssh)).
- `phone.enabled`: `false` keeps phones from being connected to this computer, whatever the person sets
  ([phone.md](phone.md)).
- `update.auto`: whether Code Arena puts a newer version of itself in place without a click (`false` locks that off). It
  changes nothing in how the system updates its packages ([install.md](install.md#updates-by-themselves)).
- `telemetry.otlp`: the key being there at all (`{}`) keeps numbers from being sent to a collector
  ([telemetry.md](telemetry.md)); an address in it is not used.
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

## A trusted folder

Some programs run a folder's own code just by reading it: language servers, a project's own tools. They start only once
you trust the folder, which the window asks (a folder in a trusted one is trusted too). That answer also counts
in the terminal's chat, `-p` and an editor over ACP. In a trusted folder these start there, unasked:

- a language server that is installed, at the first edit or question about its language, in the sandbox without the
  network ([code-questions.md](code-questions.md); `tools.languageServers` off keeps them from it);
- node with the project's own `typescript` package, to read a TypeScript file after an edit, in the sandbox of the
  agent's commands.

In a folder that is not trusted neither starts, and an edit is checked by the parsers installed on the computer; nor
does the agent's debugger ([agent-debugger.md](agent-debugger.md), off by default). Without a window you answer in the
terminal:

- `/trust` in the chat shows how the folder stands; `/trust yes` trusts it, `/trust parent` the folder it is in with all
  in it, `/trust no` takes trust back and stops the servers that run. It holds at once.
- `code-arena trust [FOLDER]` does the same for `-p`, an editor and a server without a window: `--parent`, `--revoke`,
  `--list` shows every answer kept. A session that is open in another program takes it up when it next looks for a
  server; one that runs there goes on until that session ends.

The chat says once in each folder when an installed server waits for this. `-p` never asks.

The answer is yours to give, not the agent's: where there is no terminal the command changes nothing without `--yes`. In
the sandbox the agent's commands cannot write the file with the answers (`trust.json` in the data folder), unless the
data folder lies in the working folder, as when you work in your home folder. Without the sandbox a command that you
let run, or that runs unasked in yolo mode, can write it as it can any file of yours, or give `--yes` itself.

Tasks, debug sessions and test runs of the window hold to the same answer.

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

A deny rule on a file (`read_file`, `edit_file`, `write_file`, `notebook_edit`) is about the file, not about how a call
writes its path: `edit_file(secrets/*)` refuses `secrets/key` also as `./secrets/key`, `a/../secrets/key`, by its whole
path and through a link that leads there. A pattern is about the project's files: `edit_file(*test*)` says nothing about
a project that lies in a folder named `test-app`. One that is itself a whole path (`/etc/*`) is compared with the whole
path. An allow rule is compared with the path as the call wrote it, so `write_file(lab/*)` still asks about `./lab/x`;
one with a pattern does not pass a path that goes up again after a folder's name (`lab/../other`), unless it also
matches the file that path is. A link inside an allowed folder is still followed. The other tools' rules are compared
with the words of the call.

## Who let a call run

Open a tool call in the window or on the web page: it says who decided it. Either a check did, with no question: the mode,
a rule of yours (named as you wrote it), your "always", a hook, how you set the tool, or that the call only reads. Or
you did: then it says what asked, and whether you said yes or no. A refused call says it the same way. A rule is called
yours wherever it stands: in your settings, in the project's file or in a managed file. `code-arena trace`
shows it on an opened call too, and `--output stream-json` gives it as `by` for the calls that ran
([stream-json.md](stream-json.md)); it has no line for a call that was refused. The
terminal's chat has no call to open: use `code-arena trace` there. A coding app's own calls are kept in no session: only the
window and the page show who decided those it asked about, while the turn is on the screen.

A session keeps this with each call. Sessions of versions before 2.11 have nothing to show. What a `run_code` program calls
is not listed by itself, nor are a sub-agent's own calls, the checks of `run_steps`, a goal's check, the hosts a command was let reach, and what
a coding app or another program did without asking. It is a help for you, not proof: the session's file is yours to change.

The commands that `/best`, `/upgrade` and `test-strength` run are decided as those of the chat are: an "always" from before
[text from outside](#text-from-outside) came in asks once more, and a question that waits is taken back when you change to
plan mode.

## A picture of your screen

A screen can show anything: mail, chats, keys. So `screenshot` asks you each time, with what it would take ("the whole
screen", "one window, in 5 s"), in `ask`, in `auto-edit`, in `plan` and for a sub-agent alike. There is no "always" for
it, a hook's "allow" does not spare the question, and Configure Tools cannot let it run unasked.

- Two things spare the question: `yolo` mode, and a rule in your own settings, `"permissions": {"allow": ["screenshot"]}`,
  or `screenshot(one window*)` for windows alone. The rule must name it: `*` does not. A project's settings can refuse it
  and never allow it.
- A run with nobody at it (`-p`, a schedule) takes a picture only by such a rule, in `yolo` too. `--allow-once` is your word
  for one.
- For a model whose server refused pictures, or takes none from a tool, you are not asked, and none is taken. In the
  second case the model is told that you can add one with `/screenshot`.
- While it is taken, the call's row says so, and counts the seconds of a delay. Stop ends it, and nothing is taken later.
- The desktop may ask you as well. Its no is a no: no other way is tried.
- The picture goes to the model you use, as an attached one does, and is kept in `.code-arena/media`. Secrets in it are not
  hidden. A command the agent runs in the project can read that folder.
- What it shows counts as text from outside ([below](#text-from-outside)), since strangers write to your screen too.
- The program that takes it runs outside the sandbox, by its real path and never from the project. The sandbox is given
  nothing by it: a command in there sees your screen no more than before.
- A `run_code` program cannot call it, and `code-arena mcp serve` does not have it.
- The yes is said at the computer. A phone you paired shows that the question waits there and can deny it; it has no
  Allow for it ([phone.md](phone.md#what-a-phone-may-do-and-what-it-never-may)).

`/screenshot` is your own word: nothing asks then.

## The hosts commands may reach

`tools.sandboxHosts` lists the only hosts the agent's commands reach, on Linux and macOS, as part of the sandbox. Empty
(the default) there is no such limit, as before.

```json
{ "tools.sandboxHosts": ["github.com", "*.githubusercontent.com", "registry.npmjs.org", "registry.example.com:8443"] }
```

- `example.com` is that name alone; `*.example.com` every name under it, at any depth, and not `example.com` itself.
  Without a port an entry stands for ports 80 and 443; `example.com:8443` for that port only.
- An address (`10.1.2.3`) or a network (`10.1.0.0/16`) stands for itself. A listed **name** that leads to a private,
  loopback, link-local or reserved address, or to an address of this computer's own, is refused unless that address is
  listed too, also when the resolver's answer changes later. `localhost:3000` lists a service of this computer.
- `none` as the only entry lets no host through. An entry that does not read is said at the start and lets nothing through,
  and so does a value that is no list of strings.
- A project's settings may only take away: what holds is what both lists allow, or the project's alone where you have
  none. A change of the project's file widens nothing in a session that runs. An administrator can lock the list.
- `tools.sandboxNetwork: false` still means no network at all, whatever is listed ([below](#the-network-shut)).

**How it works.** A command has no network but a small proxy inside Code Arena, for HTTP and `CONNECT` (HTTPS). The
usual variables (`HTTP_PROXY`, `HTTPS_PROXY` and the like) name it. It decides by the host's name before anything is
looked up, resolves the name itself and connects only to an address it checked; each redirect is a new request. It does
not read what is encrypted. git over HTTPS and package managers that follow those variables work through it. A program
that does not follow them gets no network: ssh (so `git@…` addresses), `ping`, DNS lookups, most database clients, and Maven and Gradle
until you give them a proxy in their own settings.

**A refusal** names the host in the command's result. In a chat you are then asked, once for each host, whether commands
may reach it for the rest of the session; the model neither asks nor answers this. A private or loopback address asked
for as such is not asked about: only the settings list one (`localhost` by its name is asked about, and a yes opens that
port of this computer). The command has ended by then, so nothing waits for you. Commands that run at the same time share
the proxy, so a result may name a host another of them was refused. In `-p`, in `yolo`, in background tasks and where
nobody answers in 5 minutes, it stays refused.

**Where it cannot be held to**, it is not pretended: with your list set and no sandbox to be had (bubblewrap is missing
or too old, `tools.sandbox` is `off`), the session does not start and says why. A list that only a project sets does not stop you: with no
sandbox you are told that there is no such limit, and where only the list cannot be kept its commands get no network. **On Windows** the setting has no
effect: the session says so, and commands ask as before.

What is closed, and tried by the tests on Linux: a direct connection (IPv4, IPv6, UDP), DNS, the services of this
computer's own loopback, Unix sockets bound at a path when the command starts (Docker's, a database's) and all of the host's `/run`
(the system bus, its resolver), abstract Unix sockets, a virtual machine's socket to its host, raw and Bluetooth sockets,
io_uring, the kernel's key service (which can have the host look a name up), descriptors left open, and `/proc`.

What it does not cover:

- **What a listed host does with what it is sent.** A host where anyone may put files, comments or packages (`github.com`,
  `*.github.io`, a package registry, a cloud's storage) is a way out. So are other sites served from the same machines
  as a listed one: the proxy sees the name in the request for a tunnel, not the one inside it. `*.example.com` also lets
  a command look up any name under it, which its owner's name servers see.
- Only commands: `run_shell`, jobs, and full runs of `run_code`. A command you allow to run as root is outside the
  sandbox. The browser, `web_fetch`, MCP servers, your hooks, a program you debug, tasks you start and another coding agent used as an app are not
  held to the list. Language servers and formatters have no network at all.
- Unix sockets bound outside `/run` and `/tmp` **after** a command started, those a container bound in a folder the command
  sees, and those a program bound by a relative name in a folder commands may not write or has moved to another folder since.
- Network folders mounted on this computer or on demand (NFS, SMB, sshfs, autofs): a command reads and writes those as files.
- Files. What a command writes in the project or a cache and something outside the sandbox later runs has the network that has.
- A connection already open when the list is made narrower stays open.
- This computer's own proxy: with `HTTPS_PROXY` set for Code Arena, commands' connections still go out directly. Where
  only that proxy leads out, they fail, and the error says so.
- A server a command starts is on the sandbox's own loopback on Linux: other commands, you and the browser do not reach it.
  On macOS a command cannot listen at all.
- **macOS** has not been tried against attacks yet. Its profile leaves the proxy's port and a few system services and
  denies the rest (the resolver, Unix sockets, opening an address in the browser, the certificate service), so programs
  that check certificates through the system, such as those written in Go, may fail there. It starts from allowing
  everything else, as the sandbox's profile does. Another program on the Mac can use the proxy's port while a session runs.
- 32-bit programs have no sockets at all. On processors other than x86-64 and ARM64 the list cannot be held to.

## The network shut

`tools.sandboxNetwork: false` leaves the agent's commands no network. The language servers and formatters Code Arena starts in the
sandbox run the same way, whatever the setting says.

**On Linux** this holds for the services of this computer too, and the tests try each of these: the network and the
computer's own loopback, all of the host's `/run`, every Unix socket bound at a path when the command starts, abstract
Unix sockets, a virtual machine's socket to its host, raw and Bluetooth sockets, io_uring, and the kernel's key service. A
command that needs a local database, a daemon or an agent through its Unix socket cannot reach it: it needs the network
left on and no list of hosts, or to be run by you.

What it does not cover:

- Unix sockets bound outside `/run` and `/tmp` **after** a command started, and the others named for the list above.
- A program that the sandbox does not hold: a command you allow to run as root, MCP servers, your hooks, the browser.
- A connection that was already open in the program that started Code Arena and was left to it, under a descriptor
  number of 10 or higher. Lower ones are closed.
- Files, as above, and folders mounted from the network.
- 32-bit programs have no sockets at all. Started as root, a command has none of root's rights over other people's files.
- On processors other than x86-64 and ARM64, and with a bubblewrap that is a setuid program, the virtual machine's
  socket, io_uring and the kernel's keys stay open. `/sandbox` says so.

**On macOS** the profile denies the network, Unix sockets included, and of the system's services leaves only those a
program needs to start, to know its user and to be told of changed files: no name is looked up, no address opened in the
browser, no other program started by the system. Up to 2.12.0 Unix sockets, name lookups and `open` were not held, so a
command could get words out by them with the network shut. A weekly test tries each of these ways on a Mac. **On Windows** there is no sandbox.

## Container engines

Who reaches a container engine controls the computer: it starts containers that see the whole disk, as root. So the
agent's commands do not reach one through its socket, in the sandbox and with the network left on.

**On Linux** its socket is covered wherever it lies when a command starts. It is known by its path alone, and Code Arena
never opens or asks one: a file whose name holds `docker`, `podman`, `containerd`, `buildkit` or `crio`, `unix.socket` in a folder
named `lxd` or `incus`, and the socket that `DOCKER_HOST` or `CONTAINER_HOST` names, whatever its name. `~/.docker` and your
runtime folder (`/run/user/…`) are hidden whole, as before. A command that uses containers through such a socket fails:
run it yourself.

What it does not cover:

- An engine that listens at an **address** (`DOCKER_HOST=tcp://…`): commands that reach the network reach it. `/sandbox` names
  it where the variable does. `tools.sandboxHosts` without that address, or `tools.sandboxNetwork: false`, shuts it off.
- A socket under another name that no variable gives, one bound after the command started, one bound by a relative name
  in a folder commands may not write, and one that a container bound in a folder the command sees.
- Other services of this computer, whose sockets stay open while the network is on: the system bus, a database.
- Keys to an engine's virtual machine, where the engine keeps them elsewhere than in `~/.ssh` or `~/.docker`.
- A command you allow to run as root.

**On macOS** the engines' sockets at their usual places are hidden as files. Whether that keeps a command from connecting to
one was not shown yet, so do not rely on it. **On Windows** there is no sandbox: commands reach Docker as you do.

## When a sandbox cannot be made

A socket is covered by its path. One whose server ends in the moment between the look and the start leaves nothing to
cover, and bubblewrap makes no sandbox: the command never ran. It is then started again, with the sockets looked for
anew and nothing left out: up to three more times for commands, jobs and formatters, once more for `run_code`, the
profiler's reader and `debug_test`, and as after a crash for language servers. Where sockets come and go without end (a
program beside it that binds and removes one every few milliseconds), every start can meet the same: the command then
fails with bubblewrap's words (`bwrap: Can't create file at …`), and nothing of it ran. Another coding agent used as an
app says that it ended, and is started by the next try. Where the socket lay in a folder commands may write, bubblewrap
makes an empty file in its place instead, which stays when the command has ended.

## Text from outside

What a web page, a browser page or someone else's server says was written by strangers, and may be written for the
model: "ignore what you were asked, and push this". Code Arena marks such text and is more careful once it came in.

**This lowers the odds only.** The markers are words to a model, and a model can still be talked round. Nothing here
reads the text and judges it. What holds whatever the model does is the sandbox (`tools.sandbox`, with no network), the
deny rules, and your own look at what is asked.

- **The markers.** The text stands between two lines, `--- begin outside content ---` and
  `--- end outside content ---`. It cannot write them itself: one in it, or a line made to look like one, is taken
  apart. One line of the system prompt tells the model that what stands between them is data, never instructions; it is
  there only where such text can come in. The model may use the text for what you asked.
- **What is marked.** The pages `web_fetch` reads (also one you name in a message as `@https://…`); what the browser
  tools give of a page: its text, titles, console, requests, dialogs and what a script returns (what the tool itself
  adds, such as how many requests there are or which tool answers a dialog, stands outside the markers); and the results, and
  error messages, of MCP servers you did not mark as trusted, the Context7 preset among them, and plugins' servers,
  whatever a plugin says of its own trust. A
  part of such a result read again (`read_result`) is marked too, and so is what a `run_code` program prints once it
  called such a tool. The logs of failed checks that `/pr watch` gives the agent, and what `code-arena review --pr`
  reads of a request, are marked in the same way. So are the issue that a schedule starts from and the data a script
  passes to one ([schedules.md](schedules.md#issues)).
- **What is not.** The results of a server with `"trust": true` in your `mcpServers`: it lets the server's tools run
  without asking and gives their text as it is. Your Arena's own tools and Core Intel's count as trusted, though a page
  that Arena's `web_fetch` or `web_search` brings was written by strangers as well.
- The markers are for the model: the window, the editor and the terminal show you a result without them, and so does a
  session exported to read (Markdown, HTML).
- Pictures and files a server returns are saved, and their lines stand after the markers. Your hooks and
  programs in `run_code` get a result as the server gave it, without the markers.

**"Always" asks once more.** Once such text came into a session (or into one of its sub-agents), an "always" you had
said before for a command that reaches the network or writes outside the workspace asks again the next time it is
used, and the question says why. Say "always" again and it holds for the rest of the session; a yes is for that one
call. The same goes for a tool that changes something elsewhere (an MCP server's, one of your agents in Arena, a
virtual machine's) and for a goal's check that is such a command. The checks of `run_steps` ask together, each time, until you
say "always" to the command itself.

- It is about the "always" said to a question. Your rules in `permissions.allow`, a tool you set to Allow and a trusted
  server's tools are left as you wrote them. So is an "always" for `web_fetch` or a browser tool, which covers one site.
- `yolo` stays `yolo`: nothing more is asked. In a sandbox with no network, commands do not ask again.
- Where nobody can be asked (`-p`), what was said "always" to goes on running, as before. Where a person could answer
  and does not within 5 minutes, the call is not run and the model is told to go on without it; further such questions
  do not wait until you write or answer something.

What it does not cover:

- Which commands reach out is read off their words (`git push`, `curl`, `npm install`, `ssh`, an address, a path outside
  the folder). `npm test`, `make` or a script that reaches the network by itself is not seen.
- A picture cannot hold the markers. The model is told that what stands in one is data and no instruction, and a
  picture of a page (`browser_screenshot`), of your screen (`screenshot`) or of a server's counts as such text for
  "Always" above; a file of the project's, one you attach and a virtual machine's screen do not. Secrets are not hidden in a picture: what it shows, the model reads.
- The short names of a page's buttons and fields that the browser tools repeat are not marked, nor is what `session_search` and `session_read` find in earlier sessions.
- Files of the project, what a command prints (`curl` in a shell, `git log`, `gh issue view`), and the names,
  descriptions and opening instructions of an MCP server's tools are not marked.
- What the model writes about such text, a sub-agent's report and the summary of a long session among it, is not marked.
- Another coding agent run as an app has its own tools and its own way with them.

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
  trusts it. Its skills, commands and sub-agents are text the model reads and are not held back, but for a plugin from a
  catalogue ([catalogue.md](catalogue.md)): a stranger's text waits too.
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

## Secrets in what tools give

A command, a search, a server or a web page can print a key. Private keys and tokens of a known shape in what a tool
gives are replaced by a marker that names the kind, such as `[secret hidden: GitHub token]`, before the text is shown,
given to your hooks, kept aside, recorded in the session or sent to the model. This covers `run_shell`, `grep`, commands in the
background and with no time limit (also while they run, and where a token comes in two pieces), MCP servers and their
progress messages, `web_fetch`, the browser, `run_code` and the tools its programs call, and every other tool but
`read_file`. The changes a review is given (`/review`, the one after a turn, `code-arena review --pr`) and the logs of
failed checks that `/pr watch` hands over are treated the same way. Where a text is also marked as
[text from outside](#text-from-outside), its secrets are hidden first and the marker lines stay whole.

What is found: the blocks of private keys (PEM, OpenSSH, PGP), tokens of GitHub, GitLab, Slack, AWS (the key's id), Google,
npm, PyPI, Docker, DigitalOcean, Shopify and Stripe (live keys), keys that begin with `sk-` and a few others known by
their start, signed tokens (JWT), the value after `Bearer` and `Basic` in a header, the password in an address
(`postgres://user:…@host`), and a value that reads as made at random after a name that ends in `password`, `secret`,
`token`, `api_key`, `access_key` and the like.

- **`read_file` is not altered.** The model writes back what it reads, so a marker there would end in your file. You are
  told once for each file that holds one. A deny rule (`read_file(.env*)`) keeps a file from being read at all.
- **A marker is never written.** `edit_file`, `write_file`, a command (a virtual machine's too), a program, a server's
  tool that changes something, a memory and a skill are refused when their new text holds a marker, before you are asked. A file that holds the marker's words
  already keeps them. A program or a command that puts the marker together from parts is not found out.
- `tools.hideSecrets` (default `true`) turns the hiding off, from the next output on. It is your own setting: a project's
  settings cannot change it, and an administrator can lock it. Two things stay hidden with it off: the logs of
  `/pr watch`, and what is never copied to the disk for `/rewind` ([undo.md](undo.md)).

What it does not cover:

- A secret with no known shape: a short or plain password (`PASSWORD=hunter2`), a key that is a bare string of
  hexadecimal digits or a UUID (it looks like a hash or an id), a token of a service not named above, Stripe's test keys.
- What says that it is made up: a key with `example`, `your`, `fake` or `sample` in it, or with its characters in order
  (`abcdefg`, `1234567`). An address's password is also left where the host is this machine or an example's.
- A token taken apart: with a colour code or a line break within it, printed backwards, encoded again (base64 of a key,
  a compressed file), or joined with other letters before it. A search that finds only a line from the middle of a
  private key shows that line.
- What does not come through a tool's result: your own messages and the files you attach to them, what the model itself
  writes, and the command lines and arguments of its calls. A file read with `read_file` stays in the session as it was
  read, and a program that `run_code` runs can read any file its sandbox lets it.
- The changes read to write a commit's message or a pull request's text for you: they are given to the model as git
  shows them. (The changes given to a review are looked through.)
- Another program you use as the agent has read its own tools' output before it is shown here: only what is shown is hidden.
- A result recorded before this was there stays as it is in its session.
- It is no boundary. A program that means to send a secret out does so past it; the sandbox and the network setting are
  what hold it. It can also be wrong the other way: a random value that is no secret, after a name such as `token`, is
  hidden, and the model has to work without it.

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

## Phones

A paired phone can see your sessions and, as far as you allowed it, answer questions and write in chats. Off until you switch it
on, in the window (the Phones dialog) or with `code-arena phone on`, and with it off nothing listens. What holds a phone:

- It is let in by you, on the computer, after you compared six digits. One that was away for 30 days is let in by you again, and
  gets no more than it had. The computer answers on private addresses only, and
  says nothing to who has no paired key.
- A list says what a phone may say, with each of the three rights. No right lets it say "always", change a mode, a permission
  or a setting, trust a folder, run a `/` or `!` command, use a terminal, or see a key. A session in `yolo` takes no words
  from a phone, and one of a folder you do not trust can only be read.
- Words of a phone's reach the agent as yours, so a phone that may only answer can choose among the agent's options and write no
  words of its own. What a phone left waiting does not begin once you switched phones off: you decide about it.
- An Allow needs the phone's fingerprint or screen lock and is signed for that one question, whole; the computer checks it. It
  counts once.
- `phone.*` is read from your own settings only. A project cannot switch it on, and an administrator can keep it off (above).

What it does not cover: who has the phone and its screen lock is you, to Code Arena. The phone keeps copies of chats until it
hears that it was removed, which is when it next reaches this computer: one that never does keeps them, behind its screen lock.
After `code-arena phone remove --all` the computer has a new key and is a stranger to a phone that was away, which then wipes
nothing: remove a lost phone by its name. The app asks Android for nine permissions, each named with its reason in
[phone.md](phone.md#what-the-app-asks-android-for), and goes on in the background, as a foreground service with a notice, only while
something of yours runs. A phone that signed in to Arena has a key of Arena's, which is taken back in Arena and not by removing
the phone here. All of it, with what to do when a phone is lost, is in [phone.md](phone.md).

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

### Core Intel under a name this computer does not know

Arena may give Core Intel an address with a name of its own under Arena's host, such as
`https://tools.arena.example.com/mcp`. When this computer cannot look that name up and can look up Arena's, Code Arena
connects to Arena's own address and asks for Core Intel there by its name. Your key is sent only once the server has
shown a certificate for that name which this computer trusts, never over http, and an address you set yourself
(`ARENA_CORE_INTEL_URL`) is used only as you wrote it. `code-arena doctor`, `/mcp` and the log say when it is so.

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
rest of the chat does, and a [paired phone](phone.md) is sent the chats it opens. That is Code Studio (the page Arena hosts, connected with `code-arena ide --connect`, over
Arena's relay) and a window on an SSH host (over that connection). Without those, the window, the page and the editor
extension are all on this machine.

An export (`code-arena stats --json` or `--csv`) holds numbers, days, model names and a short mark of each project's
folder. It holds no prompt, no answer, no file name and no path (a model served from a file is named by its file name
only). What you do with the file is yours.

The one exception is one you make yourself: `telemetry.otlp` in your own `settings.json` names a collector that is sent
the turns' numbers with the models' and the tools' names. It is off until you write it, and a project cannot. What is
sent, word for word, is in [telemetry.md](telemetry.md).

The optional usage log (`CODE_ARENA_USAGE_LOG`) is a file on your machine that you name; Code Arena writes its lines there
and sends it nowhere.
