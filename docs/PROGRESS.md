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
- The native window was compiled and unit-tested, but not looked at on a screen (no display here): sizes (24px actions, 6px sash, button padding) may need a visual pass.
- Web unit tests cannot run on Node 22.22 (no TS stripping); they fail the same on untouched code.
- Chat and workbench pages of the web IDE were not seen: they need a running code-arena backend.
- The manual (`docs/code-arena.md`) does not say which sizes changed; docs/plan.md does (item 2 of the native window).

## Next step
Run the native window and the web IDE against a backend, look at both themes, then adjust. Update docs/plan.md's parity checklist for the departures.

## 1.4.0 work (branch v14, not released)
- Native window seen on a screen in dark and light (20 shots each, scripts/ui/shots.sh). Redone: shared sizes, focus ring and keyboard-operable buttons (widgets/look.rs), stepped surfaces in the Code Arena themes, chat panel, shell, overlays and the save question. Speed against 1.3.0: no slowdown found (latency.sh and perf.sh).
- Router and doctor fixes from the 1.3.0 review; see the 1.4.0 section of CHANGELOG.md.
- Icon: assets/icon, scripts/make-icons.py; Windows resource in crates/ca-cli/build.rs, Linux install, macOS .app, web favicon, window icon and application id.
- Open: Windows resource, Windows taskbar code and everything macOS are only checked by CI. The router's thinking=off was not run against a live model. perf.sh's chat parts use 1.3 coordinates. The gpu shots, HiDPI and a full keyboard walk were not done. The Linux window icon under Wayland was not tried.
- Next: CI on main, then the live router check, then a release if asked.
