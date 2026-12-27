#!/bin/sh
# Checks a window on an SSH host against a real sshd with PAM, one that asks as people's hosts do: for a password, a key
# it has not seen, a second factor. The host is a container of an image that is on this computer already; nothing is
# downloaded, and without an image nothing is checked. The window's part is played by this script.
#
#   HOST_IMAGE=ID scripts/quality/ssh_ask.sh [TESTS]     the image: linuxserver's openssh-server, or one made as it is
#                                                       (USER_NAME, USER_PASSWORD, PUBLIC_KEY; sshd at port 2222)
#
#   HOST_IMAGE=this-computer    no container: this computer is the host, with a user (sara), a password and an sshd made
#                    for it. Only as root or with sudo, and only where THROWN_AWAY=yes says that the computer is one that
#                    is thrown away after (a runner of GitHub's)
#   HOST_PROGRAM=P   the program for the host, one that runs there (the image is Alpine: a build for
#                    x86_64-unknown-linux-musl). Without it the cases that need it are not run
#   TESTS            the tests' program of ca-cli (else the newest that cargo built in target/debug)
#   CASES="a b"      which cases to run (all of ssh_ask_cases/*.py)
#   ENGINE=podman    what runs the container (else docker)
#   KEEP=1           the folder with the logs is kept
#
# Your ssh configuration, your known hosts, your keys and Code Arena's folders are not read: each case has its own, and
# made-up words. It ends with 0 when every case passed, 1 when one did not, and 77 where it cannot run.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
engine=${ENGINE:-docker}
cannot() { echo "ssh_ask: $1: not checked" >&2; exit 77; }
[ -n "${HOST_IMAGE:-}" ] || cannot "HOST_IMAGE names no image"
if [ "$HOST_IMAGE" = this-computer ]; then
  [ "${THROWN_AWAY:-}" = yes ] || cannot "a user is made on this computer only where THROWN_AWAY=yes says it is thrown away"
  PATH=$PATH:/usr/sbin:/sbin
  engine=sshd
fi
for tool in ssh ssh-keygen ssh-keyscan python3 "$engine"; do
  command -v "$tool" >/dev/null || cannot "there is no $tool here"
done
[ "$HOST_IMAGE" = this-computer ] || "$engine" image inspect "$HOST_IMAGE" >/dev/null 2>&1 ||
  cannot "there is no image $HOST_IMAGE here"
tests=${1:-}
if [ -z "$tests" ]; then
  # The IDE's own program has the name too: only a tests' program can say its tests.
  debug=$here/../../target/debug
  for p in $(ls -t "$debug"/deps/code_arena-* "$debug"/build/ca-cli/*/out/code_arena-* 2>/dev/null); do
    case $p in *.d) continue ;; esac
    if "$p" --list --ignored 2>/dev/null | grep -q a_window_spoken_to; then tests=$p; break; fi
  done
fi
[ -x "$tests" ] || { echo "ssh_ask: no tests' program: cargo test -p ca-cli --bin code-arena --no-run, and cargo build -p ca-cli --bin code-arena for the program that asks" >&2; exit 2; }
exec python3 -I "$here/ssh_ask.py" "$engine" "$HOST_IMAGE" "$(cd "$(dirname "$tests")" && pwd)/$(basename "$tests")" \
  "$here/ssh_ask_cases"
