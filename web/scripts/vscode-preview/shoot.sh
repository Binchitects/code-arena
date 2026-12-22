#!/bin/sh
# Screenshots of the fake host's scenes with a headless Chrome: `sh shoot.sh PORT OUTDIR "SCENES" "THEMES" "WIDTHS"`
# (PORT serves web/dist-vscode; each list is space separated). Files are OUTDIR/THEME_SCENE_WIDTH.png.
port=${1:-8765}; out=${2:-shots}; scenes=${3:-chat}; themes=${4:-2026-dark}; widths=${5:-400}
mkdir -p "$out"
for t in $themes; do for s in $scenes; do for w in $widths; do
  h=900; case "$s" in chat|calls|markdown) h=1900;; esac
  echo "$t $s $w $h"
done; done; done | xargs -P 4 -L 1 sh -c '
  profile=$(mktemp -d)
  google-chrome --headless=new --no-sandbox --disable-gpu --user-data-dir="$profile" --window-size="$2,$3" --virtual-time-budget=4000 \
    --screenshot="'"$out"'/$0_$1_$2.png" "http://127.0.0.1:'"$port"'/preview.html?theme=$0&scene=$1" >/dev/null 2>&1
  rm -rf "$profile"
'
