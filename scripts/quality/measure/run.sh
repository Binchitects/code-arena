#!/bin/sh
# Measures what Code Arena sends a model, offline: a capture server answers a scripted sequence and logs every request
# body; Code Arena runs against it with an empty temporary home. Nothing leaves the machine.
#
#   scripts/quality/measure/run.sh W1|W2|W3 [WINDOW_TOKENS] [SUMMARY_TOKENS]
#   scripts/quality/measure/run.sh --help
#
# W1 "hi"; W2 a 2,000-line read, a 5,000-line command and a grep; W3 one 60-step turn, at 16K, 32K or 64K (WINDOW_TOKENS
# 16384, 32768 or 65536; default 131072). SUMMARY_TOKENS is the canned summary's size (default 2048, the size the
# program asks for at 16K; 0 gives the 325-byte floor of the first measurements). Environment: BIN (the code-arena
# binary; default target/debug/code-arena of this checkout), OUT (default ./measure-out/WN-WINDOW), PORT (18999).
# Needs python3 and a code-arena binary only. Then: python3 scripts/quality/measure/stats.py OUT ; seq.py OUT.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
case "${1:-}" in
  W1|W2|W3) ;;
  *) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; [ "${1:-}" = "--help" ] || [ "${1:-}" = "-h" ] && exit 0; exit 2 ;;
esac
w=$1
window=${2:-131072}
summary=${3:-2048}
bin=${BIN:-$repo/target/debug/code-arena}
[ -x "$bin" ] || { echo "measure: no binary at $bin (set BIN)" >&2; exit 2; }
out=${OUT:-"$PWD/measure-out/$w-$window"}
port=${PORT:-18999}
rm -rf "$out"
mkdir -p "$out/req"
python3 "$here/mkscripts.py" "$out" >/dev/null
work=$(mktemp -d)
home=$(mktemp -d)
python3 "$here/mkrepo.py" "$work" && (cd "$work" && git init -q && git add -A && git -c user.name=m -c user.email=m@example.invalid commit -qm start)
lower=$(printf '%s' "$w" | tr 'A-Z' 'a-z')
case "$w" in
  W1) prompt='hi' ;;
  W2) prompt="Read src/big.py, then run: seq -f 'output line %g' 1 5000, then search the code for the word return, then tell me what you found." ;;
  W3) prompt='Survey this project step by step: read each module, list the folder, run the counter and search for the module functions, then tell me what it holds.' ;;
esac
python3 -I "$here/capture.py" "$port" "$out/$lower.json" "$out/req" "$window" "$summary" &
srv=$!
trap 'kill $srv 2>/dev/null || true; rm -rf "$work" "$home"' EXIT INT TERM
sleep 0.7
start=$(date +%s)
set +e
CODE_ARENA_HOME="$home" ARENA_URL=https://arena.example ARENA_API_KEY=sk-test-only \
  ARENA_GATEWAY_URL="http://127.0.0.1:$port" ARENA_MODEL=test-model NO_PROXY=127.0.0.1,localhost NO_COLOR=1 \
  timeout 900 "$bin" -p "$prompt" --mode yolo --output json -C "$work" > "$out/stdout.txt" 2> "$out/stderr.txt"
echo "exit $? after $(( $(date +%s) - start )) s" >> "$out/stderr.txt"
echo "measure: $w at $window tokens: $(ls "$out/req" | grep -c '\.json$') requests in $out/req"
python3 "$here/stats.py" "$out"
