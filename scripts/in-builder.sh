#!/bin/sh
# Runs a command in the build image, with this checkout at /src, as the current user.
# Proxy variables are passed on when set (crates.io may need one); local addresses never go through it.
# BUILDER_IMAGE names another image (default code-arena-builder). Docker's seccomp and AppArmor profiles and its
# masked /proc stay on, so cargo, build scripts and proc macros run confined, and run_code's safe-mode tests, which
# need bubblewrap's sandbox (a user namespace and mounts those refuse), say they skipped. BUILDER_SANDBOX=1 lifts
# those three for the run so that bubblewrap can make its sandbox in the container, and requires the safe-mode tests
# to run (SAFE_TESTS_REQUIRED=1: one that cannot fails); the image must then hold bubblewrap and python3 (rebuild it:
# docker build -t code-arena-builder docker/builder). SAFE_TESTS_REQUIRED, set, wins over either default.
set -eu
sandbox=""
required=0
if [ "${BUILDER_SANDBOX:-0}" != 0 ]; then
  sandbox="--security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt systempaths=unconfined"
  required=1
fi
# shellcheck disable=SC2086
exec docker run --rm -u "$(id -u):$(id -g)" \
  ${HTTPS_PROXY:+-e HTTPS_PROXY="$HTTPS_PROXY"} ${HTTP_PROXY:+-e HTTP_PROXY="$HTTP_PROXY"} \
  -e NO_PROXY=127.0.0.1,localhost,::1 ${CARGO_NET_OFFLINE:+-e CARGO_NET_OFFLINE="$CARGO_NET_OFFLINE"} \
  -e SAFE_TESTS_REQUIRED="${SAFE_TESTS_REQUIRED:-$required}" $sandbox \
  -v "$(pwd)":/src -w /src "${BUILDER_IMAGE:-code-arena-builder}" "$@"
