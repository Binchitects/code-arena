#!/bin/sh
# Takes the same 20 pictures of the window in one theme, to compare a change of look with the build before it.
#
#   sh scripts/ui/shots.sh dark|light|gpu-dark|gpu-light [FOLDER]
#
# Run from the checkout's root with the release build made (target/release/code-arena; UI_BIN names another).
# The pictures are FOLDER/<theme>-NN-name.png; FOLDER is inside this checkout (the container sees only that),
# target/ui/shots unless given. gpu-* draws with the GPU renderer on a software GPU. See scripts/ui-test.sh.
set -eu
p=${1:-}
out=${2:-target/ui/shots}
case $p in dark | light | gpu-dark | gpu-light) ;; *) sed -n '2,8p' "$0"; exit 2 ;; esac
case $out in /* | *..*) echo "the folder is a path inside this checkout: $out" >&2; exit 2 ;; esac
u=scripts/ui-test.sh
export UI_BIN="${UI_BIN:-target/release/code-arena}" UI_MEMORY="${UI_MEMORY:-6g}"
case $p in gpu-*) export UI_GPU=1 ;; esac
mkdir -p "$out"
$u start
case $p in *light)
  $u sh 'printf "%s\n" "{\"arena.syncChats\":false,\"mcp.arenaTools\":false,\"mcp.coreIntelTools\":false,\"workbench.colorTheme\":\"Code Arena Light\",\"window.autoDetectColorScheme\":false}" >/tmp/home/config/settings.json'
  $u restart ;;
esac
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
$u click 1090 297; t 'hello there'; k Return; sleep 4; s 08-chat-answer
t 'please run it'; k Return; sleep 4; s 09-permission
$u click 961 590; sleep 5
$u click 1090 719; t 'make a plan'; k Return; sleep 9; s 10-plan
$u click 1090 719; t 'Please refactor the cart total so that it cannot overflow, add a test for the empty cart and for a very large cart, and then update the README to explain the behaviour.'; s 11-composer
k ctrl+a Delete
$u click 997 747; s 12-model-picker; k Escape
$u click 941 747; s 13-mode-picker; k Escape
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
