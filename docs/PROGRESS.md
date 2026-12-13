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
See the 'Next' line of the 1.5.0 section. Still to do: run the web IDE against a backend and look at its chat and workbench pages in both themes.

## 1.5.0 (branch v15, prepared, not tagged)
- Memory of the native window's chat: the draw window caps views inside one answer by block weight ("N earlier blocks · Show"); removed views free their storage (vendored floem); a thread scrolled away from stops building new steps past some 96 blocks ("N newer steps · Show"). CODE_ARENA_MEMDIAG prints the window's memory counts. scripts/ui/memory.sh holds the budgets; all its cases pass on the final tree, 1.4.0 fails three.
- Chat: one 720 px column, quiet rows, footer on hover/focus, thinking folded, one permission card, an 'Allowed' row for a risky call allowed, Always says "for this session". scripts/ui/chat-checks.sh walks it; perf.sh follows the 1.4 layout.
- Open: one huge table, code fence or paragraph is built whole (a 40 KB table about 300 MB). The web IDE chat and the composer toolbar are unchanged. Shift+Tab in the chat box inserts an indent. Memory measured only on Linux, software renderer, fake model.
- Still open from 1.4.0: Windows resource, Windows taskbar code and everything macOS are only checked by CI; the router's thinking=off not run against a live model; GPU shots, HiDPI and a full keyboard walk not done; the Linux window icon under Wayland not tried.
- Next: CI on main, then a release if asked.
- Review findings of the 1.4.0 lanes left unfixed (all minor): the IDE's Run Doctor accepts session-only tools (task, plan) in a sub-agent's `tools`; a `followup` route that only names a model leaves the turn route's thinking to a sub-agent with its own model; a fallback that answers still feeds the session's token ratio; "not listed" is an exact id match; an accidentally indented front-matter key is glued to the previous value; a wrapup or summary route's model still replaces a sub-agent's own; activity bar: a view under "..." shows no badge, modified Enter/Space is swallowed on an icon; the commit placeholder drops the branch for names longer than 4 characters; macOS install leaves emptied folders, uninstall can leave `Contents` if Finder added files; the save question's wording differs from the other save questions. Foundation lane had no separate review.
