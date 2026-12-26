#!/bin/sh
# Whether a release has every file it must have (docs/releasing.md lists them). .github/workflows/release.yml keeps a
# release a draft until this says yes.
#
#   scripts/release-complete.sh VERSION DIR [KEYS]
#       The files in DIR: each there, not empty, and listed in DIR/SHA256SUMS with its own hash.
#   scripts/release-complete.sh VERSION - [KEYS]
#       The names on stdin, one a line (a GitHub release's assets):
#       gh release view vVERSION --json assets -q '.assets[] | select(.state == "uploaded") | .name' | ...
#   scripts/release-complete.sh VERSION --list [KEYS]
#       Prints the list itself. release.yml asks it whether this version has the Android app.
#
# KEYS (keys/release-keys.pem when it is not given): with a key in it the signature SHA256SUMS.sig must be there too.
# Prints what is missing, a line each, and ends with 1; with 0 when nothing is. A file that is not on the list is
# named on stderr and does not count against the release.
set -eu

CDPATH=
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 2 ] && [ $# -le 3 ] || { echo "usage: release-complete.sh VERSION DIR|-|--list [KEYS]" >&2; exit 2; }
version=$1
from=$2
keys=${3:-$root/keys/release-keys.pem}
case $version in
  '' | [!0-9]* | *[!0-9A-Za-z.+~-]*) echo "release-complete: '$version' is not a version (2.10.0, no v)" >&2; exit 2 ;;
esac
[ "$from" = - ] || [ "$from" = --list ] || [ -d "$from" ] || { echo "release-complete: $from is no folder" >&2; exit 2; }

# The versions that go out without the Android app, though they are 2.13.0 or later: this line is the only place that
# says so, and each is named here, with its reason in the commit. Any other waits as a draft until its APK is there,
# signed with the app's key (scripts/android-sign.sh).
WITHOUT_APP=""

from_2_13() {
  printf '%s\n' "$version" | awk -F'[.]' '{ exit !($1 > 2 || ($1 == 2 && $2 + 0 >= 13)) }'
}
with_app() {
  from_2_13 || return 1
  case " $WITHOUT_APP " in *" $version "*) return 1 ;; esac
}

# The systems of release.yml's build matrix (scripts/release-test.sh holds the two together).
wanted() {
  for rid in linux-x64 linux-arm64 linux-x64-static linux-arm64-static osx-x64 osx-arm64; do
    echo "code-arena-$version-$rid.tar.gz"
  done
  for rid in win-x64 win-arm64; do
    echo "code-arena-$version-$rid.zip"
  done
  echo "code-arena-vscode-$version.vsix"
  # With the program inside, from 2.13.0 on: complete-release.yml asks about older ones too.
  if from_2_13; then
    for target in linux-x64 linux-arm64 alpine-x64 alpine-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64; do
      echo "code-arena-vscode-$version-$target.vsix"
    done
  fi
  if with_app; then echo "code-arena-android-$version.apk"; fi
  # Not of a pre-release (2.10.0-rc1): an .rpm of one is not made, and its .deb has a "~" that GitHub writes otherwise.
  case $version in
    *-*) ;;
    *)
      echo "code-arena_${version}_amd64.deb"
      echo "code-arena_${version}_arm64.deb"
      echo "code-arena-$version-1.x86_64.rpm"
      echo "code-arena-$version-1.aarch64.rpm"
      ;;
  esac
  echo "code-arena-packaging-$version.tar.gz"
  echo install.sh
  echo install.ps1
  echo SHA256SUMS
  if grep -q '^-----BEGIN PUBLIC KEY-----' "$keys" 2>/dev/null; then echo SHA256SUMS.sig; fi
}

if [ "$from" = --list ]; then
  wanted
  exit 0
fi
if [ "$from" = - ]; then have=$(cat); else have=$(ls "$from"); fi

missing=0
say() {
  echo "$1"
  missing=$((missing + 1))
}
for f in $(wanted); do
  if ! printf '%s\n' "$have" | grep -qxF -- "$f"; then
    say "$f: missing"
  elif [ "$from" != - ]; then
    if [ ! -s "$from/$f" ]; then
      say "$f: empty"
    elif [ "$f" != SHA256SUMS ] && [ "$f" != SHA256SUMS.sig ] && [ -s "$from/SHA256SUMS" ]; then
      sum=$(sha256sum "$from/$f" | cut -d' ' -f1)
      grep -qxF -- "$sum  $f" "$from/SHA256SUMS" || say "$f: not in SHA256SUMS with its hash"
    fi
  fi
done
printf '%s\n' "$have" | while read -r f; do
  [ -z "$f" ] || wanted | grep -qxF -- "$f" || echo "release-complete: $f is not on the list of a release's files" >&2
done
[ "$missing" -eq 0 ]
