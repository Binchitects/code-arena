#!/bin/sh
# A Code Arena release carried to a mirror that cannot reach GitHub (an Arena's mirror of the releases).
#
#   scripts/mirror-release.sh fetch [VERSION]
#       On a machine that reaches GitHub: every file the release's SHA256SUMS lists, the list itself and its
#       signature (SHA256SUMS.sig), downloaded into a new folder code-arena-releases-VERSION/ (here), checked as
#       `verify` checks them, then packed into code-arena-releases-VERSION.tar to carry over. Without VERSION, the
#       latest release.
#   scripts/mirror-release.sh verify FOLDER
#       Where it is unpacked, before it is served: SHA256SUMS.sig must be a signature by Code Arena's release key over
#       SHA256SUMS, every file the list names must be there and match it, the archives must all be of one version,
#       and the folder must hold nothing else. SHA256SUMS is never edited: a release with a system missing (one that
#       did not build) is carried as it is.
#
# The key is the repository's keys/release-keys.pem (CODE_ARENA_RELEASE_KEYS names another file); a release with no
# signature, or no key to check it with, is refused: Code Arena takes only signed releases from a mirror.
# CODE_ARENA_RELEASES names where the releases are (default GitHub's; for tests, a server on 127.0.0.1). It needs
# curl or wget (fetch), openssl, and sha256sum, shasum or openssl.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
releases=${CODE_ARENA_RELEASES:-https://github.com/Binchitects/code-arena/releases}
releases=${releases%/}
keys=${CODE_ARENA_RELEASE_KEYS:-$here/../keys/release-keys.pem}
# The systems the release builds for (release.yml), the -static ones first: their names end like the others'.
RIDS="linux-x64-static linux-arm64-static linux-x64 linux-arm64 osx-arm64 osx-x64 win-x64 win-arm64"

say() { printf '%s\n' "$*"; }
fail() {
  printf 'mirror-release: %s\n' "$*" >&2
  exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

work=""
finish() {
  [ -n "$work" ] && rm -rf "$work"
  return 0
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

fetch() {
  case $1 in
    https://*) proto="--proto =https --proto-redir =https" ;;
    http://127.0.0.1:* | http://localhost:*) proto="" ;;
    *) fail "$1 is not an https address." ;;
  esac
  if has curl; then
    # shellcheck disable=SC2086
    curl -fsSL --retry 2 $proto -o "$2" "$1" || fail "$1 could not be downloaded."
  elif has wget; then
    wget -q -O "$2" "$1" || fail "$1 could not be downloaded."
  else
    fail "it needs curl or wget."
  fi
}

sum_of() {
  if has sha256sum; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif has shasum; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  else
    openssl dgst -sha256 "$1" | sed 's/^.*= *//'
  fi
}

# The names SHA256SUMS lists, one a line (a leading * is sha256sum's binary mark; a line may end in \r).
names_in() {
  awk '{ sub(/\r$/, ""); f = $2; sub(/^\*/, "", f); if (f != "") print f }' "$1"
}

# The version of an archive's name (code-arena-VERSION-RID.tar.gz or .zip), or nothing for another name.
version_of() {
  case $1 in
    code-arena-*.tar.gz) n=${1%.tar.gz} ;;
    code-arena-*.zip) n=${1%.zip} ;;
    *) return 0 ;;
  esac
  n=${n#code-arena-}
  for rid in $RIDS; do
    case $n in
      *-"$rid") printf '%s\n' "${n%-"$rid"}"; return 0 ;;
    esac
  done
}

# The one version the archives SHA256SUMS lists are of, or a failure.
one_version() {
  versions=$(names_in "$1" | while read -r f; do version_of "$f"; done | sort -u)
  [ -n "$versions" ] || fail "SHA256SUMS lists no Code Arena archive."
  case $versions in
    *"
"*) fail "SHA256SUMS lists archives of more than one version: $(printf '%s' "$versions" | tr '\n' ' ')" ;;
  esac
  case $versions in
    *[!0-9A-Za-z.+-]* | [!0-9]*) fail "SHA256SUMS lists an archive whose version ($versions) is not one." ;;
  esac
  printf '%s\n' "$versions"
}

# Whether FOLDER/SHA256SUMS.sig is a signature by one of the release keys over FOLDER/SHA256SUMS.
check_signature() {
  [ -f "$keys" ] || fail "$keys is not there."
  grep -q '^-----BEGIN PUBLIC KEY-----$' "$keys" \
    || fail "$keys holds no release key: Code Arena takes only signed releases from a mirror."
  [ -f "$1/SHA256SUMS.sig" ] || fail "$1 has no SHA256SUMS.sig: Code Arena takes only signed releases from a mirror."
  mkdir -p "$work/keys"
  rm -f "$work"/keys/key.*.pem
  awk -v d="$work/keys" '/^-----BEGIN PUBLIC KEY-----$/ { n++; f = d "/key." n ".pem"; inside = 1 } inside { print > f } /^-----END PUBLIC KEY-----$/ { if (inside) close(f); inside = 0 }' "$keys"
  for k in "$work"/keys/key.*.pem; do
    if openssl dgst -sha256 -verify "$k" -signature "$1/SHA256SUMS.sig" "$1/SHA256SUMS" >/dev/null 2>&1; then
      return 0
    fi
  done
  fail "$1/SHA256SUMS is not signed with Code Arena's release key: it is not mirrored."
}

verify() {
  dir=${1%/}
  [ -d "$dir" ] || fail "$dir is not a folder."
  [ -f "$dir/SHA256SUMS" ] || fail "$dir has no SHA256SUMS."
  check_signature "$dir"
  version=$(one_version "$dir/SHA256SUMS")
  names_in "$dir/SHA256SUMS" >"$work/names"
  while read -r f; do
    case $f in
      */* | .* | *[!0-9A-Za-z._+-]*) fail "SHA256SUMS lists $f, which is not a plain file name." ;;
    esac
    [ -f "$dir/$f" ] || fail "$dir has no $f, which SHA256SUMS lists."
    want=$(awk -v n="$f" '{ sub(/\r$/, ""); g = $2; sub(/^\*/, "", g); if (g == n) print tolower($1) }' "$dir/SHA256SUMS" | sort -u)
    got=$(sum_of "$dir/$f" | tr 'A-F' 'a-f')
    [ "$got" = "$want" ] || fail "$dir/$f does not match SHA256SUMS."
  done <"$work/names"
  for p in "$dir"/* "$dir"/.[!.]*; do
    [ -e "$p" ] || continue
    b=$(basename "$p")
    case $b in SHA256SUMS | SHA256SUMS.sig) continue ;; esac
    grep -qxF -- "$b" "$work/names" || fail "$dir holds $b, which SHA256SUMS does not list."
  done
  say "$dir: Code Arena $version, signed with the release key, $(wc -l <"$work/names" | tr -d ' ') files checked against SHA256SUMS."
}

fetch_release() {
  version=${1:-}
  version=${version#v}
  case $version in
    *[!0-9A-Za-z.+-]*) fail "$version is not a version." ;;
  esac
  if [ -n "$version" ]; then from=$releases/download/v$version; else from=$releases/latest/download; fi
  mkdir "$work/in"
  fetch "$from/SHA256SUMS" "$work/in/SHA256SUMS"
  fetch "$from/SHA256SUMS.sig" "$work/in/SHA256SUMS.sig"
  check_signature "$work/in"
  found=$(one_version "$work/in/SHA256SUMS")
  [ -z "$version" ] || [ "$version" = "$found" ] || fail "the release v$version lists archives of $found."
  version=$found
  # The files of that release by its own tag: the list was read from latest, which could move on meanwhile.
  from=$releases/download/v$version
  out=code-arena-releases-$version
  [ ! -e "$out" ] && [ ! -e "$out.tar" ] || fail "$out or $out.tar is here already."
  names_in "$work/in/SHA256SUMS" >"$work/fetch"
  while read -r f; do
    case $f in
      */* | .* | *[!0-9A-Za-z._+-]*) fail "SHA256SUMS lists $f, which is not a plain file name." ;;
    esac
    say "Downloading $f"
    fetch "$from/$f" "$work/in/$f"
  done <"$work/fetch"
  verify "$work/in"
  mkdir "$out"
  cp "$work/in"/* "$out/"
  tar -cf "$out.tar" "$out"
  rm -rf "$out"
  say "Packed $out.tar: carry it over, then there: tar -xf $out.tar && scripts/mirror-release.sh verify $out"
}

has openssl || fail "it needs openssl."
work=$(mktemp -d "${TMPDIR:-/tmp}/mirror-release.XXXXXX")
case ${1:-} in
  fetch) [ $# -le 2 ] || fail "fetch [VERSION]"; fetch_release "${2:-}" ;;
  verify) [ $# -eq 2 ] || fail "verify FOLDER"; verify "$2" ;;
  *) fail "fetch [VERSION] or verify FOLDER" ;;
esac
