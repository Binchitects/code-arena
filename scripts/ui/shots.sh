#!/bin/sh
# Takes the same 34 pictures of the window in one theme, to compare a change of look with the build before it.
#
#   sh scripts/ui/shots.sh dark|light|gpu-dark|gpu-light [FOLDER]
#
# Run from the checkout's root with the release build made (target/release/code-arena; UI_BIN names another).
# The pictures are FOLDER/<theme>-NN-name.png; FOLDER is inside this checkout (the container sees only that),
# target/ui/shots unless given. gpu-* draws with the GPU renderer on a software GPU. See scripts/ui-test.sh.
# 21-30 are the chat's, in a second window (29-30: the box's Attach menu and Tools menu by the keys); 31-34 in a
# third: a shell block's bar at rest and under the pointer (UI_AT_CODE, on the first answer's block: Run in Terminal
# beside Copy), a plan with every
# step done (no bar over the box), a failed turn (fake-model.py refuses "bad request" with a 400).
#
# The chat's places are those of the one-row toolbar (after 1.5); another layout gives its own as "X Y": UI_AT_BOX_MID
# (the box of an empty chat), UI_AT_BOX (once it has a message), UI_AT_ALLOW, UI_AT_DENY, UI_AT_ALWAYS (the permission
# card's), UI_AT_MODEL, UI_AT_MODE (the box's pickers) and UI_AT_ANSWER (on the first answer, for its footer). 1.4's
# and 1.5's: UI_AT_BOX='1090 693' UI_AT_ALLOW='961 565' UI_AT_DENY='1211 586' UI_AT_ALWAYS='1087 586'
# UI_AT_MODEL='998 720' UI_AT_MODE='937 720' (29-30 then show no menu).
# shellcheck disable=SC2086
set -eu
p=${1:-}
out=${2:-target/ui/shots}
case $p in dark | light | gpu-dark | gpu-light) ;; *) sed -n '2,15p' "$0"; exit 2 ;; esac
case $out in /* | *..*) echo "the folder is a path inside this checkout: $out" >&2; exit 2 ;; esac
u=scripts/ui-test.sh
export UI_BIN="${UI_BIN:-target/release/code-arena}" UI_MEMORY="${UI_MEMORY:-6g}"
case $p in gpu-*) export UI_GPU=1 ;; esac
mkdir -p "$out"
box_mid=${UI_AT_BOX_MID:-1090 297}
box=${UI_AT_BOX:-1090 717}
answer=${UI_AT_ANSWER:-1010 370}
# A new window in the theme asked for.
window() {
  $u start
  case $p in *light)
    $u sh 'printf "%s\n" "{\"arena.syncChats\":false,\"mcp.arenaTools\":false,\"mcp.coreIntelTools\":false,\"codeArena.scenes.show\":\"off\",\"workbench.colorTheme\":\"Code Arena Light\",\"window.autoDetectColorScheme\":false}" >/tmp/home/config/settings.json'
    $u restart ;;
  esac
}
window
s() { sleep 0.8; $u shot "$out/$p-$1.png" >/dev/null; }
k() { $u key "$@"; sleep 0.4; }
t() { $u type "$1"; sleep 0.5; }
s 01-welcome
$u click 103 125; sleep 0.4
k ctrl+p; t README; k Return
k ctrl+p; t lib.rs; k Return
k ctrl+p; t main; s 03-quick-open; k Return
s 02-editor-tabs
$u click 358 52; sleep 0.4; $u click 600 300; k ctrl+End; t x; k ctrl+w; s 04-dialog; k Escape; k ctrl+s
k ctrl+shift+p; s 05-palette; k Escape
$u click 53 17; s 06-menu-file; k Escape
$u rclick 126 169; s 07-menu-context; k Escape
$u click $box_mid; t 'hello there'; k Return; sleep 4; s 08-chat-answer
t 'please run it'; k Return; sleep 4; s 09-permission
$u click ${UI_AT_ALLOW:-961 587}; sleep 5
$u click $box; t 'make a plan'; k Return; sleep 9; s 10-plan
$u click $box; t 'Please refactor the cart total so that it cannot overflow, add a test for the empty cart and for a very large cart, and then update the README to explain the behaviour.'; s 11-composer
k ctrl+a Delete
$u click ${UI_AT_MODEL:-1026 744}; s 12-model-picker; k Escape
$u click ${UI_AT_MODE:-970 744}; s 13-mode-picker; k Escape
$u click 600 300; k ctrl+shift+f; t hello; sleep 1; s 14-search
k ctrl+shift+g; sleep 1; s 15-scm
k ctrl+comma; sleep 1; s 16-settings
k ctrl+w; k ctrl+shift+e
$u click 700 640; t 'git status'; k Return; sleep 1; s 17-terminal
$u click 600 300; k ctrl+shift+p; t 'accept current'; k Return; s 18-toast
$u move 1000 749; s 19-toast-hover
$u move 1130 52; sleep 1; s 20-tooltip
$u log | grep -i panicked || true
$u stop
# The chat again, from an empty one: footer under the pointer, deny, always, keyboard focus, wide column.
window
$u click $box_mid; t 'hello there'; k Return; sleep 4
$u move $((${answer% *} - 10)) $((${answer#* } - 10)); sleep 0.3; $u move $answer; s 21-hover-footer
$u click $box; t 'please run it'; k Return; sleep 4; s 22-ask
$u click ${UI_AT_DENY:-1211 607}; sleep 5; s 23-denied
$u click $box; t 'please run it'; k Return; sleep 4; s 24-ask-again
$u click ${UI_AT_ALWAYS:-1087 607}; sleep 5; s 25-always
$u click $box; k shift+Tab; k shift+Tab; s 26-focus
k ctrl+b; sleep 0.5; s 27-nobar
$u drag 899 300 250 300; sleep 1; s 28-wide
# Tab from the text to Attach, Enter opens its menu; then Tab to Tools, Enter opens that one.
$u click $((${box% *} - 100)) ${box#* }; k Tab; k Return; s 29-attach-menu
k Escape; k Tab; k Return; s 30-tools-menu; k Escape
$u log | grep -i panicked || true
$u stop
# A shell block's bar at rest and under the pointer, a finished plan, a failed turn.
window
$u click $box_mid; t 'hello there shell block'; k Return; sleep 4
$u move 600 300; s 31-code-rest
$u move ${UI_AT_CODE:-1090 280}; sleep 0.5; s 32-code-hover
$u click $box; t 'plan finished'; k Return; sleep 6; s 33-plan-done
$u click $box; t 'bad request'; k Return; sleep 3; s 34-error
$u log | grep -i panicked || true
$u stop
