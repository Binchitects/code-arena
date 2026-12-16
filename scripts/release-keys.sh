#!/bin/sh
# Code Arena's release key, as the release uses it (.github/workflows/release.yml) and its tests run it.
#
#   scripts/release-keys.sh stamp KEYS FILE...
#       Puts the public keys in KEYS (keys/release-keys.pem) into the installers named (the release's copies of
#       install.sh and install.ps1), between their marks, so that a piped installer carries them.
#   scripts/release-keys.sh sign KEYS DIR
#       Signs DIR/SHA256SUMS into DIR/SHA256SUMS.sig with the private key (PEM) in CODE_ARENA_RELEASE_SIGNING_KEY,
#       then checks the signature with KEYS. With no key in KEYS nothing is signed (and an old SHA256SUMS.sig is
#       taken away); with a key there, an empty CODE_ARENA_RELEASE_SIGNING_KEY, or a private key whose signature
#       none of KEYS takes, fails.
#   scripts/release-keys.sh check KEYS DIR
#       Checks DIR/SHA256SUMS.sig against KEYS.
#
# KEYS holds nothing, or PUBLIC KEY blocks (ECDSA P-256 with an uncompressed point, as openssl pkey -pubout writes
# them: a key written with -conv_form compressed is refused, because the clients refuse it) and nothing else.
# The private key is written only to a temporary file readable by this user, and taken away at once; it is never
# printed. It needs openssl.
set -eu

fail() {
  printf 'release-keys: %s\n' "$*" >&2
  exit 1
}

tmp=""
finish() {
  [ -n "$tmp" ] && rm -rf "$tmp"
  return 0
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

# Whether KEYS holds a key; anything but white space and PUBLIC KEY blocks fails.
has_keys() {
  [ -f "$1" ] || fail "$1 is not there."
  outside=$(awk '/^-----BEGIN PUBLIC KEY-----$/ { inside = 1; next } /^-----END PUBLIC KEY-----$/ { inside = 0; next } !inside { print }' "$1" | tr -d ' \t\r\n')
  [ -z "$outside" ] || fail "$1 holds something besides PUBLIC KEY blocks."
  grep -q '^-----BEGIN PUBLIC KEY-----$' "$1"
}

# What every client takes as a key (crates/ca-cli/src/ide_update/signed.rs, install.ps1): the DER of a P-256
# SubjectPublicKeyInfo up to its point, which follows uncompressed (04, then X and Y): 91 bytes in all.
SPKI_P256=3059301306072a8648ce3d020106082a8648ce3d030107034200
# Each key of KEYS in a file of its own under $tmp/keys/ (the lines from BEGIN to END; blank lines around are not
# part of it), each checked to be a P-256 public key as the clients take it: openssl would also take a compressed
# point, or another encoding of the same key, which the clients refuse, so the bytes in the file are what is checked.
split_keys() {
  mkdir -p "$tmp/keys"
  awk -v d="$tmp/keys" '/^-----BEGIN PUBLIC KEY-----$/ { n++; f = d "/key." n ".pem"; inside = 1 } inside { print > f } /^-----END PUBLIC KEY-----$/ { if (inside) close(f); inside = 0 }' "$1"
  for k in "$tmp"/keys/key.*.pem; do
    [ -f "$k" ] || fail "$1 holds no key."
    der=$(sed '1d;$d' "$k" | tr -d ' \t\r\n' | openssl base64 -d -A 2>/dev/null | od -An -v -tx1 | tr -d ' \n')
    case $der in
      "${SPKI_P256}04"*) [ "${#der}" -eq 182 ] ;;
      *) false ;;
    esac || fail "$1 holds a key that is not an uncompressed ECDSA P-256 public key (as openssl pkey -pubout writes one)."
    openssl pkey -pubin -in "$k" -noout -text 2>/dev/null | grep -Eq 'prime256v1|P-256' \
      || fail "$1 holds a key that is not an uncompressed ECDSA P-256 public key (as openssl pkey -pubout writes one)."
  done
}

# Whether DIR/SHA256SUMS.sig is a signature by one of the keys over DIR/SHA256SUMS.
signed_by() {
  [ -f "$2/SHA256SUMS.sig" ] || return 1
  for k in "$tmp"/keys/key.*.pem; do
    if openssl dgst -sha256 -verify "$k" -signature "$2/SHA256SUMS.sig" "$2/SHA256SUMS" >/dev/null 2>&1; then
      return 0
    fi
  done
  return 1
}

stamp() {
  keys=$1
  shift
  if has_keys "$keys"; then
    split_keys "$keys"
  fi
  for f in "$@"; do
    [ -f "$f" ] || fail "$f is not there."
    awk -v keys="$keys" '
      /^  cat <<'\''RELEASE_KEYS'\''$/ || /^ *\$releaseKeys = @'\''$/ {
        print; marks++
        while ((getline line < keys) > 0) { sub(/\r$/, "", line); print line }
        close(keys); skipping = 1; next
      }
      skipping && (/^RELEASE_KEYS$/ || /^'\''@$/) { skipping = 0; print; next }
      skipping { next }
      { print }
      END { if (marks != 1 || skipping) exit 3 }
    ' "$f" >"$f.stamped" || { rm -f "$f.stamped"; fail "$f does not have one place for the release keys."; }
    mode=$(stat -c %a "$f" 2>/dev/null || stat -f %Lp "$f")
    mv "$f.stamped" "$f"
    chmod "$mode" "$f"
  done
}

sign() {
  keys=$1
  dir=$2
  [ -f "$dir/SHA256SUMS" ] || fail "$dir/SHA256SUMS is not there."
  rm -f "$dir/SHA256SUMS.sig"
  if ! has_keys "$keys"; then
    echo "No release key in $keys: the release is not signed."
    return 0
  fi
  [ -n "${CODE_ARENA_RELEASE_SIGNING_KEY:-}" ] \
    || fail "$keys holds a release key, but CODE_ARENA_RELEASE_SIGNING_KEY is empty (the secret is missing): the release is not made unsigned."
  split_keys "$keys"
  old=$(umask)
  umask 077
  printf '%s\n' "$CODE_ARENA_RELEASE_SIGNING_KEY" >"$tmp/private.pem"
  umask "$old"
  if ! openssl dgst -sha256 -sign "$tmp/private.pem" -out "$dir/SHA256SUMS.sig" "$dir/SHA256SUMS" 2>/dev/null; then
    rm -f "$tmp/private.pem" "$dir/SHA256SUMS.sig"
    fail "SHA256SUMS could not be signed: CODE_ARENA_RELEASE_SIGNING_KEY is not a private key openssl reads."
  fi
  rm -f "$tmp/private.pem"
  if ! signed_by "$keys" "$dir"; then
    rm -f "$dir/SHA256SUMS.sig"
    fail "the signature is not one any key in $keys takes: CODE_ARENA_RELEASE_SIGNING_KEY is not the private key of a key there."
  fi
  echo "SHA256SUMS is signed (SHA256SUMS.sig), and a key in $keys takes the signature."
}

check() {
  keys=$1
  dir=$2
  has_keys "$keys" || fail "$keys holds no release key."
  split_keys "$keys"
  signed_by "$keys" "$dir" || fail "$dir/SHA256SUMS.sig is missing, or not a signature by a key in $keys."
  echo "$dir/SHA256SUMS is signed with a key in $keys."
}

command -v openssl >/dev/null 2>&1 || fail "it needs openssl."
tmp=$(mktemp -d "${TMPDIR:-/tmp}/release-keys.XXXXXX")
case ${1:-} in
  stamp) [ $# -ge 3 ] || fail "stamp KEYS FILE..."; shift; stamp "$@" ;;
  sign) [ $# -eq 3 ] || fail "sign KEYS DIR"; sign "$2" "$3" ;;
  check) [ $# -eq 3 ] || fail "check KEYS DIR"; check "$2" "$3" ;;
  *) fail "stamp KEYS FILE..., sign KEYS DIR or check KEYS DIR" ;;
esac
