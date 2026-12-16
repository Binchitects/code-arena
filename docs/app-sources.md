# Provider apps as a chat's source

Some providers keep their subscription sign-in (a Copilot, Claude or ChatGPT plan) to their own apps. Code Arena
can use such an app, installed by you and signed in by you, as the source of a chat's turns. It starts the app,
gives it the turn, shows what it says and does, and puts each of its asks to the session's rules and to you. It
never sees, reads or keeps the app's sign-in, and never downloads or installs an app.

Each provider's own terms apply to your account. Read them; a provider may change them or enforce them at any time,
and what it does lands on your account. Code Arena does not sign in for you anywhere, does not pool, share or resell
plan usage, and does not present itself as the app.

## Turning one on

Off for every app by default. Only your own settings file can turn one on; a project's `.code-arena/settings.json`
cannot:

```json
{ "apps.enabled": ["copilot", "claude-code", "codex"] }
```

Then choose it as the model: `copilot`, `claude-code`, `codex`, or with the app's own model after a colon
(`copilot:gpt-5`, `claude-code:opus`, `codex:gpt-5-codex`). `code-arena doctor` lists the apps found on PATH, their
versions, whether you are signed in where the app has a command that says so, and whether each is on.

Where app sources never run:

- in a session shared with Arena's Code Studio (`code-arena ide --connect`), or driven by a window on another
  computer (`ide --stdio`, what `ide --ssh` starts on the host);
- in a session kept in step with Arena's chat (its web could drive it): begin a new session on the app instead;
- where Arena's admins turned your own providers off (managed edition), or before your Arena has said whether they
  may be used (the IDE's first start);
- a session begun on an app is not sent to Arena's chat (its sync is off for that session).

Farzan Arena's project rule (no run on Arena's models until the folder has a project) is for Arena's models; an app
is your own source and is not held by it.

## What every app gets

- A scrubbed environment: the system's and the locale's variables, your home, the desktop keyring's bus, the
  company's CA, a proxy without a password. No Arena key, no provider key (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`), no
  token (`GH_TOKEN`), so the app signs in with its own sign-in or not at all.
- Its own process group (Unix) or Job Object (Windows), ended whole when the chat ends or the turn is stopped.
- The session's folder as its working folder.

## How its asks are decided

Each ask is named by what it does, as Code Arena's own tools are: a command is `run_shell`, an edit `edit_file`, a
read `read_file`, a search `grep`; what Code Arena has no tool for is named by the app and the kind
(`copilot.fetch`, `copilot.switch_mode`), which a kept rule can name too. So the session's mode (ask, auto-edit, plan, yolo), your kept
allow and deny rules, Laya's reading of a command, the root check and the secret-file check hold as they do for
Code Arena's own calls. An ask whose subject was not read from a field the protocol names for it (or whose input
holds a key this client does not read), a path outside the session's folders (to read, change, search or run in),
and anything the app does not name as a known kind (changing its own mode, say) asks every
time. A run that cannot ask (`-p`) refuses what would ask and lists it under `needs_decision`.

Allowed, the app is told "allow once", never "always" (it would stop asking). Refused, or with no "allow once" to
choose, it is told to reject, or the ask is cancelled.

A turn the person stops is cancelled in the app at the start of the next turn (heard to its end, 10 s at most;
else the app is ended and started again), so its session goes on; what it had said of its answer is kept.

What the app does without asking (by its own rules, reads within its folder for instance) is shown as it happens but
is not decided by Code Arena. What is lost on an app source: Code Arena's model router and fallbacks, code
completion, compaction, goals and teams that need Code Arena's own tool loop, hooks that watch tool calls, and the
pictures of a message (its words are given).

## The apps

### GitHub Copilot CLI (`copilot`)

Spoken to over the Agent Client Protocol: `copilot --acp`. Initialize offers no file system and no terminal (the
app runs its own tools and asks before what needs asking); any request for them is answered with an error. The
level of thinking is given as it starts (`--effort LEVEL`; a change of level starts it again); a model is set
through the session's config options (`category: model`) or `session/set_model` where the app offers them, and a
model it does not offer is refused, never run on another. Its session is kept with the chat (the message's details,
`app_session`) and loaded again where the app can (`loadSession`).

Read on 2026-12-16: agentclientprotocol.com (initialization, tool calls, session config options) and GitHub's ACP
server page (`copilot --acp`, stdio by default, `--effort` at start, no documented `authenticate`). Unverified: no
real Copilot CLI was run; what keys Copilot puts in a tool's `rawInput` is not documented (a call with keys this
client does not read asks), nor whether it offers `loadSession` or config options. The server is in public preview.

### Claude Code (`claude`)

Not yet a source (next part of this work).

### Codex CLI (`codex`)

Not yet a source (next part of this work).

## Usage

The usage log (`CODE_ARENA_USAGE_LOG`) gets a line per app turn with `"source": "app:NAME"` and the tokens the app
said it used, never the words. No cost is said: a plan's use is not billed by Code Arena.
