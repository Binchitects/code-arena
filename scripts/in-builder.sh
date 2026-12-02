#!/bin/sh
# Runs a command in the build image, with this checkout at /src, as the current user.
# Proxy variables are passed on when set (crates.io may need one); local addresses never go through it.
# BUILDER_IMAGE names another image (default code-arena-builder, which must hold bubblewrap and python3: rebuild it
# with docker build -t code-arena-builder docker/builder). bubblewrap makes its sandbox inside the container (run_code's
# safe-mode tests), so Docker's seccomp and AppArmor profiles, which refuse the user namespace and the mounts it needs,
# and its masked /proc, which refuses a new one, are left off; and those tests must run (SAFE_TESTS_REQUIRED=1): one
# that cannot fails. BUILDER_SANDBOX=0 keeps Docker's profiles, and SAFE_TESTS_REQUIRED=0 lets the safe-mode tests
# skip where there is no sandbox (both together for a container that cannot make one).
set -eu
sandbox=""
if [ "${BUILDER_SANDBOX:-1}" != 0 ]; then
  sandbox="--security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt systempaths=unconfined"
fi
# shellcheck disable=SC2086
exec docker run --rm -u "$(id -u):$(id -g)" \
  ${HTTPS_PROXY:+-e HTTPS_PROXY="$HTTPS_PROXY"} ${HTTP_PROXY:+-e HTTP_PROXY="$HTTP_PROXY"} \
  -e NO_PROXY=127.0.0.1,localhost,::1 ${CARGO_NET_OFFLINE:+-e CARGO_NET_OFFLINE="$CARGO_NET_OFFLINE"} \
  -e SAFE_TESTS_REQUIRED="${SAFE_TESTS_REQUIRED:-1}" $sandbox \
  -v "$(pwd)":/src -w /src "${BUILDER_IMAGE:-code-arena-builder}" "$@"
