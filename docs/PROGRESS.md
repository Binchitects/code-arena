# Progress

## Goal
A new, modern and robust look and feel for Code Arena: the web IDE, the native window and the terminal.

## Milestones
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

## 1.7.0 (branch v17, unreleased)
- Plugins: a project's files turn on no plugin and no longer decide which manifests name one (read with the person's own `compat.agents`).
- Hooks: a guard that does not answer blocks; output bounded. Hooks written for Claude Code or Codex get `tool_input.file_path` and `last_assistant_message`, comma-listed matchers; other handler types are said (and block with `onFailure: "block"`); `if` and `async` are said as not read.
- Farzan projects: a session on Arena's models needs one before anything is sent (gateway and chat sync hold; IDE, terminal, `-p` and schedules refuse and ask). Kept per session and folder in the data folder; `arena.project` / `ARENA_PROJECT` for unattended runs.
- Open: hook dialect translation of `tool_name` and argument keys, Codex `hooks.json`, the six missing hook events; the web face shows the refusal's words but has no project picker of its own; a session with no Farzan project still asks Arena for its account, models, memory and skills at start.

## 1.6.1
- Hooks: several answers take the most restrictive; exit 2 always blocks; a hook's input is written within its time limit; `args` run without a shell and are listed.
- Trust: a project's `compat.agents` no longer turns on the home folder's hooks or status line; `/hooks trust` takes only what was listed.
- Open: a project's `plugins.enabled` turns on an installed plugin's hooks and servers with no trust step; a hook that times out, is killed or cannot start does not block; a hook's output is read with no size limit; a project's `compat.agents` still decides a plugin's `${NAME_PLUGIN_ROOT}`; the window says a project cannot set `hooks` while offering to trust them.

## 1.6.0 (branch v16-chat)
- Install: scripts/install.sh and install.ps1 are release assets; when the Arena serves no builds the latest GitHub release is offered (`update.github`, on by default).
- Chat: one row under the box with a "+" menu; quieter thread; the web page's permission card shows everything the question carries.
- Open: no real GitHub download, Windows or macOS replacement, or SSH window has been run. The programs are not signed. The Tools popover opens in the main window when the chat is floated. The web page has no code block header or "+" menu. Shift+Tab in the chat box inserts an indent. Against 1.5.0, the first scroll move and the key after an edit may be 2-3 ms slower (within run-to-run noise).
- Next: what users need to move from other agents (window size of unlisted models, own-provider setup, reasoning on follow-up calls).
- Still open from 1.4.0: Windows resource, Windows taskbar code and everything macOS are only checked by CI; the router's thinking=off not run against a live model; GPU shots, HiDPI and a full keyboard walk not done; the Linux window icon under Wayland not tried.
- Review findings of the 1.4.0 lanes left unfixed (all minor): the IDE's Run Doctor accepts session-only tools (task, plan) in a sub-agent's `tools`; a `followup` route that only names a model leaves the turn route's thinking to a sub-agent with its own model; a fallback that answers still feeds the session's token ratio; "not listed" is an exact id match; an accidentally indented front-matter key is glued to the previous value; a wrapup or summary route's model still replaces a sub-agent's own; activity bar: a view under "..." shows no badge, modified Enter/Space is swallowed on an icon; the commit placeholder drops the branch for names longer than 4 characters; macOS install leaves emptied folders, uninstall can leave `Contents` if Finder added files; the save question's wording differs from the other save questions. Foundation lane had no separate review.
