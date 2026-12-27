# Code Arena

Farzan Arena's coding agent, rewritten in Rust: one program for the terminal and an IDE, for
Linux, macOS and Windows, working with every Farzan Arena server from 8.0 on.

**Status:** early. The plan, its milestones and the parity checklist are in
[docs/plan.md](docs/plan.md); what each version brought is in [CHANGELOG.md](CHANGELOG.md).

## Using it

### Install

On Linux or macOS:

```bash
curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh
```

On Windows (PowerShell):

```powershell
irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex
```

Each takes the latest release for this system, checks the archive against the release's `SHA256SUMS`, and puts its
files together in a folder of your own, without administrator rights: `~/.code-arena/bin`, or
`%LOCALAPPDATA%\Programs\code-arena` on Windows, which is added to your PATH. Run again, it replaces the
installed version, also while it is running. Then it prints the next command. On Linux with musl or a glibc older than
2.35 it takes the `-static` build, whose IDE runs in a browser.

- `CODE_ARENA_VERSION=1.6.0` installs that version instead of the latest. Without it, a release older than the
  Code Arena already in the install folder is refused, so naming the version is how to go back to an older one.
- `CODE_ARENA_MIRROR=https://YOUR-MIRROR/code-arena` takes the files from a folder that an admin serves on the
  intranet, holding a release's files as they are on the releases page (`SHA256SUMS`, `SHA256SUMS.sig` and the
  archives; `scripts/mirror-release.sh` fetches, checks and packs them). Run the install script from GitHub, or
  from a copy you trust, with the mirror named:
  `curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | CODE_ARENA_MIRROR=https://YOUR-MIRROR/code-arena sh`,
  or on Windows `$env:CODE_ARENA_MIRROR = "https://YOUR-MIRROR/code-arena"` before the line above. Where github.com
  cannot be reached, run a copy of `install.sh` your admin checked and handed out
  (`CODE_ARENA_MIRROR=https://YOUR-MIRROR/code-arena sh ./install.sh`; it is in the signed `SHA256SUMS`, so
  `scripts/mirror-release.sh verify` checks it). An install script taken from the mirror itself is only as
  trustworthy as the mirror: whoever controls the mirror controls that script too, and with it the key it checks
  with.
- `CODE_ARENA_ALLOW_UNSIGNED=1` installs a release from GitHub that has no signature (one made before releases were
  signed), checked against its `SHA256SUMS` only.
- `CODE_ARENA_INSTALL_DIR` picks another folder; `CODE_ARENA_STATIC=1` takes the Linux `-static` build anyway.

With a package manager: apt (Debian, Ubuntu) and dnf (Fedora, RHEL) have a signed repository with every release from
2.1.0 on; the two commands that add it are in [docs/install.md](docs/install.md), and `apt upgrade` or `dnf upgrade`
keep it current from then on. With Rust: `cargo install --git https://github.com/Binchitects/code-arena --locked ca-cli`.

A program installed from a package is updated by the package (`code-arena update` refuses and names a command);
`code-arena version` says how yours was installed.

Or download the archive for your system from the [releases page](https://github.com/Binchitects/code-arena/releases)
yourself, check it against `SHA256SUMS` there (`sha256sum -c SHA256SUMS --ignore-missing`), unpack it and put the
folder on your PATH. Its `README.txt` says the rest.

**What the check is worth:** `SHA256SUMS` comes from the same place as the archives, so on its own it catches a
broken or cut-short download, not a release that someone replaced together with its `SHA256SUMS`. A signed release
also has `SHA256SUMS.sig`, a signature with Code Arena's release key; the install scripts released with it carry the
public key and check the signature (install.sh with openssl). They refuse a release whose signature does not match,
or cannot be checked (no `SHA256SUMS.sig` could be downloaded, or there is no openssl), unless
`CODE_ARENA_ALLOW_UNSIGNED=1` is set for a release from GitHub; a release from `CODE_ARENA_MIRROR` must always be
signed. The check protects you only if the script itself came from a place you trust (see `CODE_ARENA_MIRROR`
above). The releases are not signed yet: until they are, the scripts say that no signature was checked.

**Updates.** Once a day Code Arena asks your Arena whether it serves a newer Code Arena. An Arena from 8.2 on
serves no Code Arena builds: then, and when no Arena is signed in, Code Arena asks github.com instead, once a day,
which version is the latest release here (it sends no key, no Arena address and no version of its own). What it then
does by itself is told below; whatever it installs is checked against the release's `SHA256SUMS`, as the install scripts
check it, and against its signature once Code Arena is built with the release key. When github.com cannot be reached (or `update.github` is off), Code Arena asks your
Arena's mirror of the releases, when its admins keep one: a release there must be signed with Code Arena's release
key, so a Code Arena built without the key never uses it, and it is asked with no key of yours and follows no
redirect. A download from GitHub that fails is taken from the mirror when it holds the same version. Only a version
newer than the one running is ever put in place. Nothing but your Arena is asked when your Arena serves builds, or
when your Arena's signing CA (`code-arena-signing-ca.pem`) is beside the program, which then takes only builds your
Arena signed. Three settings turn this off: `update.github: false` keeps Code Arena from asking github.com,
`update.arena: false` from asking the mirror, and `update.check: false` asks no one unless you click Check for
Updates or Update Now (then only your Arena and its mirror, never github.com). In a window on another computer over
SSH, the host asks no one: the computer the window runs on is the one updated. `code-arena update` does the same from
a terminal, and `code-arena doctor` says which source applies, what the mirror holds and whether this build has the
release key.

**Updates by themselves.** `update.auto` (on; in the settings under "Code Arena on this computer") keeps Code Arena up
to date in the background. It is your own setting: no project can change it, and an administrator can lock it. Code Arena
says so once, the first time. How it goes depends on how Code Arena was installed:

| Installed by | By itself | Otherwise |
| --- | --- | --- |
| Install script, archive | fetched, checked and put in place, **once the releases are signed**: until then it is fetched and checked, and one click on Update Now (or `code-arena update`) installs it | |
| Homebrew | `brew upgrade` for Code Arena alone | a version you chose or pinned stays |
| Scoop, winget (as you) | their own update of Code Arena alone, once every Code Arena is closed (phones may stay on) | for all users: the administrator's |
| apt | where the system installs updates by itself (`unattended-upgrades`) | Update Now asks for the administrator's password in the system's own dialog |
| dnf | where the system installs updates by itself (`dnf-automatic`) | as apt |
| pacman, Nix, Chocolatey, `cargo install` | never | the command is said |
| the VS Code extension | VS Code updates it | |

A running Code Arena goes on as it is: nothing is restarted, no answer, job or schedule is stopped, and "2.x is installed:
restart to use it" is said. An older version or a pre-release is never installed by itself. The new program is started
once with `--version` before it counts; if that fails, the one before is put back and that version is not tried again by itself. The one
before stays beside it as `code-arena.old`. A version you put back by hand is updated again, unless `update.auto` is off or the package manager was told to keep it. Code Arena never asks for, sees or keeps an administrator's password. In a
container, in a folder you cannot write, or in one that other users of the computer can write, it only says that there is
a newer one. Started before the network is there, it looks again within the hours. `code-arena update --check` and
`code-arena doctor` say what is on, which way applies, when it last looked and why something did not work; what was
done is in `updates.log` in the data folder. `update.auto: false` turns it off, and so does `update.check: false`. More for
each package manager is in [docs/install.md](docs/install.md#updates-by-themselves).

### Sign in and use it

```bash
code-arena login --url https://DOMAIN     # asks for your API key (Your account → API key)
code-arena models                         # the models your key may use
code-arena doctor                         # what this Arena has, and a check of this folder's skills and agents
code-arena -p "list the TODOs in src/"    # answer once, and exit
code-arena import                         # what VS Code, VSCodium, Cursor or ZCode here would bring over
code-arena import --from code --take settings,theme,keybindings   # copy those (never over yours, no secrets)
```

From another program: `-p` with [`--output stream-json`](docs/stream-json.md) writes what the run does line by line,
and [sdk/](sdk/README.md) has two small clients to copy, for TypeScript and Python.

### On another computer, over SSH

The window can work on a computer you reach with `ssh`: the folder, the terminal and all the agent runs are there, the
window is here. **File › Connect to SSH Host...**, or from a terminal:

```bash
code-arena ide --ssh sara@devbox
```

The host needs nothing but its SSH server: no Code Arena, no internet, no sign-in to Arena. What you are asked, what goes
over the line and what never does, and what to do when something stops: [docs/ssh.md](docs/ssh.md).

### On a phone

An Android app (Android 11 or later) shows what runs and what waits on your computer, answers its questions with your
fingerprint, and goes on with your chats, through Arena too when the computer is off. The APK is in the
[release](https://github.com/Binchitects/code-arena/releases/latest). It is off until you switch it on, in the window (**Phones...** in
the gear's menu) or in a terminal:

```bash
code-arena phone on       # let paired phones connect, in your own network or VPN
code-arena phone add      # a code for the app to read; you compare six digits and allow it
```

In the app, choose **Connect a computer** and read that code.

What a phone may do and never may, and what to do when it is lost: [docs/phone.md](docs/phone.md).

### Model routing

The `agent.routes` setting says, for a kind of request, which model answers it, how much it thinks and which models
are asked when it fails. In `settings.json`:

```json
{
  "agent.routes": {
    "followup": { "thinking": "off" },
    "summary": { "model": "small", "fallback": ["big"] }
  }
}
```

The kinds are `turn`, `followup`, `wrapup`, `summary`, `second-reading`, `memory`, `commits` (which also writes the
text of a pull request, for `/pr`), `review`, `plan`, `inline` (an edit in place, Ctrl+I in the window), `subagent` and
`quick` (the PET's quick chat);
`/route` shows and changes them for one session (`/route followup thinking=off`, `/route off`). On Arena's gateway `thinking: off` uses the same request shape as the 1.2 "skip thinking" path, so the server's prompt cache is expected to be kept (not measured
live in 1.4.0). Any other level that differs from the session's changes what the model's template is told,
so the server reads the whole prompt again. A sub-agent whose definition names a model keeps it over a `turn`,
`followup`, `review` or `subagent` route. When that model cannot answer, the session's takes the work over, and this is
said.

Three kinds, new in 2.5, give a part of the work a model of its own; with none set, everything is asked as before:

- `review`: both passes of `/review`, the Review view and the [review after a turn](docs/chat-commands.md), and the
  built-in `verify` sub-agent (which takes the `subagent` route where there is no `review` one).
- `plan`: the session's own steps while its mode is plan. It goes before a `turn` or `followup` route there.
- `subagent`: a helper the model starts whose definition names no model. A task you start yourself, a loop and a goal's
  check are not helpers: they keep the session's model.

A model of these kinds is a preference. When it is away, refused or gone, or its line is full, it is tried once more at
most. Then its `fallback` and after that the session's model answer, this is said, and it is left alone for ten minutes.
What a review or a helper reads is cut to the window of the model that reads it. A conversation longer than the plan
model's window is not compacted for it: the session's model plans on, and a notice says so. A helper's task that would
take more than half of what its model's window has free is done by the session's model.

A model whose list says that it does not see pictures, or whose server refused them, is not asked about a conversation
that has some, by a `turn`, `followup`, `wrapup` or `plan` route: the session's model is, unless its server refused them
too, and the pictures stay in the conversation.

Before 2.5 a kind the program does not know made it refuse the whole setting and use no routes at all. So if the same
`settings.json` is also read by an older Code Arena, naming one of the three new kinds turns every route off there.
From 2.5 on an unknown kind is passed over alone, and said.

## Benchmarks

The quality gate (`scripts/quality/gate.py`) runs Code Arena as a person would, on real repositories made fresh
for each run, and judges the repository afterwards. **T10** is ten small bug fixes. **R6** is six long tasks run
with the context window forced to 16,384 or 32,768 tokens, so the session must compact and still finish.

### v1.2.0

Measured on 2026-12-09 against a self-hosted `Qwen3.8-27B-UD-Q4_K_XL`, one run of each task. This gate was shortened.

| Suite | Passed | Median prompt tokens per task | Median time per task |
|---|---|---|---|
| T10 | 3 of 3 (three tasks of ten) | 96,230 | 224 s |
| R6 at 16K | 3 of 3 (three tasks of six) | 125,967 | 1,296 s |

These do not compare with the table below, which covers more tasks. The [changelog](CHANGELOG.md) says what the
summaries re-read, which is what this release changed.

### v1.1.0

Measured on 2026-12-08 against a self-hosted `Qwen3.8-27B-UD-Q4_K_XL`, one run of each task.

| Suite | Passed | Median prompt tokens per task | Median time per task |
|---|---|---|---|
| T10 | 10 of 10 | 78,354 | 294 s |
| R6 at 16K | 6 of 6 | 115,706 | 1,975 s |
| R6 at 32K | 1 of 1 (one task of six) | 105,360 | 1,199 s |

What these numbers do not show:

- One run of each task is little evidence. The t11 suite was not run.
- The runs were made with a build from before the last fixes to the native IDE's windows, which do not alter what is sent to the model.
- The time limits were three (T10) and five (R6) times the gate's own.
- No other harness has been run on the same model and tasks, so these numbers do not compare Code Arena with any.

### Earlier: v0.9.0 and v1.0.0

These were measured with the gate as it was before 1.1.0. It now gives each run a home of its own and counts runs
lost to the model server apart, so they **do not compare** with the numbers above.

Measured on 2026-12-07 against a self-hosted `Qwen3.8-27B-UD-Q4_K_XL`. A run that hits its time limit counts as
failed, even when the files it left were right.

| Suite | v0.9.0 | v1.0.0 (release candidate) |
|---|---|---|
| T10 passed | 10 of 10 | 10 of 10 |
| T10 median prompt tokens per task | 95,354 | 79,618 |
| T10 median time per task | 529 s | 526 s |
| R6 at 32K passed | 3 of 5 (incomplete) | 9 of 12 |
| R6 at 16K passed | 9 of 12 | 1 of 3 (stopped early) |

What these numbers do not show:

- **v1.0.0 is worse at a 16K window.** It keeps to the window, where v0.9.0 ran past it, and compacts after nearly
  every step. This was open at 1.0.0.
- Both builds ran at the same time against one model server, so the times are higher than for one session alone.
- The runs are few, and some were cut short. The t11 suite has no valid result yet.
- No other harness has been run on the same model and tasks, so these numbers do not compare Code Arena with any.

To run it (needs a signed-in Code Arena and takes hours on a small server):

```bash
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite all --out gate-results
python3 scripts/quality/gate.py selfcheck   # offline: each judge fails as made, passes once fixed
python3 scripts/quality/gate.py report --out gate-results   # one table of the results, to publish
```

## Building it

Everything builds inside the build image; nothing needs installing on the host but Docker.

```bash
docker build -t code-arena-builder docker/builder
scripts/in-builder.sh make ci     # format check, clippy, tests
scripts/in-builder.sh make dist   # a static Linux binary in dist/
```

Behind a proxy, set `HTTPS_PROXY` before `scripts/in-builder.sh` so crates.io can be reached.

## Licence

MIT. See [LICENSE](LICENSE).
