#!/bin/sh
# Sets the system's own timer up with `code-arena schedule install`, asks `code-arena doctor` and the system about it, and
# takes it away again. For .github/workflows/weekly.yml, on a runner that is thrown away: the timer is that of whoever
# runs this, so it does nothing where one is set up already.
# Usage: timer_check.sh PROGRAM
# Exit: 0 it works, or this machine has no such timer for this user (said); 1 it does not; 2 wrong use.
set -u
[ $# = 1 ] && [ -f "$1" ] || { echo "usage: $0 PROGRAM" >&2; exit 2; }
program=$1
chmod +x "$program" 2>/dev/null

skip() { echo "::notice::Skipped: $*"; exit 0; }
fail() { echo "::error::$*"; "$program" schedule uninstall; exit 1; }
timer() { "$program" doctor | sed -n 's/^ *timer  *//p'; }

case "$(uname -s)" in
  Linux) asks() { systemctl --user show-environment; } ;;
  Darwin) asks() { launchctl print "gui/$(id -u)"; } ;;
  # Git's shell on Windows would take /Query for a path.
  *) asks() { MSYS2_ARG_CONV_EXCL='*' schtasks /Query; } ;;
esac
why=$(asks 2>&1 >/dev/null) || skip "this machine keeps no timers for this user ($(echo "$why" | head -n 1))"

before=$(timer)
case "$before" in "not installed"*) ;; *) echo "A timer is there already, or could not be asked about ($before): nothing was done." >&2; exit 2 ;; esac

said=$("$program" schedule install) || { echo "$said"; fail "schedule install did not start the timer"; }
echo "$said"
echo "$said" | grep -q '^Active\.' || fail "schedule install does not say that the timer is active"
now=$(timer)
echo "doctor: $now"
case "$now" in active*) ;; *) fail "doctor does not find it active: $now" ;; esac
"$program" schedule uninstall || fail "schedule uninstall failed"
after=$(timer)
case "$after" in "not installed"*) echo "It was set up, seen, and taken away." ;; *) fail "it is still there: $after" ;; esac
