#!/bin/sh
# What the PET costs at rest, on Linux: what each process holds in memory, and what it does while nobody touches it.
#
#   scripts/pet-budget.sh [SECONDS]
#
# Run it with the PET as `code-arena pet` started it, two minutes and more after anyone touched it. It finds the process
# that stays by `code-arena pet status --json` (CODE_ARENA: the program, default code-arena in PATH) and the others as
# its children, looks at them, waits SECONDS (default 60) and looks again. Ticks are the kernel's (100 a second): user and
# system time of all threads. Wake-ups are the threads' switches, voluntary and not. It ends with 1 when the process that
# stays holds more than 30 MB, or any of them had a tick.
set -eu

wait_s=${1:-60}
main=$("${CODE_ARENA:-code-arena}" pet status --json | sed -n 's/.*"pid":\([0-9]*\).*/\1/p')
[ -n "$main" ] || { echo "pet-budget: no PET stays: code-arena pet on" >&2; exit 1; }

all="$main $(cat /proc/"$main"/task/*/children 2>/dev/null || true)"

ticks() { sed 's/.*) //' "/proc/$1/stat" | awk '{print $12 + $13}'; }
wakes() { cat /proc/"$1"/task/*/status | awk '/ctxt_switches/ {n += $2} END {print n}'; }
# The kB of a line of status or smaps_rollup.
kb() { awk -v k="$2:" '$1 == k {print $2}' "$1"; }

before=""
for p in $all; do before="$before $p:$(ticks "$p"):$(wakes "$p")"; done
sleep "$wait_s"
bad=0
printf '%-9s %-28s %8s %8s %6s %8s %7s\n' pid what 'RSS MB' 'PSS MB' ticks wake-ups threads
for b in $before; do
  p=${b%%:*}
  rest=${b#*:}
  if [ ! -d "/proc/$p" ]; then
    printf '%-9s ended meanwhile\n' "$p"
    continue
  fi
  t=$(($(ticks "$p") - ${rest%%:*}))
  w=$(($(wakes "$p") - ${rest#*:}))
  rss=$(kb "/proc/$p/status" VmRSS)
  pss=$(kb "/proc/$p/smaps_rollup" Pss)
  what=$(tr '\0' ' ' <"/proc/$p/cmdline" | sed 's/^[^ ]* //' | cut -c1-28)
  printf '%-9s %-28s %8s %8s %6s %8s %7s\n' "$p" "$what" "$((rss / 1024))" "$((pss / 1024))" "$t" "$w" "$(ls "/proc/$p/task" | wc -l)"
  [ "$t" -eq 0 ] || bad=1
  if [ "$p" = "$main" ] && [ "$rss" -gt $((30 * 1024)) ]; then bad=1; fi
done
exit $bad
