# Progress

## Goal
A new, modern and robust look and feel for Code Arena: the web IDE, the native window and the terminal.

## Milestones
- web_fetch (v18, lane fetch): native model tool `web_fetch` (guarded GET in `ca-net/src/fetch.rs`, HTML to text and the tool in `ca-tools/src/web/`, adapter `ca-cli/src/web_fetch.rs`); asks by host, `web_fetch(domain:…)` rules, setting `tools.webFetch`; docs/web-fetch.md. Tested on local servers only; no real site, no proxy, and no https hop run.
- Cron schedules (v18, lane cron): optional `cron` on schedules (`schedule add --cron`, IDE `schedule_save` `cron`), own parser `ca-cli/src/schedules/cron.rs`, DST rules by a `Zone` hook; delivered by the 5-minute timer (runs at the first look at or after, once). Tests: schedules (unit, tests/schedules.rs), ide_automation. The native Automation form and help text (ca-native) do not know `cron` yet.
- Schedules 2.0 (v2-schedules lane): conditions (guard command, changes, hours), retries with delay, run time limit (exit 124), overlap skip/queue, catch-up once/skip, dry first run with `schedule confirm`, prompt variables, five templates (`schedule templates`, `add --template`). Optional fields; a schedule that uses them is written `off` with its real state in `paused` so an older program leaves it alone. See docs/schedules.md. Left: triggers, actions after a run, UI forms, calendar/battery/idle conditions, tool allow-list, run results as data.
- Editor protocol (v18): `ide --stdio --client vscode` (hello `client`/`can`, protocol still 2; provider apps stay usable, own take-over words, unknown client refused), docs/editor-protocol.md. Windows stdio path compiled and linted for windows-gnu, not run (see that doc).
- Editor context and diffs (v18, slice 2, driver side): `editor_state`/`editor_diagnostics` in, a note after the person's words (setting `editor.shareContext`); `diff_get`/`diff_revert` out over the run's last 40 edits (16 MiB); `--client vscode` only, others get a notice. Tests: ide_editor, ide_diffs, ide_stdio. The extension and page halves are other lanes; not run against a real VS Code. Line and column are 1-based on the wire; the note is saved with the session.
- Farzan MCP provider (v18, slice 3, driver side): `editor_mcp` lists Arena's and Core Intel's tool servers (what the settings and sign-in leave on; no key), `editor_mcp_resolve{id}` gives the headers (the key, the scope); built from the session's own server specs; only for an editor client whose hello `can` has "mcp"; the key is blanked in the log. Code: ide_editor_mcp.rs. Tests: ide_editor_mcp, ide_stdio. The extension half is another lane; not run against a real VS Code. The list shows addresses without query or user part.
- VS Code extension packaging (v18, lane ext): registry metadata and a PNG icon; `build-vsix.sh` takes only linux-x64, linux-arm64, darwin-x64, darwin-arm64 (others with `--allow-any-target`), writes TargetPlatform, keeps the program at mode 755, orders and dates files so a rebuild is byte-identical, refuses, run by hand, a program whose `--version` differs from package.json, and a stub page; the extension chmods a bundled program without the execute bit once and says in words if it cannot; `editors/vscode/test/smoke.js <program>` drives a real program. Steps for Open VSX and the Marketplace, the Windows gap and a 15-point manual checklist: docs/vscode-publishing.md. Not run in a real VS Code or on macOS; CI builds the four VSIX files in the release workflow (`vsix` job, `scripts/vsix-all.sh`); there the version equality is the tag check and the archive name (the program is not run). The workflows were not run.
- VS Code extension, host only (v2, lane host-only): the extension carries no program and is a view over the `code-arena` installed on the machine where the folder is; one universal `code-arena-vscode-VERSION.vsix` (no `bin/`, no TargetPlatform; `build-vsix.sh` refuses `--binary`/`--target`), the program found by `codeArena.cliPath`, PATH, then the install scripts' folders (`src/program.ts`), the oldest driver declared (`MIN_DRIVER_VERSION` 1.8.0, an older program or another protocol is the refused state with versions and update command), a not-installed view with the real install command and buttons, the Download command removed. Extension tests, `scripts/vsix-all-test.sh`, `scripts/install-test.sh` and the smoke test against a 1.8.0 release build passed; not run in a real VS Code, on Windows or over a remote.
- VS Code extension with the program inside (2.13): id `binchitects.binchitects-code-arena`; `code-arena-vscode-VERSION-TARGET.vsix` for eight platforms made from the release's own archives (`scripts/vsix-all.sh`, `vsix-check.sh`, `vsix-program.js`), the universal package beside them; the program is found as setting, inside, machine, and knows itself by `bin/installed-by` (`ca_core::inside`): no update, menu, login, timer or staying PET from it; `src/old-extension.ts` stands back beside `binchitects.code-arena` and takes it out by a button. Proven with VS Code on Linux x64 by `make vscode-real`; macOS, Windows, Alpine, arm64 and a real remote are not. The two entries above are what was before.
- Windows stdio guard (v18, lane rust): on Windows `ide --stdio` gives the protocol private non-inheritable duplicates of stdin/stdout (`ca_pty::take_stdio`, the only crate that may use unsafe), `STD_INPUT_HANDLE` is NUL and `STD_OUTPUT_HANDLE` the stderr; a take-over writes `drivers/<session>.take` that the holder polls every 500 ms (all systems; Unix still sends USR1), stale requests are ignored and deleted. `TAKEN_UP`/`TAKEN_UP_EDITOR` are no longer Unix-only. Tests: remote_face unit tests, `ide_stdio_local` (not Linux-gated). Compiled and test-compiled for x86_64-pc-windows-gnu, never run: only CI on Windows proves the guard, the lock's release on kill and NTFS times.
- Web design layer (`web/src/style.css`): tokens, hover/press/focus states, motion with reduced-motion, lifted overlays. Commit f484e5b9. Builds; rendered in light and dark.
- Native design layer (`crates/ca-native/src/widgets/look.rs`) applied to actions, toggles, buttons, sashes, menus, quick pick, toasts, tips, tab dialog, composer, answer chips. Commit 06aeeb32.
- Terminal: `Ui::accent` for the banner and the permission question. `make ci` passes in docker (2738 tests).

## Decisions
- New look over VS Code parity, as the owner asked. Parity checklist in docs/plan.md is partly departed from.
- Colours stay derived from the theme (VS Code colour ids); the layer adds scale, depth and states only.
- `desktop.rs` untouched: it writes shortcut files only.

## Open problems
- The native window was first looked at on a screen for 1.4.0 (Xvfb, dark and light, software renderer): see the 1.4.0 section of CHANGELOG.md. Not yet seen: the GPU renderer, HiDPI, other window sizes, Windows, macOS.
- Web unit tests cannot run on Node 22.22 (no TS stripping); they fail the same on untouched code.
- Chat and workbench pages of the web IDE were not seen: they need a running code-arena backend.
- The manual (`docs/code-arena.md`) does not say which sizes changed; docs/plan.md does (item 2 of the native window).

## Next step
See the 'Next' line of the 1.6.0 section. Still to do: run the web IDE against a backend and look at its chat and workbench pages in both themes.

## 1.8.0: provider apps as a chat's source (branch v18, study v18/study-account-signin.md, route B)
- A subscription is used by driving the provider's own installed app, signed in inside it; Code Arena never sees or
  keeps the sign-in. Off by default (`apps.enabled`, the person's own settings only); never in `ide --connect`,
  `ide --stdio` or a session synced with Arena's chat; children get a scrubbed environment. `doctor` lists the apps.
- Sources: GitHub Copilot CLI (`copilot --acp`, our own small ACP client), Claude Code (`claude -p` stream-json,
  bounded by `--setting-sources user` and `--strict-mcp-config`, never `--bare`), Codex CLI (`codex app-server`).
  Asks go through Policy and the Approver; anything not recognised asks or is refused.
- All tested against scripted fakes only; none run against a real app (none installed here). See
  docs/app-sources.md for what is unverified. Not built: direct OAuth sign-in, Google/Gemini (terms).
- Gate at 13ff8a25 (Docker): fmt --check, clippy --workspace --all-targets -D warnings, test --workspace --locked:
  exit 0, 3,264 passed, 0 failed, 23 ignored. Web, release build not run.
- Open: the Claude plan terms question (to put to Anthropic in writing); pictures are not passed to apps; an app's
  own read-only tools in its default mode are shown, not decided.
- Review of 3e50aafa..3c2ed86c (two read-only reviews, 27 findings) fixed on v18, tests first: Stop cancels in the
  app at once and ends one that does not settle in 10 s; a stricter mode mid-turn stops the app; a dead app is
  started again; apps are in a kill_all registry (hang-up, TERM), their group is ended as they end (also cleanly), a
  child holding stdout no longer hides the end, lines are read bounded (32 MB ends the app). Asks: whole paths judged
  relative to the folder (whole-path deny too), argv quoted, ACP fields merged (delete/move stay asks, places kept,
  kind conflict and `think` ask), Codex approvals judged by their command with unread fields asking, Codex `looser`
  checks the mode, Claude Glob places ask, relative PATH entries skipped. Sessions: Arena-linked chats refused,
  the IDE's "not yet said" lifted by Arena's answer, rewind and fork begin the app anew (app_session now carries its
  chat), Claude and ACP say when a kept session cannot be taken up, gateway/provider names win over an app that is
  off, shared use checked first and tested through `ide --stdio`.
- Not fixed, documented as open gates in docs/app-sources.md: whether `copilot --acp` and `codex app-server` load a
  project's own configuration (needs the real apps). Not tested: the take_account lift, `ide --connect`, ACP
  `session/load` timeout (60 s). app_session records made before this change (no `chat`) are not resumed.
- Gate at the fix commit (Docker): fmt --check 0, clippy --workspace --all-targets -D warnings 0, test --workspace
  --locked --no-fail-fast 0 (3,294 passed, 0 failed, 23 ignored), release build 0. Web not changed, not
  run; no Windows build; no real app run.

## 1.8.0: updates from the Arena's mirror of the releases, and a release key (branch v18)
- Study: parity-notes v18/study-arena-updates.md; the server contract for the Arena owners and the maintainer's key
  steps are beside it (arena-server-contract.md, signing-setup.md), not in this repository.
- Order: the Arena's own builds as before (200 only source; its errors still stop the look, not newly falling
  through), then GitHub (its answer stands), then the signed-in Arena's mirror of the releases when GitHub is not
  asked (update.github off, update.check off and asked) or not reached. A failed GitHub download takes the same
  version from the mirror; another newer one there is offered and taken on the next click. Never the mirror with the
  signing CA beside the program, from a build folder, with update.arena off, or with no release key.
- The mirror's client: keyless, no cookies, Arena CA trusted, https (http on loopback only), no redirect followed,
  GitHub's size and time limits. Version from the archives' names in the signed SHA256SUMS (one version), newer than
  the running one only; the package's folder must be named for it.
- Release key: ECDSA P-256 / SHA-256, DER signature over SHA256SUMS (SHA256SUMS.sig), `keys/release-keys.pem`
  compiled in (one or two keys; empty for now). Chosen over the study's RSA-3072 because ring makes P-256 keys in the
  tests (no committed key, no openssl needed by cargo test); PowerShell 5.1 verifies it with CNG. Empty file: GitHub
  as before, mirror refused and said; a file that is not keys refuses every update.
- `code-arena update [--check]`; doctor's `mirror` and `release` lines; `update.arena` (user scope, on by default).
- Scripts: release-keys.sh (stamp the installers, sign in CI, check), mirror-release.sh (fetch, verify), installers
  check the signature when stamped (mirror: required). release.yml stamps, lists, then signs; a key in the
  repository without the secret fails the release. New CI job: install-ps-test.ps1 under Windows PowerShell 5.1.
- Unverified here: any PowerShell (no pwsh here; CI's install-scripts and install-ps51 jobs run them), the release
  workflow itself, a real Arena route (none exists yet), Windows and macOS runs of the Rust tests.
- Left: the key pair and secret (signing-setup.md); the Arena owners' route; whether to widen other_client or
  retire the legacy route (the owners' answer).
- Gate at 124e3fae (Docker): fmt --check 0, clippy --workspace --all-targets -D warnings 0, test --workspace
  --locked --no-fail-fast 0 (3,307 passed, 0 failed, 23 ignored); scripts/install-test.sh 0 in the build image
  (with its stand-in curl). Release build, web and Windows not run. After the review fixes (the PowerShell test's
  helper no longer calls itself, keys made with ecparam prime256v1): fmt 0, ide_update tests 0 (47), install-test.sh
  0. Each of the mirror's redirect refusal, its no-key guard, the newer-only check and GitHub's answer standing was
  turned off once: its test failed (101) each time.
- Review of d73ae648..18a278db fixed, tests first: keyed installers fail closed when the signature cannot be checked
  (any SHA256SUMS.sig fetch failure, no openssl), with CODE_ARENA_ALLOW_UNSIGNED=1 for GitHub's pre-signing
  releases only; installers refuse an older release over a newer install unless CODE_ARENA_VERSION names it;
  release-keys.sh requires the 91-byte uncompressed SPKI the clients read; key blocks split BEGIN..END only (a blank
  line no longer empties a key); the program's path resolved through links (Unix) for update, the IDE and doctor;
  README points the mirror command at a trusted installer; release.yml reads by default, writes in the release job
  only, which runs in the `release` environment. Kept: a mirror offer is installed as offered when GitHub then names
  a newer one (offering GitHub's would loop while its download fails); now said. Known limit: a signed list has no
  expiry. Action pins to SHAs, the environment's reviewers and tag protection are the owner's (signing-setup.md).
  Gate (Docker): fmt --check 0, clippy --workspace --all-targets -D warnings 0, test --workspace --locked
  --no-fail-fast 0 (3,308 passed, 0 failed, 23 ignored), scripts/install-test.sh 0, release build of ca-cli 0. Not
  run: any PowerShell (install.ps1, install-ps-test.ps1: no pwsh here), the workflows, macOS, web (unchanged).

## 1.8.0: large files, the core without new crates (branch v18-bigfiles)
- Study: parity-notes v18/study-large-files.md, steps 1, 2, 8, 3, 5 and 9 in its order. `read_file` reads up to 4 GB
  in pages (an index of every 4,096th line's start, per file and its size and time; 8 files kept), with `tail`,
  `around` and `outline`; `grep` has `output: shapes`, `invert`, a 64 MB line limit and its time limit inside a file;
  `read_result` has `from: -N` and `regex`, and a result over 8 MB goes to `results/` beside the store (new optional
  column `results.file`; the row's text says where, for older builds).
- Memory: a 150 MB file (with an 8 MB line) read, searched and outlined grows the test program's peak by about 14 MB
  (`crates/ca-tools/tests/big_file_memory.rs`, Linux).
- The outline lives in `read_file` and the log helpers in `grep`, so the tool list does not grow; their schemas grew
  (read_file, grep, read_result ceilings raised on purpose in `first_request.rs`, `surface_budget.rs` and
  `prefix_stability.rs`; the first request's tool block grew by 643 B, within its ceiling).
- Gate (Docker, CARGO_BUILD_JOBS=4, CARGO_INCREMENTAL=0): fmt --check, clippy -D warnings, test --workspace --locked:
  all exit 0, 3,199 passed, 0 failed, 23 ignored. Web tests, release build and UI pictures not run.
- Review fixes (two reviews of the branch): the line reader keeps a cut line on a character's boundary, gives JSON
  in pieces (a minified file is read whole), counts true bytes and stops inside a long line; notes every 4,096 lines
  and every 8 MB so a page passes over at most about 8 MB; the index is keyed by length, mtime, ctime and inode, a
  note checked to fall at a line's start, a log added to counted on from where it was, counting stopped at 60 s, a
  NUL anywhere refused; JSON depth capped at 256; CSV rows and JSON lines past 1 MB counted and said; `tail` and
  `read_result from: -N` show the last lines that fit; `around` moves back from the end; `outline` goes alone;
  edit_file and write_file refuse files over 64 MB; spill files 0600 in a 0700 folder, removed when their write did
  not end in the store, and a missing one is an error; grep's line limit matched by grep-searcher's own words and
  tested with a small heap, its stop inside a file tested by bytes; the IDE chip and the read-files list use a
  read's shown lines, clamp `limit` and list nothing for a failed `around` or an unknown `tail`.
- Gate after the review fixes, at 6804c8fc (Docker, CARGO_BUILD_JOBS=4, CARGO_INCREMENTAL=0): fmt --check 0, clippy
  --workspace --all-targets -D warnings 0, test --workspace --locked 0 (3,219 passed, 0 failed, 23 ignored), release
  build 0. Web not touched, not run. `ide_complete::a_completion_a_turn_begins_over_is_answered_by_nothing` is a
  timing flake already on 2070930f (1 of 12 runs failed there, 2 of 12 here).
- Open (decided out of this pass): SQL or table ops over CSV/JSON (bundled SQLite only, no DuckDB), PDF, `.gz`/`.zst`,
  `summarize_file` map-reduce, the IDE's large-file viewer; also open: grep `since`/`until` and multi-line, byte
  offsets and `from_byte` to go on past the time limit, test-failure names in a command's error lines, the web
  page's big attachments, a `large_files.*` setting. No producer keeps a result over 8 MB yet (shell keeps 512 KB).
  Spill files are never deleted (nothing deletes a session); a same-length rewrite within one clock tick can still
  be read by stale notes; non-UTF-8 bytes in a paged file show as � (a small file is refused), by design.

## 1.7.0 (branch v17, released 2026-12-16)
- Plugins: a project's files turn on no plugin and no longer decide which manifests name one (read with the person's own `compat.agents`).
- Hooks: a guard that does not answer blocks; output bounded. Hooks written for Claude Code or Codex get `tool_input.file_path` and `last_assistant_message`, comma-listed matchers; other handler types are said (and block with `onFailure: "block"`); `if` and `async` are said as not read.
- Farzan projects: a session on Arena's models needs one before anything is sent (gateway and chat sync hold; IDE, terminal, `-p` and schedules refuse and ask). Kept per session and folder in the data folder; `arena.project` / `ARENA_PROJECT` for unattended runs.
- Open: hook dialect translation of `tool_name` and argument keys, Codex `hooks.json`, the six missing hook events; the web face shows the refusal's words but has no project picker of its own; a session with no Farzan project still asks Arena for its account, models, memory and skills at start.

## 1.7.0: review fixes (branch v17, 2026-12-16)
- Hooks: a guard killed under its shell (exit 129 to 192 from `sh -c`) fails closed; a rewrite that gives `file_path`
  unchanged and no `path` keeps the call's path. `/btw` and `/recap` go through the UserPromptSubmit hooks, and a
  message is checked by them before recall and the chat sync see it (they still run once).
- Farzan: `/sync all` puts each other session in its own project and leaves those on Arena's models with none;
  `/context` does not ask Arena's tokenizer while a project is needed; a kept or set project is checked against the
  person's list at start (a message waits 8 s at most; one not listed holds Arena's models and says why).
- Thinking: a provider is sent the nearest level it takes. Start: without own providers, Arena's chat config is not
  waited for (kept levels serve; the answer is kept for the next start, not applied to the running session).
- Import: tokens in an address's path or fragment keep a server out; `codeArena.checkCommand` is left; folders read
  200 files and 16 MB at most. A .vsix entry with a wide letter at byte 10 no longer panics.
- Gate: fmt, clippy, 3176 tests (0 failed, 23 ignored), web 51 tests, check and build, release build: all exit 0.
  The UI pictures (shots dark, chat-checks keys) ran without a panic, but the harness's chat is refused for want of a
  Farzan project, so the chat pictures show the refusal and not answers.
- Open: a project check that Arena answers slowly (past 8 s) or with an empty list lets the session go on as before;
  the chat sync's refusal to move a chat still reads as "not kept up now"; `servers.rs` `plain_url` shows an address
  as given (display only); the UI harness needs a project (or a non-Farzan account) for its chat pictures.

## 1.7.0: setup import and extensions (branch v17-import)
- Import (checklist 14): a first-run question in the native window and `code-arena import` bring over settings, theme,
  keybindings, snippets, prompt and instruction files and MCP servers from VS Code, Code - OSS, VSCodium and Cursor,
  and MCP servers and skills from ZCode. Only the editors' own config folders are read; nothing is overwritten; no
  secret comes across; MCP servers come switched off.
- Extensions and plugins (checklist 15): a VS Code extension's `chatSkills` (SKILL.md only) and `chatPromptFiles` are
  kept and reach the agent once trusted in the Extensions view; its `chatAgents` (VS Code's tools and models),
  `languageModelTools` and `mcpServerDefinitionProviders` are listed as not used. Plugins are listed in the Extensions view, and
  enabling one asks for trust; a plugin's MCP servers start only once the person enabled it in their own settings.
- VS Code extensions, first level (checklist 16): themes, icon themes, snippets, languages with their configuration,
  keybindings and setting defaults from installed extensions, with no extension host; the view says what an extension
  can and cannot do here.
- Open, VS Code extensions, later levels (not chosen yet): (B) Open VSX search, install and update (its free tier is
  not meant for commercial products: ask the Eclipse Foundation first); (C) an opt-in Node sidecar with a partial
  `vscode` API for `lm.registerTool` and MCP server providers, exposed as MCP (needs Node and per-extension consent;
  a spike on the extensions that matter comes first); (D) a full extension host (not advised: months of work that
  never ends, and no webviews in the native window); or Code Arena as an extension inside VS Code.
- Open, licence limit (not legal advice): the Visual Studio Marketplace terms allow its extensions only in Microsoft's
  products, and Microsoft's own extensions are not licensed outside them. Importing from `~/.vscode/extensions` (and
  Cursor's, VSCodium's) copies files the person installed from wherever they came; nothing is downloaded and the
  Marketplace is never reached. Whether to keep, restrict (skip Microsoft and GitHub publishers) or replace that with
  ids fetched from Open VSX is the owner's decision.
- Open: the Settings editor's older "From VS Code" link still offers VS Code's values over the person's (Stable only),
  apart from the new import; Cursor's own folder is read for its `mcp.json` only; an imported MCP server is turned on
  by hand in settings.json (no switch in the window yet); the native window was not looked at on a screen.
- Open: grammars from extensions are kept but not used (the editor's highlighting has no TextMate engine, and none may
  be added offline); an extension's `chatInstructions` are not read; VS Code profiles other than the default, user
  tasks and `${input:}` values are not brought over; ZCode's own instruction file is not read (its place was not
  confirmed); the web IDE page has no import screen.

## 1.6.1
- Hooks: several answers take the most restrictive; exit 2 always blocks; a hook's input is written within its time limit; `args` run without a shell and are listed.
- Trust: a project's `compat.agents` no longer turns on the home folder's hooks or status line; `/hooks trust` takes only what was listed.
- Open: a project's `plugins.enabled` turns on an installed plugin's hooks with no trust step (its servers wait for
  the person since 1.7.0); a hook that times out, is killed or cannot start does not block; a hook's output is read with no size limit; a project's `compat.agents` still decides a plugin's `${NAME_PLUGIN_ROOT}`; the window says a project cannot set `hooks` while offering to trust them.

## 1.6.0 (branch v16-chat)
- Install: scripts/install.sh and install.ps1 are release assets; when the Arena serves no builds the latest GitHub release is offered (`update.github`, on by default).
- Chat: one row under the box with a "+" menu; quieter thread; the web page's permission card shows everything the question carries.
- Open: no real GitHub download, Windows or macOS replacement, or SSH window has been run. The programs are not signed. The Tools popover opens in the main window when the chat is floated. The web page has no code block header or "+" menu. Shift+Tab in the chat box inserts an indent. Against 1.5.0, the first scroll move and the key after an edit may be 2-3 ms slower (within run-to-run noise).
- Next: what users need to move from other agents (window size of unlisted models, own-provider setup, reasoning on follow-up calls).
- Still open from 1.4.0: Windows resource, Windows taskbar code and everything macOS are only checked by CI; the router's thinking=off not run against a live model; GPU shots, HiDPI and a full keyboard walk not done; the Linux window icon under Wayland not tried.
- Review findings of the 1.4.0 lanes left unfixed (all minor): the IDE's Run Doctor accepts session-only tools (task, plan) in a sub-agent's `tools`; a `followup` route that only names a model leaves the turn route's thinking to a sub-agent with its own model; a fallback that answers still feeds the session's token ratio; "not listed" is an exact id match; an accidentally indented front-matter key is glued to the previous value; a wrapup or summary route's model still replaces a sub-agent's own; activity bar: a view under "..." shows no badge, modified Enter/Space is swallowed on an icon; the commit placeholder drops the branch for names longer than 4 characters; macOS install leaves emptied folders, uninstall can leave `Contents` if Finder added files; the save question's wording differs from the other save questions. Foundation lane had no separate review.

## 2.15.0: the Farzan batch of 2027-01 (branch claude/keen-almeida-2b7103)

- Done: compaction at 80% of the active model's window, including an Anthropic provider's own window from its list;
  `skill off|on|list`; headless (`--max-tokens`, `--skills`, `--job-file`, `--result-file`, `report_finding`); the
  `X-Arena-*` source headers; built-in `when-to-commit` and `commit-message` skills with guards; memory and skill compaction
  with preview and undo; the company-memory client; the web media viewer; the MSI source and its optional release job; the
  503 `model_out_of_hours` refusal.
- Not proven: the MSI was never built or run (checklist in docs/msi.md); company memory and compaction `--server` were only
  run against stubs (the Farzan routes are not built yet); the media viewer was built and type-checked, not looked at in a
  browser (WebGL, PDF frame); a model choosing the commit skills was tried against a mock gateway only.
- Not fixed: the intermittent failure of `remote_window::connect::...signs_in_once...` (1 in 25 to 40 runs, cause not found);
  chats of the user's own provider models that were never linked to an Arena chat on 10-11 Dec (cause not shown; the sync
  code makes and sends them in a test); a skills toggle in the IDE and window; `skills_in_use_note` in compaction;
  `/upgrade`'s own commit still has the Code Arena trailer.

## After 2.15.0: gap-closing batch (unreleased, branch claude/keen-almeida-2b7103)

- Done: real job object (`.code-arena/jobs/<id>.json`, CLI, status line, web Jobs view, native job bar, docs/jobs.md);
  skills on/off in the web and native views; `skills_in_use_note` kept through compaction, with a test; the account of each
  chat link is stored and a chat of another account is told as theirs (cause of the user's 404 chats: they belong to the
  account `test`, the user is now `admin`); direct test that nothing is committed while a check fails; the SSH and
  `login_env` flakes fixed at the cause; media viewer gaps closed in the web (SVG, Mermaid, editor tabs, tool results, PDF
  links) and the native window (one viewer for every kind).
- Checks: fmt and clippy clean; web 445 of 445, `tsc` and build ok; Rust tests all ok except the Docker-only failures below.
  The complete Rust run output was cut at 40 lines, so the count of `pet_stay` failures is not complete.
- Not proven: the Jobs view and job bar never rendered; the MSI was never built; company memory and compaction `--server`
  ran only against stubs; the native viewer never seen on a screen; the three repro chats made on llm.dev have no delete route.
- Known limits of jobs: cancel does not stop a running turn; resume rebuilds the plan from the file (check results lost); a
  mid-session skill toggle does not reach the model's skill note.
- Environment-only failures, same on clean `origin/main`: `pet_stay` (no desktop or tray in Docker), `sandbox_*` (tools
  missing), `ca-tools` secrets scan of the ignored `.claude/target-seed` folder.
- Not released: waiting for the user's word in chat.
