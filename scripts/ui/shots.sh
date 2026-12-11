#!/bin/sh
# usage (from the v14 worktree, release binary built): sh retake.sh dark|light|gpu-dark
# Writes target/ui/v13/<theme>-NN-*.png and copies them next to this script.
set -eu
p=$1
out=$(cd "$(dirname "$0")" && pwd)
u=scripts/ui-test.sh
export UI_BIN=target/release/code-arena UI_MEMORY=6g
case $p in gpu-*) export UI_GPU=1 ;; esac
mkdir -p target/ui/v13
$u start
case $p in *light)
  $u sh 'printf "%s\n" "{\"arena.syncChats\":false,\"mcp.arenaTools\":false,\"mcp.coreIntelTools\":false,\"workbench.colorTheme\":\"Code Arena Light\",\"window.autoDetectColorScheme\":false}" >/tmp/home/config/settings.json'
  $u restart ;;
esac
s() { sleep 0.8; $u shot "target/ui/v13/$p-$1.png" >/dev/null; cp "target/ui/v13/$p-$1.png" "$out/"; }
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
