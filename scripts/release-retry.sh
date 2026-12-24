#!/bin/sh
# Whether a Release run that failed is tried again, and after how long (.github/workflows/release-retry.yml).
#
#   scripts/release-retry.sh ATTEMPT < JOBS
#
# JOBS: the run's jobs, a line each: conclusion, TAB, the runner's name (empty: the job never got a machine).
# Prints the seconds to wait before the jobs that failed run again, or "stop: WHY".
#
# A job that got no machine is no fault of the release's: it is tried again up to 3 times, each after a longer wait.
# A job that failed at its work is tried again once, as a download may have failed; a real fault fails again.
set -eu

[ $# -eq 1 ] || { echo "usage: release-retry.sh ATTEMPT < JOBS" >&2; exit 2; }
case $1 in '' | *[!0-9]*) echo "release-retry: '$1' is no number" >&2; exit 2 ;; esac
awk -F '\t' -v attempt="$1" '
  { sub(/\r$/, "") }
  $1 == "failure" || $1 == "timed_out" || $1 == "cancelled" || $1 == "startup_failure" {
    failed++
    if ($2 == "") nobody++
  }
  END {
    split("600 1800 3600", wait, " ")
    if (!failed) print "stop: no job failed"
    else if (attempt > 3) print "stop: it was tried " attempt " times"
    else if (nobody) print wait[attempt < 1 ? 1 : attempt]
    else if (attempt < 2) print 60
    else print "stop: a job failed twice at its work"
  }'
