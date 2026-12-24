# run_code's safe mode

`run_code` runs Python in the chat's own interpreter. A run is **safe** unless the call says `safe: false` (a
**full** run). `tools.codeSafe` (default `true`, the person's own setting: a project's settings cannot turn it
off) sets which one a call gets when it does not say.

Safe and full runs each have their own interpreter: what one defines the other does not see.

## What a safe run is

- **No network.** No connection, not even to this machine's own ports, and no name lookups. A Unix socket it
  could see in a readable folder (a project's own Docker or dev server's socket, a tool's) is covered when its
  interpreter starts, as a hidden file is, so connecting to it is refused; one made after that is not (see below).
- **No namespaces of its own.** Its programs cannot make user namespaces (bubblewrap's `--disable-userns`, which
  needs bubblewrap 0.8), so they cannot mount anything, a tmpfs that no limit of its holds among them.
- **Writes only in its scratch folder.** Each session has one, made on disk in Code Arena's data folder at the
  first safe run (`safe/code-arena-safe-…/work`, the system's temporary folder when there is no data folder) and
  removed when the session ends. The session holds a lock on it while it lives; one a session left behind (a crash,
  or a stop by a signal) is removed at the next session's first safe run. It is the run's working folder, its home
  (`HOME`), its temporary folder (`TMPDIR`) and where its plots are made.
- **Its shared memory is its own.** On Linux `/dev/shm` is a tmpfs made anew for each interpreter, of at most
  256 MiB (the kernel holds it to that). Where bubblewrap is too old to size one (before 0.7), `/dev/shm` is an
  empty folder it cannot write. System V's shared memory, message queues and semaphores are refused (a seccomp
  filter, on x86-64 and ARM64): no limit holds them, and what they hold outlives the processes that made it. A
  call of another ABI than the machine's own (32-bit, x32) ends the process that makes it.
- **At most 1 GiB in its scratch folder.** What the folder holds, with what the interpreter's processes hold open
  of files deleted from it (and `memfd`s), is looked at every half second for as long as the interpreter lives,
  between calls too (a thread or a process the run left goes on writing). Past 1 GiB the interpreter is stopped
  whole and the folder emptied, and the result says so; the next call starts a new interpreter in the empty
  folder. A folder found over 1 GiB when a call begins is emptied the same way. This is a watch, not a quota: no
  unprivileged program can set a disk quota, so a run may pass the limit by what it writes in half a second
  before it is stopped (at most 100 MiB a file), and what it maps of a deleted file without holding it open is
  not counted (its memory limit bounds it). A living process of it that hides what it holds open from Code Arena
  (it makes itself undumpable, `prctl(PR_SET_DUMPABLE, 0)`, which a process it forks keeps until it runs another
  program) is taken as over the limit at the first look that finds it: the interpreter is stopped whole the same
  way. A process that is ending (it has let its memory go) or a zombie hides nothing. So is a folder in the
  scratch folder that the run closes (takes away the permission to list it, or to look at what it lists), or
  nests deeper than a path can name, whose size cannot be told. Code Arena empties and removes the scratch folder
  however deep it goes, giving each closed folder back to the person before it lists it, and never following a
  link a process of the run still ending may put in a folder's place; a call's result says if some of it could
  not be removed (it is tried again).
- **Its plots are kept in the project, as a full run's are.** Code Arena copies each one into `.code-arena/plots`
  (also in plan mode) and the result names it there: only a PNG of at most 20 MiB that really is in the scratch
  folder, never a link out of it, nor a pipe it names (Code Arena never waits on one). The file read is the one
  still at that path once it is read, so a process the run left cannot swap a folder of the path for a link meanwhile.
  Each file is kept once however often the run names it, at most 20 plots and 100 MiB a run and 500 MiB a
  session (past that none is kept, and the result says so), and none is written where the project's
  `.code-arena` or `.code-arena/plots` is a link (a repository could ship one).
- **What it prints costs Code Arena little.** A line is read in pieces of at most 1 MiB, so a run that prints
  without ever ending a line is cut as any long output is, without Code Arena holding all of it.
- **Reads the project read-only, and the interpreter's own files.** That is the system's folders (`/usr`, `/etc`,
  `/opt`, …), the project's virtual environment and the Python it was made from. Those last two are named by the
  project's own files (`.venv/pyvenv.cfg`'s `home`, the link `.venv/bin/python`), so each is read only where it is a
  real Python installation (`bin/python…` and `lib/python…` in it) that is not the home folder, holds none of the
  secrets below and lies in none of them, but for a Python in the stores of uv, pyenv, mise, asdf and pipenv, and
  Poetry's environments (`~/.local/share/uv/python`, `~/.pyenv/versions`, `~/.cache/pypoetry/virtualenvs`, …),
  which is read while the rest of `~/.local/share` and `~/.cache` stays hidden. Nothing else of the home folder is there.
- **Never the person's secrets.** These stay hidden even where the project is the home folder or holds them:
  `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.kube`, `~/.docker`, `~/.config` (every program's settings,
  `gh`, `gcloud`, browsers' and editors' among them), `~/.qwen`, `~/.local/share` and `~/.local/state`
  (keyrings), `~/.cache` (tools keep tokens there: Hugging Face's), `~/.mozilla`, `~/.netrc`, `~/.git-credentials`, `~/.npmrc`, `~/.pypirc`, Cargo's credentials,
  password stores, shells' histories, the dot-named JSON files in the home folder, Code Arena's own settings and
  data folders, the person's runtime folder and Docker's and Podman's sockets at their usual places (elsewhere they are
  covered as any socket in a readable folder is); on macOS also the keychains,
  `~/Library/Application Support`, `~/Library/Caches`, cookies, Mail, Messages and Safari.
- **No keys in its variables.** It gets only the locale's and the terminal's (`LANG`, `LC_*`, `TZ`, `TERM`) and,
  on Windows, what Python needs to start; never one whose name holds `KEY`, `TOKEN`, `SECRET`, `PASSW`,
  `CREDENTIAL`, `AUTH`, `COOKIE`, `SESSION` or `PRIVATE`. Python starts isolated (`-I`: no user site folder,
  no `PYTHONPATH`).
- **No tools.** There is no `import arena`, and a tool call it makes anyway is refused. A full run calls them.
- **Limits.** At most 1 GiB of address space and 120 s of CPU for each process (so 64 processes may hold 64 GiB
  between them), files of 100 MiB, 64 processes and 256 open files. The tool's description names the limits in
  force. Settings may only lower them (`tools.codeMemoryMb`, `tools.codeCpuSeconds`,
  `tools.codeFileMb`, `tools.codeProcesses`, `tools.codeOpenFiles`): a value above the default is refused, and a
  project's settings can lower the person's but never raise them. A lower limit the system already holds Code
  Arena to stays. The CPU time is the interpreter's over all the calls it serves, so a new one starts once it is
  used up.
- **Stopped whole.** On its time limit (`timeout_seconds`, 120 s by default), when the turn is stopped and when
  the session ends, the interpreter is stopped with everything it started.

## How it asks

On Linux a safe run is contained, so:

- in ask mode it asks, and **Always** is offered ("no more questions for run_code in safe mode"). That answer
  never covers a full run;
- in auto-edit mode it runs without asking;
- in plan mode it runs (it cannot change the project);
- in yolo mode it runs, as every call does.

A kept deny rule, Configure Tools' **Ask** and the hooks hold as for any call. A PreToolUse hook sees `safe` in
`tool_input` as the call runs: the person's default is put in before the hook is asked (and again after a hook
changes the call). A rule's pattern is matched
against the program (`run_code(import os*)`) and against what follows the mark (`run_code((fresh)*)`). A pattern
that begins with a mark (`run_code([safe] *)`, `run_code([full]*)`) is matched against the subject whole, mark
first: an allow rule for safe runs never passes a full run whose program begins `[safe] ` (which is valid Python).
A deny rule's pattern is also tried against the subject whole.

**A deny rule for reading files makes a safe run ask.** A safe run reads the whole project, so where a kept rule
denies `read_file`, `grep`, `glob`, `list_dir` or the code tools (`code_search`, `code_outline`, `code_symbol`)
(`read_file(.env*)`, say), it would read what the rule keeps from the model. Any deny rule on `run_shell` or `git`
counts too, whatever its pattern (`run_shell(cat .env*)`, `git(show*)`, but also `git(push*)`): a safe run's program
can read what such a command would, and which rules keep files from being read cannot be told from a pattern. There
a safe run asks in every mode but yolo, **Always** is not offered, and plan mode refuses it.

**Where it cannot be contained it is refused before it is asked:** on Linux without bubblewrap, a safe run is
refused at once, with how to install it; the person is not asked first.

On macOS and Windows a safe run asks as a full run does (in plan mode it is refused).

A full run asks as a command does. In plan mode it is refused.

In the thread, a call is marked `[safe]` or `[full]` by how it ran, refused or denied calls too: the session keeps
it with the call's result when its turn ends, and a thread read back after a start marks the call from that. A call
kept before that was is marked `[safe]` only where its result ends as a safe run's does, and else has no mark.

## On each system

| | Linux | macOS | Windows |
|---|---|---|---|
| How | bubblewrap, in its own user, network, process, IPC and UTS namespaces, making none of its own, with no System V IPC | `sandbox-exec` with a profile of its own | a Job Object |
| Network | none | none | **not guarded** |
| Writes | the scratch folder only | the scratch folder only (and `/dev/null`, `/dev/tty`) | **not guarded** |
| Reads | the system, the project, the interpreter | everything but the home folders, other disks and the temporary folders, besides the project and the interpreter | **not guarded** |
| Secrets | hidden | denied | **not guarded** |
| Memory | each process's address space | **not held** (macOS ignores it) | the whole job's memory |
| CPU, files, processes | each process's CPU, file size, processes in its namespace, open files | each process's CPU, file size, open files; processes counted over all the person's, so held only roughly: theirs when the interpreter starts and its own 64, while theirs may come and go | the whole job's CPU, processes at once |
| Stopped whole | its process namespace ends with it | its process group (a process that leaves the group with `setsid` is not stopped) | every process in the job |
| Scratch folder's size | at most 1 GiB, with deleted files held open | at most 1 GiB | at most 1 GiB (but it may write anywhere) |
| Shared memory | a tmpfs of its own, at most 256 MiB | the system's | the system's |
| Asks | as a contained run | **as a full run** | **as a full run** |

**Linux needs bubblewrap 0.8 or newer.** Where it is not installed, is older (it cannot keep the sandbox's
programs from making user namespaces), or cannot make the safe sandbox with its own user and network namespaces
(some containers do not allow them, nor Ubuntu 24.04's AppArmor where
`kernel.apparmor_restrict_unprivileged_userns` is 1 and bubblewrap has no profile of its own), a safe run is
refused and says how to install it (`sudo apt install bubblewrap`, `sudo dnf install bubblewrap`,
`sudo pacman -S bubblewrap`, `sudo zypper install bubblewrap`). It never runs unguarded instead. Each safe run
looks again until one can be made, so installing it needs no restart.

**Windows has no file or network isolation.** A safe run there is only held to its limits: it can read and
write what the person can and reach the network. Its result says so, and it asks first as a full run does.

## What it does not guard

- **What it reads reaches the model.** The project is readable, `.env` files and `.git/config` among them, and
  what a run prints goes to the model and its provider. A secret kept in the project is not hidden.
- **The project's own code runs.** A safe run imports the project's modules; they run under the same limits.
- **A Unix socket made after its interpreter started, or bound by a relative name deeper in.** Sockets in the
  folders it reads are covered when the interpreter starts (Linux lists them in `/proc/net/unix`); one a server
  binds there later, while the interpreter lives, can be connected to until the next interpreter. One bound by a
  name relative to its server's working folder is listed by that name, so it is looked for in each folder the run
  reads: one bound so in a folder deeper than those (`sockets/app.sock` by a server working in the project's
  `tmp`) is not covered. Sockets in another network namespace (a container's) are not listed, nor covered, where
  their folder is readable. On macOS the profile denies every network operation, which Apple's sandbox applies to
  Unix sockets too (not yet tried on a Mac).
- **macOS's sandbox is Apple's deprecated `sandbox-exec`, and it is not a boundary yet.** Its profile starts from
  allowing everything and denies the network, writes, the home folders' reads and a few services; it has not been
  tried against attacks on a Mac. LaunchServices and Apple Events stay open, so `open`, `open -a` or `osascript`
  could start a program outside the sandbox, with the network and the person's files. That is why a safe run asks
  there as a full run does.
- **CPU time is not wall time.** A program that waits uses none; its time limit stops it.
