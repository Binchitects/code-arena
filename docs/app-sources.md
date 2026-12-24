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
(`copilot:gpt-5`, `claude-code:opus`, `codex:gpt-5-codex`). While an app is off, a model named so is the
gateway's when one of your own providers has that name (its models are `NAME:MODEL` too) or the gateway lists that
model. `code-arena doctor` lists the apps found
on PATH, their versions, whether you are signed in where the app has a command that says so, and whether each is
on. An app is found only in a PATH folder named whole: an entry such as `.` or `./node_modules/.bin` names the
project's folder and is passed over, so a project cannot put its own `copilot`, `claude` or `codex` there.

Where app sources never run:

- in a session shared with Arena's Code Studio (`code-arena ide --connect`), or driven by a window on another
  computer (`ide --stdio`, what `ide --ssh` starts on the host);
- in a session kept in step with Arena's chat (its web could drive it), or one Arena's chat holds whose sync is
  only off for this run (`--resume ID --model copilot`): begin a new session on the app instead;
- where Arena's admins turned your own providers off (managed edition), or before your Arena has said whether they
  may be used (the IDE's first start);
- a session begun on an app is not sent to Arena's chat (its sync is off for that session).

Farzan Arena's project rule (no run on Arena's models until the folder has a project) is for Arena's models; an app
is your own source and is not held by it.

## What every app gets

- A scrubbed environment: the system's and the locale's variables, your home, the desktop keyring's bus, the
  company's CA, a proxy without a password. No Arena key, no provider key (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`), no
  token (`GH_TOKEN`), so the app signs in with its own sign-in or not at all.
- Its own process group (Unix) or Job Object (Windows), ended whole when the chat ends, when Code Arena is ended by
  a hang-up or a TERM, when a stopped turn does not end in time, and after an app that ends by itself (what it left
  running in the background is ended with it). An app that ends between turns is started again for the next.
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

- A path the app gives whole, inside the session's folder, is judged as Code Arena's own tools give it, relative to
  the folder: `edit_file(secrets/*)` holds for `/home/you/project/secrets/key`. A deny rule written with the whole
  path holds too.
- A command given as words (`["bash", "-lc", "rm -rf x"]`) is judged as the line a shell would read
  (`bash -lc 'rm -rf x'`), so a rule reaches the script inside it.
- What the app says of a call before it asks (its kind, input and places) is kept field by field: a delete or a move
  asked about without its kind is still one (asked every time), and a place outside the folders said first still
  asks. A call said to be of two kinds asks. An ask of the kind `think` asks every time.
- Claude Code's `Glob` with a pattern that names a place whole, the home or a folder above (`/etc/*`, `~/.ssh/*`,
  `../x/**`), and `Grep` with such a `glob`, ask.

Allowed, the app is told "allow once", never "always" (it would stop asking). Refused, or with no "allow once" to
choose, it is told to reject, or the ask is cancelled.

A turn the person stops is cancelled in the app at once (what it still asks is refused) and heard to its end in the
background, 10 s at most; an app that does not end it in time is ended, and started again at the next turn. Its
session goes on, and what it had said of its answer is kept. A mode made stricter while an app works (plan after any
other, ask after auto-edit or yolo) stops its turn the same way, and says so: the app began with more leave than the
mode now gives (Codex's sandbox and Claude Code's mode are set as the turn begins).

After `/rewind` (of the chat) or a fork, the app's own session is not taken up again (it holds the turns taken back,
or the chat the fork came from): the app begins a new one, without the chat's earlier turns, and the chat says so,
as it does when a chat on another model goes on with an app. An app that cannot take up the session kept for it
(deleted, cleaned away) begins a new one and says so.

What the app does without asking (by its own rules, reads within its folder for instance) is shown as it happens but
is not decided by Code Arena. What is lost on an app source: Code Arena's model router and fallbacks, code
completion, compaction, goals and teams that need Code Arena's own tool loop, hooks that watch tool calls, and the
pictures of a message (its words are given).

A chat on an app keeps no checkpoint of what the app changes, so `/rewind` does not put those files back; git does. An
app can also do one sub-agent's task in a worktree of its own, whose changes `/rewind` does take back:
[outside-agents.md](outside-agents.md).

## The apps

None is checked with the real app yet; `scripts/quality/outside_agent_check.sh` is what to run for it.

### GitHub Copilot CLI (`copilot`)

VS Code puts a stand-in named `copilot` on PATH. It is not the app: `doctor` names it and it is not started.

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

Open gate (check against a real Copilot CLI before turning it on): whether `copilot --acp` loads a project's own
configuration (its MCP servers, hooks or instructions from the folder) without its own trust question. Code Arena
passes `mcpServers: []`, which says nothing of servers the app configures itself, and has no flag here that keeps a
project's configuration out, as Claude Code's `--setting-sources user` does.

### Claude Code (`claude`)

The installed, unmodified binary, in its headless stream-json mode, one run a turn, the app's own session taken up
with `--resume`:

```
claude -p --output-format stream-json --input-format stream-json --verbose --include-partial-messages
  --permission-prompt-tool stdio --permission-mode default|plan --setting-sources user --strict-mcp-config
  [--model M] [--effort LEVEL | --thinking disabled] [--resume ID]
```

- Never `--bare` (it leaves the plan's sign-in out) and never a mode that runs without asking: a run that says it
  began in another mode than `default` or `plan` is ended.
- Only your own settings are read (`--setting-sources user`): a project's `.claude/settings.json`, whose hooks would
  run with no trust question, is not, nor its `.claude/settings.local.json`. A project's `.mcp.json` servers are not
  started (`--strict-mcp-config`, none given). Before its first turn the installed app's `--help` must name both
  flags; if it does not, it is not used. Your own user-level hooks and settings are yours and do run.
- Its asks come as its SDK's control requests (`can_use_tool`) and are decided as above (`Bash` is `run_shell`,
  `Read` `read_file`, `Edit` and `NotebookEdit` `edit_file`, `Write` `write_file`, `Glob` and `Grep` `glob` and
  `grep`; anything else `claude-code.NAME`, asked every time). Allowed, the call runs with its input as it was
  asked; refused, it is denied with a short reason. Any other control request is answered with an error. In its
  default mode the app reads files of its folder without asking, by its own rules: those are shown, not decided.
- A stop sends its `interrupt`; a run that says you must sign in (`/login`) is said as "sign in inside Claude Code".
- The plan's cost the app reports is not shown or logged as dollars.

Terms: Anthropic's pages say Claude plan sign-in is for Claude Code and Anthropic's own apps, and allow an end
user to sign in to the unmodified Claude Code binary; whether a local app that starts the person's own `claude -p`
counts as a product is not said. That question is open (the study asked to put it to Anthropic in writing). This
source is off unless you turn it on, and is not described as supported.

Read on 2026-12-16: the vendor's Agent SDK for Python on GitHub (`subprocess_cli.py`: the flags it passes,
`--setting-sources`, `--strict-mcp-config`, `--permission-prompt-tool stdio`; `query.py` and `permissions.py`: the
control requests and their answers; `message_parser.py`: the message kinds). The vendor's documentation site could
not be reached from here. Unverified: no real Claude Code was run.

### Codex CLI (`codex`)

The installed app's app-server (`codex app-server`, JSON-RPC over stdio, no `jsonrpc` header), one for the session,
its thread kept with the chat and taken up with `thread/resume`. It asks whether the app is signed in
(`account/read`): with no account where one is needed, you are told to sign in inside Codex (`codex login`). Which
account it is, its email or plan, is never read into Code Arena.

- Every turn runs with `approvalPolicy: "untrusted"` (only what Codex holds safe runs without asking) and a sandbox
  by the session's mode: read-only in plan and ask modes (so any write asks), writable in the session's folder only
  in auto-edit and yolo. Never full access, never "never ask". A model and a level of thinking (`effort`) are given
  with each turn.
- Its approvals (`item/commandExecution/requestApproval`, `item/fileChange/requestApproval`) are decided as above
  (a command is `run_shell`, one updated file `edit_file`; an added, deleted or moved file, or more than one, asks;
  an MCP call is `codex.mcp.SERVER.TOOL`, asked every time) and answered `accept` or `decline`, never "for the
  session". A request for write access to a folder for the rest of its session is declined and said. Any other
  request of the app's is answered with an error and said.
- An approval is judged by what it asks for: the command and folder it names when they differ from the item seen
  begun, and any field this client does not read (more leave, the network) asks. Read: `threadId`, `turnId`,
  `itemId`, `reason`, `command`, `cwd` (and `grantRoot`, declined); this list is not checked against a real Codex,
  so a field it sends that is not here makes each of its approvals ask.
- A stop sends `turn/interrupt`. Usage is the `last` of each `thread/tokenUsage/updated` during the turn, added up.

Read on 2026-12-16: OpenAI's app-server page (initialize, threads, turns, items, approvals, account). Unverified: no
real Codex was run; the token-usage notice's shape is not documented there (read as `tokenUsage.last` with
`inputTokens`, `cachedInputTokens`, `outputTokens`, `reasoningOutputTokens`), nor are the turn-level
`sandboxPolicy` and `approvalPolicy` overrides beyond their names. A value Codex does not know fails the turn;
a field name it does not know would be passed over, and the turn would run with the thread's own sandbox (the one
of the session's mode at its first turn). Where Codex says what a thread runs with and it is looser than asked
(another approval policy or one said in a shape not known, a sandbox that writes when the mode reads only, full
access or a sandbox not known), the thread is not used. Where it does not say (its documented answer need not), each
turn's own `approvalPolicy` and `sandboxPolicy` bound it. Whether "untrusted" asks before each change in a
writable folder is Codex's rule, not ours: in auto-edit and yolo such a change may run without an ask, which those
modes allow anyway.

Open gate (check against a real Codex before turning it on): whether `codex app-server` loads a project's own
`.codex/` configuration (MCP servers, a looser default) in a folder it was not told to trust. Code Arena asks for
`untrusted` and a sandbox with every turn, and refuses a thread said to run looser, but has no flag here that keeps a
project's configuration out.

## What the session's rules reach

The session's mode, its rules and you decide what an app asks about, and nothing else. What the app runs without
asking, by its own rules, never reaches them: your own Claude Code allow rules and the files it reads in its
default mode, the commands Codex holds safe and the changes it makes in a writable folder, Copilot's own allowed
tools. A deny rule here stops only a call the app asks about; in yolo, keep to the app's own settings for what it
must never do.

A run with a tool list (`-p --only-tools`, a schedule's `--tools`) therefore does not work on an app at all: it ends with an
error that says so, before the app is started.

## Usage

The usage log (`CODE_ARENA_USAGE_LOG`) gets a line per app turn with `"source": "app:NAME"` and the tokens the app
said it used, never the words. No cost is said: a plan's use is not billed by Code Arena.
