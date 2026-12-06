#!/bin/sh
# The gate's baseline of one released binary: builds it (when it is not built), then runs T10 once, R6 twice at
# 16,384 and 32,768 tokens, and t11 once, as BASELINE.md says. Running it again carries on where it stopped: runs already in
# OUT/results.jsonl for the binary are skipped, and a binary already built is kept.
#
#   scripts/quality/baseline.sh build [REF]    # only the binary (default REF v0.9.0), to OUT/code-arena-REF
#   scripts/quality/baseline.sh run   [REF]    # build if needed, then the gate's runs (needs the LLM gateway up)
#   scripts/quality/baseline.sh check          # is the gateway up? (code-arena doctor, no model call)
#
# Environment: OUT (default ./gate-baseline-REF), BUILDSLOT (the build limiter; default the parity notes' own),
# SCALE_T10 (3), SCALE_R6 (5), SCALE_T11 (5). The binary is built from a clean export of REF (git archive), in the build
# image, through the limiter; the repository's own checkout is not touched.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
cmd=${1:-run}
ref=${2:-v0.9.0}
out=${OUT:-"$PWD/gate-baseline-$ref"}
slot=${BUILDSLOT:-/home/ghadyani/code-arena-parity-notes/features/buildslot.sh}
bin="$out/code-arena-$ref"

build() {
  [ -x "$bin" ] && { echo "baseline: $bin is built"; return; }
  mkdir -p "$out"
  tree="$out/src-$ref"
  rm -rf "$tree"
  mkdir -p "$tree"
  git -C "$repo" archive "$ref" | tar -x -C "$tree"
  # An offline build needs the crates the checkout has cached (its own .cargo-home and .cargo settings).
  for d in .cargo-home .cargo; do
    [ -e "$repo/$d" ] && cp -a --reflink=auto "$repo/$d" "$tree/$d"
  done
  # No limiter around the slot when there is none (a machine without the parity notes): the build runs as it is.
  run="$slot"
  [ -x "$slot" ] || run=""
  (cd "$tree" && $run env CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never scripts/in-builder.sh sh -c \
    'CARGO_BUILD_JOBS=6 CARGO_INCREMENTAL=0 cargo build --release --locked -p ca-cli --no-default-features')
  cp "$tree/target/release/code-arena" "$bin"
  rm -rf "$tree"
  echo "baseline: built $bin, sha256 $(sha256sum "$bin" | cut -d' ' -f1)"
}

case "$cmd" in
  check)
    "${BIN:-code-arena}" doctor 2>&1 | head -20
    ;;
  build) build ;;
  run)
    build
    export BIN="$bin"
    unset CODE_ARENA_HOME
    gate="python3 $here/gate.py"
    echo "start $(date -Is), sha256 $(sha256sum "$bin" | cut -d' ' -f1)"
    $gate run --suite t10 --runs 1 --timeout-scale "${SCALE_T10:-3}" --out "$out"
    $gate run --suite r6 --runs 2 --windows 16384,32768 --timeout-scale "${SCALE_R6:-5}" --out "$out"
    $gate run --suite t11 --runs 1 --timeout-scale "${SCALE_T11:-5}" --out "$out"
    echo "done $(date -Is)"
    $gate summary --out "$out"
    ;;
  *) echo "usage: $0 build|run|check [REF]" >&2; exit 2 ;;
esac
