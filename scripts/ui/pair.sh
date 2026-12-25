#!/bin/sh
# Pictures of the window and of the page in a browser side by side, in the same eight states, 1280 x 800: the same
# small project, the same stand-in model (scripts/ui/fake-model.py), the themes the settings give untouched. For
# eyes only: nothing is measured and nothing fails for looking different.
#
#   scripts/ui/pair.sh            both halves, then target/ui/pair/index.html
#   scripts/ui/pair.sh window     the window's half (a container of scripts/ui-test.sh)
#   scripts/ui/pair.sh page       the page's half (on this computer: node 22 and google-chrome, or CHROME=PROGRAM)
#
# Build first: scripts/in-builder.sh sh -c 'cd web && npm run build', then cargo build -p ca-cli. UI_BIN names another
# program than target/debug/code-arena. The states: empty, chat (an answer), ask (a command that waits
# for a yes), calls (a turn of six steps with nothing asked), file, search, themes (the picker), light.
set -eu
half=${1:-both}
out=target/ui/pair
bin=${UI_BIN:-target/debug/code-arena}
case $half in both | window | page) ;; *) sed -n '2,14p' "$0"; exit 2 ;; esac
mkdir -p "$out"
# In both: nothing asked of Arena.
settings='"arena.syncChats": false, "mcp.arenaTools": false, "mcp.coreIntelTools": false'

# The window: placed by the keys, and by the box's place in the first layout (scripts/ui/shots.sh).
window() {
  u=scripts/ui-test.sh
  s() { sleep 1; $u shot "$out/$1-window.png" >/dev/null; }
  k() { $u key "$@"; sleep 0.5; }
  # In a project of its own: with none, nothing is asked of the model.
  export UI_ENV="ARENA_PROJECT=p-test ${UI_ENV:-}"
  said() { $u sh "cat >/tmp/home/config/settings.json <<'JSON'
{$1}
JSON"; $u restart; }
  $u start
  said "$settings"
  s empty
  k ctrl+k ctrl+t; s themes; k Escape
  k ctrl+p; $u type main.rs; sleep 1; k Return; s file
  k ctrl+shift+f; $u type total; s search
  $u click ${UI_AT_BOX_MID:-1090 297}; $u type 'hello there'; k Return; sleep 5; s chat
  $u type 'please run it'; k Return; sleep 5; s ask
  $u stop
  $u start
  said "$settings, \"workbench.colorTheme\": \"Code Arena Light\", \"window.autoDetectColorScheme\": false"
  s light
  # The turn of six steps, with nothing that waits for a yes.
  said "$settings, \"agent.mode\": \"yolo\""
  $u click ${UI_AT_BOX_MID:-1090 297}; $u type 'a mixed turn'; k Return; sleep 12; s calls
  $u stop
}

# The page: the program on a home and a project of its own, both deleted after, and the model on a port of its own.
page() {
  dir=$(mktemp -d)
  model='' ide=''
  # shellcheck disable=SC2064 # The folder as it is now.
  trap "kill \$model \$ide 2>/dev/null || true; rm -rf '$dir'" EXIT
  mkdir -p "$dir/home/config" "$dir/home/data" "$dir/work/src"
  printf '{%s}\n' "$settings" >"$dir/home/config/settings.json"
  printf '{"folders": {"%s": true}}\n' "$(cd "$dir/work" && pwd -P)" >"$dir/home/data/trust.json"
  printf 'fn main() {\n    println!("hello");\n}\n' >"$dir/work/src/main.rs"
  printf 'pub struct Cart {\n    items: Vec<u32>,\n}\n\nimpl Cart {\n    pub fn total(&self) -> u32 {\n        self.items.iter().sum()\n    }\n}\n' >"$dir/work/src/lib.rs"
  printf 'The answer is 42.\n' >"$dir/work/notes.txt"
  printf '# Work\n\nA small project for UI tests.\n' >"$dir/work/README.md"
  (cd "$dir/work" && git init -q -b main && git -c user.name=Test -c user.email=test@example.invalid -c core.autocrlf=false add -A &&
    git -c user.name=Test -c user.email=test@example.invalid -c commit.gpgsign=false commit -qm start && echo 'A change not committed.' >>notes.txt)
  port=${PAIR_MODEL_PORT:-18743}
  python3 scripts/ui/fake-model.py "$port" >"$dir/model.log" 2>&1 &
  model=$!
  program=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")
  (cd "$dir/work" && exec env -u CARGO_TARGET_DIR HOME="$dir/home" SHELL=/bin/sh CODE_ARENA_HOME="$dir/home" ARENA_URL=https://arena.example \
    ARENA_API_KEY=sk-test-only ARENA_GATEWAY_URL="http://127.0.0.1:$port" ARENA_MODEL=qwen ARENA_PROJECT=p-test NO_PROXY=127.0.0.1 NO_COLOR=1 \
    "$program" ide --web --no-open >"$dir/ide.log" 2>&1) &
  ide=$!
  i=0
  until url=$(sed -n 's/.*The IDE: *\(http[^ ]*\).*/\1/p' "$dir/ide.log") && [ -n "$url" ]; do
    i=$((i + 1))
    [ $i -lt 100 ] || { cat "$dir/ide.log" >&2; exit 1; }
    sleep 0.2
  done
  node scripts/ui/pair-page.mjs "$url" "$out" "$dir/home/config/settings.json"
}

case $half in both | window) window ;; esac
case $half in both | page) page ;; esac
{
  echo '<!doctype html><meta charset="utf-8"><title>The window and the page</title><style>body{font:14px sans-serif;margin:16px;background:#777}img{width:49%;vertical-align:top}h2{margin:16px 0 4px}</style><p>Left the window, right the page.</p>'
  for s in empty chat calls ask file search themes light; do
    echo "<h2>$s</h2><img src=\"$s-window.png\" alt=\"the window\"> <img src=\"$s-page.png\" alt=\"the page\">"
  done
} >"$out/index.html"
echo "$out/index.html"
