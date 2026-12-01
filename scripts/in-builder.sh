#!/bin/sh
# Runs a command in the build image, with this checkout at /src, as the current user.
# Proxy variables are passed on when set (crates.io may need one); local addresses never go through it.
# BUILDER_IMAGE names another image (default code-arena-builder). BUILDER_SANDBOX=1 lets bubblewrap make its sandbox
# inside the container (run_code's safe-mode tests): Docker's seccomp and AppArmor profiles refuse the user namespace
# and the mounts it needs, and its masked /proc refuses a new one.
set -eu
exec docker run --rm -u "$(id -u):$(id -g)" \
  ${HTTPS_PROXY:+-e HTTPS_PROXY="$HTTPS_PROXY"} ${HTTP_PROXY:+-e HTTP_PROXY="$HTTP_PROXY"} \
  -e NO_PROXY=127.0.0.1,localhost,::1 ${CARGO_NET_OFFLINE:+-e CARGO_NET_OFFLINE="$CARGO_NET_OFFLINE"} \
  ${SAFE_TESTS_REQUIRED:+-e SAFE_TESTS_REQUIRED="$SAFE_TESTS_REQUIRED"} \
  ${BUILDER_SANDBOX:+--security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt systempaths=unconfined} \
  -v "$(pwd)":/src -w /src "${BUILDER_IMAGE:-code-arena-builder}" "$@"
