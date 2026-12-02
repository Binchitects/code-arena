# run_code's safe mode

`run_code` runs Python in the chat's own interpreter. A run is **safe** unless the call says `safe: false` (a
**full** run). `tools.codeSafe` (default `true`, the person's own setting: a project's settings cannot turn it
off) sets which one a call gets when it does not say.

Safe and full runs each have their own interpreter: what one defines the other does not see.

## What a safe run is

- **No network.** No connection, not even to this machine's own ports, and no name lookups.
- **Writes only in its scratch folder.** Each session has one, made on disk in Code Arena's data folder at the
  first safe run (`safe/code-arena-safe-…/work`, the system's temporary folder when there is no data folder) and
  removed when the session ends; one a session left behind (it did not end: a crash) stays there until removed by
  hand. It is the run's working folder, its home (`HOME`), its temporary folder (`TMPDIR`) and where its plots are
  made. Its shared memory (`/dev/shm` on Linux) is a folder beside it that the run cannot see the rest of, so a run
  cannot put a link in its place for the next interpreter to be given.
- **At most 1 GiB in its scratch folder.** The scratch folder and the shared memory together: a run that grows them
  past it (or past what they held when it began, when that was more) is stopped whole, and its result says so. They
  are looked at every half second, so a run may pass the limit by what it writes in that time.
- **Its plots are kept in the project, as a full run's are.** Code Arena copies each one into `.code-arena/plots`
  (also in plan mode) and the result names it there: only a PNG of at most 20 MiB that really is in the scratch
  folder, never a link out of it, nor a pipe it names (Code Arena never waits on one). The file read is the one
  still at that path once it is read, so a process the run left cannot swap a folder of the path for a link meanwhile.
- **Reads the project read-only, and the interpreter's own files.** That is the system's folders (`/usr`, `/etc`,
  `/opt`, …), the project's virtual environment and the Python it was made from. Those last two are named by the
  project's own files (`.venv/pyvenv.cfg`'s `home`, the link `.venv/bin/python`), so each is read only where it is a
  real Python installation (`bin/python…` and `lib/python…` in it) that is not the home folder, holds none of the
  secrets below and lies in none of them, but for a Python in the stores of uv, pyenv, mise, asdf and pipenv
  (`~/.local/share/uv/python`, `~/.pyenv/versions`, …), which is read while the rest of `~/.local/share` stays
  hidden. Nothing else of the home folder is there.
- **Never the person's secrets.** These stay hidden even where the project is the home folder or holds them:
  `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.kube`, `~/.docker`, `~/.config` (every program's settings,
  `gh`, `gcloud`, browsers' and editors' among them), `~/.qwen`, `~/.local/share` and `~/.local/state`
  (keyrings), `~/.mozilla`, `~/.netrc`, `~/.git-credentials`, `~/.npmrc`, `~/.pypirc`, Cargo's credentials,
  password stores, shells' histories, the dot-named JSON files in the home folder, Code Arena's own settings and
  data folders, the person's runtime folder and Docker's and Podman's sockets; on macOS also the keychains,
  `~/Library/Application Support`, cookies, Mail, Messages and Safari.
- **No keys in its variables.** It gets only the locale's and the terminal's (`LANG`, `LC_*`, `TZ`, `TERM`) and,
  on Windows, what Python needs to start; never one whose name holds `KEY`, `TOKEN`, `SECRET`, `PASSW`,
  `CREDENTIAL`, `AUTH`, `COOKIE`, `SESSION` or `PRIVATE`. Python starts isolated (`-I`: no user site folder,
  no `PYTHONPATH`).
- **No tools.** There is no `import arena`, and a tool call it makes anyway is refused. A full run calls them.
- **Limits.** At most 1 GiB of address space and 120 s of CPU for each process (so 64 processes may hold 64 GiB
  between them), files of 100 MiB, 64 processes and 256 open files. The tool's description names the limits in
  force. Settings may only lower them (`tools.codeMemoryMb`, `tools.codeCpuSeconds`,
  `tools.codeFileMb`, `tools.codeProcesses`, `tools.codeOpenFiles`): a value above the default is refused, and a
  project's settings can lower the person's but never raise them. The CPU time is the interpreter's over all the
  calls it serves, so a new one starts once it is used up.
- **Stopped whole.** On its time limit (`timeout_seconds`, 120 s by default), when the turn is stopped and when
  the session ends, the interpreter is stopped with everything it started.

## How it asks

On Linux a safe run is contained, so:

- in ask mode it asks, and **Always** is offered ("no more questions for run_code in safe mode"). That answer
  never covers a full run;
- in auto-edit mode it runs without asking;
- in plan mode it runs (it cannot change the project);
- in yolo mode it runs, as every call does.

A kept deny rule, Configure Tools' **Ask** and the hooks hold as for any call. A rule's pattern is matched
against the program (`run_code(import os*)`), against the subject with its mark (`run_code([full] *)`) and against
what follows the mark (`run_code((fresh)*)`).

**A deny rule for reading files makes a safe run ask.** A safe run reads the whole project, so where a kept rule
denies `read_file` or `grep` (`read_file(.env*)`, say), it would read what the rule keeps from the model. There a
safe run asks in every mode but yolo, **Always** is not offered, and plan mode refuses it.

**Where it cannot be contained it is refused before it is asked:** on Linux without bubblewrap, a safe run is
refused at once, with how to install it; the person is not asked first.

On macOS and Windows a safe run asks as a full run does (in plan mode it is refused).

A full run asks as a command does. In plan mode it is refused.

In the thread, a call is marked `[safe]` or `[full]` by how it ran. A call read back from a session kept before safe
runs were has no mark (they all ran in full), nor has one whose arguments did not say and whose result is not a
safe run's.

## On each system

| | Linux | macOS | Windows |
|---|---|---|---|
| How | bubblewrap, in its own user, network, process, IPC and UTS namespaces | `sandbox-exec` with a profile of its own | a Job Object |
| Network | none | none | **not guarded** |
| Writes | the scratch folder only | the scratch folder only (and `/dev/null`, `/dev/tty`) | **not guarded** |
| Reads | the system, the project, the interpreter | everything but the home folders, other disks and the temporary folders, besides the project and the interpreter | **not guarded** |
| Secrets | hidden | denied | **not guarded** |
| Memory | each process's address space | **not held** (macOS ignores it) | the whole job's memory |
| CPU, files, processes | each process's CPU, file size, processes in its namespace, open files | each process's CPU, file size, open files; processes counted over all the person's (theirs now and its own 64) | the whole job's CPU, processes at once |
| Stopped whole | its process namespace ends with it | its process group (a process that leaves the group with `setsid` is not stopped) | every process in the job |
| Scratch folder's size | at most 1 GiB | at most 1 GiB | at most 1 GiB (but it may write anywhere) |
| Asks | as a contained run | **as a full run** | **as a full run** |

**Linux needs bubblewrap.** Where it is not installed, or cannot make a sandbox (some containers do not allow
user namespaces), a safe run is refused and says how to install it (`sudo apt install bubblewrap`,
`sudo dnf install bubblewrap`, `sudo pacman -S bubblewrap`, `sudo zypper install bubblewrap`). It never runs
unguarded instead.

**Windows has no file or network isolation.** A safe run there is only held to its limits: it can read and
write what the person can and reach the network. Its result says so, and it asks first as a full run does.

## What it does not guard

- **What it reads reaches the model.** The project is readable, `.env` files and `.git/config` among them, and
  what a run prints goes to the model and its provider. A secret kept in the project is not hidden.
- **The project's own code runs.** A safe run imports the project's modules; they run under the same limits.
- **macOS's sandbox is Apple's deprecated `sandbox-exec`, and it is not a boundary yet.** Its profile starts from
  allowing everything and denies the network, writes, the home folders' reads and a few services; it has not been
  tried against attacks on a Mac. LaunchServices and Apple Events stay open, so `open`, `open -a` or `osascript`
  could start a program outside the sandbox, with the network and the person's files. That is why a safe run asks
  there as a full run does.
- **CPU time is not wall time.** A program that waits uses none; its time limit stops it.
