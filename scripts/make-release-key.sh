#!/bin/sh
# For the owner, once: makes the key that signs the releases (SHA256SUMS), so that Code Arena installs a newer version
# of itself without a click. The private half goes into the GitHub secret CODE_ARENA_RELEASE_SIGNING_KEY of the
# environment "release" and into a file that only you can read; the public half into keys/release-keys.pem, to be
# committed before the next tag. Neither is printed. docs/releasing.md says what each is for.
#
#   scripts/make-release-key.sh [BACKUP_FILE [KEYS]]     (default: ~/code-arena-release-key.pem, keys/release-keys.pem)
#
# With a key in KEYS already it stops: a change of key takes two releases (docs/releasing.md).
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
backup=${1:-$HOME/code-arena-release-key.pem}
keys=${2:-$here/../keys/release-keys.pem}
repo=${CODE_ARENA_REPO:-Binchitects/code-arena}

fail() {
  printf 'make-release-key: %s\n' "$*" >&2
  exit 1
}

[ ! -e "$backup" ] || fail "$backup is there already: not overwritten."
[ -f "$keys" ] || fail "$keys is not there."
! grep -q . "$keys" || fail "$keys holds a key already: docs/releasing.md says how one is changed for another."
command -v openssl >/dev/null 2>&1 || fail "it needs openssl."
gh auth status >/dev/null 2>&1 || fail "sign in first: gh auth login"

work=$(mktemp -d "${TMPDIR:-/tmp}/make-release-key.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

(
  umask 077
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -pkeyopt ec_param_enc:named_curve -out "$backup" 2>/dev/null
) || fail "openssl made no key."
openssl pkey -in "$backup" -pubout -out "$work/keys.pem" 2>/dev/null || fail "openssl did not read the key it made ($backup)."

# Tried as the release uses it, before anything depends on it: a list signed with one half and checked with the other.
mkdir "$work/dist"
echo "a list" >"$work/dist/SHA256SUMS"
CODE_ARENA_RELEASE_SIGNING_KEY=$(cat "$backup") sh "$here/release-keys.sh" sign "$work/keys.pem" "$work/dist" >/dev/null ||
  fail "the key does not sign as the release does (left in $backup)."

gh secret set CODE_ARENA_RELEASE_SIGNING_KEY --repo "$repo" --env release <"$backup" ||
  fail "GitHub did not take the secret: nothing depends on this key yet. Delete $backup and start again."
cat "$work/keys.pem" >"$keys"

cat <<SAID
Done.
  $keys now holds the public half: commit it, and make the next release from there.
  $backup is the private half: move it somewhere safe and off this computer (GitHub does not show it again).
  Who has it can release a Code Arena that everybody's installs without a click; without it no release can be signed.
SAID
