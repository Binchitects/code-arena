#!/bin/sh
# Runs the failed jobs of a Release run again, after the wait scripts/release-retry.sh says, or says why not
# (.github/workflows/release-retry.yml).
#
#   scripts/release-again.sh RUN ATTEMPT
#
# ATTEMPT is the one that failed: when it is no longer the run's last one, somebody was here first and nothing is done.
# Ends with 1 where GitHub does not answer, so that nobody takes the release for looked after. It needs gh and GH_REPO.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
[ $# -eq 2 ] || { echo "usage: release-again.sh RUN ATTEMPT" >&2; exit 2; }
run=$1
attempt=$2
case "$run,$attempt" in
  ,* | *, | *[!0-9,]*) echo "release-again: the run and the attempt are numbers" >&2; exit 2 ;;
esac
tab=$(printf '\t')
by_hand="To run its failed jobs again by hand: gh run rerun $run --failed"

# An answer that does not come is asked for again: this may be the moment after an hour's wait.
ask() {
  for n in 1 2 3 4 5 6; do
    if "$@"; then return 0; fi
    [ "$n" = 6 ] || sleep $((n * 10))
  done
  echo "::error::GitHub does not answer. $by_hand" >&2
  return 1
}
stands() { ask gh api "repos/$GH_REPO/actions/runs/$run" -q '[.name, .run_attempt, .status, .conclusion] | @tsv'; }
failed() {
  case $1 in
    "Release${tab}${attempt}${tab}completed${tab}failure" | "Release${tab}${attempt}${tab}completed${tab}timed_out") ;;
    *) return 1 ;;
  esac
}

# Asked by the run's own last job, it has a moment to go still.
for _ in $(seq 30); do
  now=$(stands)
  case $now in *"${tab}completed${tab}"*) break ;; esac
  sleep 10
done
failed "$now" || { echo "Attempt $attempt of the run is not its last one, or did not fail: nothing to do."; exit 0; }

jobs=$(ask gh api --paginate "repos/$GH_REPO/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  -q '.jobs[] | [.conclusion // "", .runner_name // ""] | @tsv')
wait=$(printf '%s\n' "$jobs" | sh "$here/release-retry.sh" "$attempt")
case $wait in
  stop:*)
    echo "::warning::The release is not tried again (${wait#stop: }). It is a draft still: docs/releasing.md says what to do."
    exit 0
    ;;
esac
echo "Attempt $attempt failed: its failed jobs run again in $wait seconds."
sleep "$wait"
# The person may have run or cancelled it meanwhile.
now=$(stands)
failed "$now" || { echo "The run went on meanwhile: nothing to do."; exit 0; }
gh run rerun "$run" --failed && exit 0
# It may have been taken all the same, its answer lost: only where the run stands as it did is it asked again.
sleep 30
now=$(stands)
failed "$now" || { echo "The run goes on."; exit 0; }
ask gh run rerun "$run" --failed
