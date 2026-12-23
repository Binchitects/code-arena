#!/bin/sh
# Makes the signed apt and dnf repositories of every release, as files to put on two GitHub releases:
#
#   scripts/publish-repos.sh IN_DIR OUT_DIR
#
# IN_DIR holds one folder per release, named as its tag (v2.6.0), with that release's .deb and .rpm files. The
# packages are not copied: the indexes name them by TAG/FILE below the releases' download address, so every version
# stays installable from the release it came with.
#
#   OUT_DIR/apt/       Packages, Packages.gz, Release, Release.gpg, InRelease, code-arena-archive-keyring.asc
#                      (the release tagged "apt": a flat repository, `deb URL apt/`)
#   OUT_DIR/repodata/  repomd.xml, repomd.xml.asc, the indexes, code-arena.asc
#                      (the release tagged "repodata": dnf's baseurl is the download address itself)
#
# CODE_ARENA_PACKAGE_KEY_ID names the secret key that gpg holds and signs with. It is required: nothing unsigned is
# made. No key is made here (scripts/make-package-key.sh is the owner's).
set -eu

CDPATH=
fail() {
  printf 'publish-repos: %s\n' "$*" >&2
  exit 1
}

[ $# -eq 2 ] || fail "usage: publish-repos.sh IN_DIR OUT_DIR"
in=$(cd "$1" && pwd) || fail "$1 is not a folder."
mkdir -p "$2"
out=$(cd "$2" && pwd)
key=${CODE_ARENA_PACKAGE_KEY_ID:-}
[ -n "$key" ] || fail "CODE_ARENA_PACKAGE_KEY_ID is not set: nothing unsigned is published."
for tool in gpg dpkg-scanpackages; do
  command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed."
done
# APT_ONLY=1 leaves dnf out, for a machine without createrepo_c.
apt_only=${APT_ONLY:-}
[ -n "$apt_only" ] || command -v createrepo_c >/dev/null 2>&1 || fail "createrepo_c is not installed."

sign() { gpg --batch --yes --pinentry-mode loopback --default-key "$key" "$@" || fail "gpg could not sign with $key."; }

rm -rf "$out/apt" "$out/repodata"
mkdir -p "$out/apt"
(cd "$in" && dpkg-scanpackages --multiversion . /dev/null 2>/dev/null) | sed 's|^Filename: \./|Filename: |' >"$out/apt/Packages"
[ -s "$out/apt/Packages" ] || fail "$in holds no .deb file."
gzip -9n -c "$out/apt/Packages" >"$out/apt/Packages.gz"
# Written outside the folder first, so that Release does not list itself.
release=$(mktemp)
trap 'rm -f "$release"' EXIT
{
  printf 'Origin: Code Arena\nLabel: Code Arena\nSuite: apt\nCodename: apt\n'
  printf 'Date: %s\n' "$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S UTC')"
  printf 'Architectures: amd64 arm64\nSHA256:\n'
  for f in Packages Packages.gz; do
    printf ' %s %s %s\n' "$(sha256sum "$out/apt/$f" | cut -d' ' -f1)" "$(wc -c <"$out/apt/$f" | tr -d ' ')" "$f"
  done
} >"$release"
cp "$release" "$out/apt/Release"
chmod 644 "$out/apt/Release"
sign --clearsign -o "$out/apt/InRelease" "$out/apt/Release"
sign --armor --detach-sign -o "$out/apt/Release.gpg" "$out/apt/Release"
gpg --batch --yes --armor --export "$key" >"$out/apt/code-arena-archive-keyring.asc"
[ -s "$out/apt/code-arena-archive-keyring.asc" ] || fail "the public key could not be exported."

if [ -z "$apt_only" ]; then
  createrepo_c --quiet --general-compress-type=gz -o "$out" "$in"
  sign --armor --detach-sign -o "$out/repodata/repomd.xml.asc" "$out/repodata/repomd.xml"
  cp "$out/apt/code-arena-archive-keyring.asc" "$out/repodata/code-arena.asc"
fi
printf 'publish-repos: %s: %s apt packages\n' "$out" "$(grep -c '^Package:' "$out/apt/Packages")"
