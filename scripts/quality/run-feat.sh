#!/bin/sh
# The v2.3 regression run: long-build at a 16,384-token window through -p and through --chat (one run each), and the
# three feat tasks (memory correction, skill found by meaning, shared backlog). Live: it asks the gateway.
#
#   BIN=/path/to/code-arena [GATE_ARGS="--set agent.model=NAME"] [ARENA_*...] scripts/quality/run-feat.sh [OUT]
#
# BIN and any ARENA_* variables come from the environment; nothing secret is in this script. Every run has its own
# scratch Code Arena home and a fresh repository without a remote (a throwaway project key), so the person's own
# config, memory and Arena are not read or written by the memory task.
set -eu
if [ -z "${BIN:-}" ]; then
    echo "run-feat: set BIN to the code-arena binary to judge" >&2
    exit 2
fi
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
out=${1:-feat-out}
gate="python3 $here/gate.py"
status=0
$gate run --tasks long-build --windows 16384 --runs 1 --timeout-scale 1 ${GATE_ARGS:-} --out "$out/p" || status=$?
$gate run --tasks long-build --windows 16384 --runs 1 --timeout-scale 1 --chat ${GATE_ARGS:-} --out "$out/chat" || status=$?
$gate run --suite feat --runs 1 --timeout-scale 1 ${GATE_ARGS:-} --out "$out/feat" || status=$?
exit $status
