#!/bin/sh
# Installs a pinned Code Arena in a task's container (run by an installed-agent adapter, with the network the task has).
# The owner sets both variables; nothing here chooses a version or an address.
#   CODE_ARENA_BINARY_URL    where the Linux binary for this exact version is
#   CODE_ARENA_BINARY_SHA256 its SHA-256: the install stops when the download is not it
set -eu
: "${CODE_ARENA_BINARY_URL:?set the address of the pinned binary}"
: "${CODE_ARENA_BINARY_SHA256:?set the binary's SHA-256}"
curl -fsSL "$CODE_ARENA_BINARY_URL" -o /usr/local/bin/code-arena
echo "$CODE_ARENA_BINARY_SHA256  /usr/local/bin/code-arena" | sha256sum -c -
chmod +x /usr/local/bin/code-arena
code-arena --version
