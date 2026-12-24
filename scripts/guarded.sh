#!/bin/sh
# Runs a command that must not take a Linux runner with it: held to a share of the memory, a number of processes and a
# time, with the machine's memory, disk and largest programs written to the log every half minute. A runner that is
# starved is lost, and its log with it; so is everything the job would have made after the command.
#   scripts/guarded.sh MINUTES COMMAND [ARGUMENTS]
# Ends as the command does, with 124 when the time was over. Where the limits cannot be set (no systemd, no sudo) the
# command runs with the time limit alone, and that is said.
set -eu
[ $# -ge 2 ] || { echo "usage: scripts/guarded.sh MINUTES COMMAND [ARGUMENTS]" >&2; exit 2; }
minutes=$1
shift

all=$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)
most=$((all / 4 * 3))

watch() {
    while :; do
        sleep 30
        free=$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)
        disk=$(df -Pm . | awk 'NR == 2 { print $4 }')
        many=$(ps -A -o pid= | wc -l)
        echo "[guard] $(date -u +%H:%M:%S) free memory ${free} MB, free disk ${disk} MB, $((many)) processes; largest:" \
            "$(ps -A -o rss=,etimes=,comm= --sort=-rss | head -n 3 | awk '{ printf "%s %d MB %d s; ", $3, $1 / 1024, $2 }')"
    done
}
watch &
watcher=$!
trap 'kill "$watcher" 2>/dev/null || true' EXIT

ended=0
if [ "$(id -u)" != 0 ] && sudo -n systemd-run --scope --quiet true 2>/dev/null; then
    # The person's own user, folder and environment: only the limits are the system's.
    timeout --kill-after=30 "${minutes}m" sudo -n --preserve-env systemd-run --scope --quiet \
        -p "MemoryMax=${most}K" -p MemorySwapMax=0 -p TasksMax=6000 -p CPUWeight=50 \
        --uid="$(id -u)" --gid="$(id -g)" env "PATH=$PATH" "HOME=$HOME" "$@" || ended=$?
else
    echo "[guard] no limits can be set here: the command runs with its time limit alone"
    timeout --kill-after=30 "${minutes}m" "$@" || ended=$?
fi
echo "[guard] the command ended with $ended"
exit "$ended"
