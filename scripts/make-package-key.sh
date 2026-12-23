#!/bin/sh
# For the owner, once: makes the key that signs the apt and dnf repositories, puts its secret half into the GitHub
# secret PACKAGE_SIGNING_KEY and keeps a copy in a file that only you can read. The key is not printed.
#
#   scripts/make-package-key.sh [BACKUP_FILE]     (default: ~/code-arena-package-key.asc)
set -eu
backup=${1:-$HOME/code-arena-package-key.asc}
repo=${CODE_ARENA_REPO:-Binchitects/code-arena}
[ ! -e "$backup" ] || { echo "$backup is there already: not overwritten." >&2; exit 1; }
gh auth status >/dev/null 2>&1 || { echo "Sign in first: gh auth login" >&2; exit 1; }
home=$(mktemp -d)
trap 'gpgconf --homedir "$home" --kill all 2>/dev/null || true; rm -rf "$home"' EXIT
# No passphrase: the release workflow signs with no one there; GitHub keeps the secret encrypted.
gpg --homedir "$home" --batch --quiet --passphrase '' --quick-generate-key 'Code Arena Packages' rsa4096 sign never
umask 077
gpg --homedir "$home" --batch --armor --export-secret-keys >"$backup"
gh secret set PACKAGE_SIGNING_KEY --repo "$repo" <"$backup"
echo "Done. Keep $backup somewhere safe and off this computer: a lost key means every user has to trust a new one."
