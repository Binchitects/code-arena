#!/bin/sh
# Checks with a real ssh and sshd that a session on a host goes on when its window's link drops, and is taken up where
# it is (`remote.keepAfterDrop`); and that a session there has what a person's own terminal has: the variables their
# login shell makes, and word of the ports its programs listen on. It uses this machine's own sshd, started as you on
# 127.0.0.1 at a free port, with keys, settings and folders made for this and thrown away after: no root, no container, no
# network, and neither your own ssh configuration nor Code Arena's is read. The model is a stand-in.
#
#   scripts/quality/ssh_drop.sh [PROGRAM]      the program checked (else target/debug/code-arena)
#
#   CASES="cut silence term quit"   which cases to run (all; they run at the same time). The others: variables,
#                                   slow_shell, ports
#   SILENCE=90                      for how many seconds the link says nothing in the silence case
#   KEEP=1                          the folder with the logs is kept
#
# It ends with 0 when every case passed, 1 when one did not, and 77 where it cannot run (no sshd, or not Linux).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
program=${1:-$here/../../target/debug/code-arena}
cannot() { echo "ssh_drop: $1: not checked" >&2; exit 77; }
[ "$(uname -s)" = Linux ] || cannot "it finds the processes left in /proc, which only Linux has"
sshd=$(PATH="$PATH:/usr/sbin:/usr/local/sbin:/sbin" command -v sshd) || cannot "there is no sshd here"
for tool in ssh ssh-keygen python3; do
  command -v "$tool" >/dev/null || cannot "there is no $tool here"
done
[ -x "$program" ] || { echo "ssh_drop: $program is not a program" >&2; exit 2; }
exec python3 -I "$here/ssh_drop.py" "$sshd" "$(cd "$(dirname "$program")" && pwd)/$(basename "$program")"
