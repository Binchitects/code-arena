#!/bin/sh
# The Android app's signature, as the release makes it (.github/workflows/release.yml).
#
#   scripts/android-sign.sh cert [CERT]
#       Whether CERT (keys/android-cert.pem when it is not given) holds the app's certificate: one, and nothing else.
#   scripts/android-sign.sh check APK VERSION
#       Whether APK is the app as it is given out: its id is the one in android/app/build.gradle, its version is VERSION
#       (2.13.0, no v), it is no debug build, holds the engine for arm64 phones alone and is laid out for pages of 16 KB.
#   scripts/android-sign.sh sign APK VERSION OUT [CERT]
#       Checks APK as above and signs it into OUT with the private key in CODE_ARENA_ANDROID_KEY (PKCS #8 in DER, as
#       base64: how scripts/android-key.sh puts it into the secret). Then it looks at OUT again: every signature on it
#       must be by CERT. Whatever fails, there is no OUT after it.
#
# Never with a debug key: Android takes an update only when it is signed as the version before it was, and a debug key is
# another one on each machine. The private key is written only to a temporary file readable by this user, and taken away
# at once; it is never printed. It needs openssl, unzip, and aapt2, zipalign and apksigner of the Android build tools
# (android/app/build.gradle names which) under $ANDROID_HOME, or in the folder $ANDROID_BUILD_TOOLS.
set -eu

CDPATH=
root=$(cd "$(dirname "$0")/.." && pwd)
gradle=$root/android/app/build.gradle

fail() {
  printf '::error::android-sign: %s\n' "$*" >&2
  exit 1
}

tmp=""
out=""
finish() {
  [ -z "$tmp" ] || rm -rf "$tmp"
  [ -z "$out" ] || rm -f "$out"
  return 0
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

# What build.gradle says of the app, by its name there: one line, in single quotes.
said() { sed -n "s/^ *$1 = '\\([^']*\\)'.*/\\1/p" "$gradle"; }

cert() {
  [ -f "$1" ] || fail "$1 is not there."
  [ -s "$1" ] || fail "$1 is empty: the app has no key yet. The owner makes it once (scripts/android-key.sh; docs/releasing.md) and it has to be in the commit that is tagged. A version that goes out without the app is named in scripts/release-complete.sh."
  outside=$(awk '/^-----BEGIN CERTIFICATE-----$/ { inside = 1; next } /^-----END CERTIFICATE-----$/ { inside = 0; next } !inside { print }' "$1" | tr -d ' \t\r\n')
  [ -z "$outside" ] && [ "$(grep -c '^-----BEGIN CERTIFICATE-----$' "$1")" = 1 ] || fail "$1 must hold one certificate and nothing else."
  subject=$(openssl x509 -in "$1" -noout -subject 2>/dev/null) || fail "openssl does not read the certificate in $1."
  case $subject in *"Android Debug"*) fail "$1 is a debug key's certificate: the app is never given out with one." ;; esac
}

tools() {
  tools=${ANDROID_BUILD_TOOLS:-${ANDROID_HOME:-/usr/local/lib/android/sdk}/build-tools/$(said buildToolsVersion)}
  for t in aapt2 zipalign apksigner; do
    [ -x "$tools/$t" ] || fail "$t is not in $tools."
  done
}

check() {
  [ -s "$1" ] || fail "$1 is not there, or empty."
  about=$("$tools/aapt2" dump badging "$1") || fail "$1 is no APK that aapt2 reads."
  package=$(printf '%s\n' "$about" | sed -n '/^package: /p')
  id=$(said applicationId)
  [ -n "$id" ] || fail "$gradle names no applicationId."
  # 2.13.0 is 2013000: Android takes only a higher number for an update.
  code=$(printf '%s\n' "${2%%-*}" | awk -F'[.]' 'NF == 3 { print $1 * 1000000 + $2 * 1000 + $3 }')
  case $package in *" name='$id' "*) ;; *) fail "the app's id is not $id: $package" ;; esac
  case $package in *" versionName='$2'"*) ;; *) fail "the app's version is not $2 (versionName in $gradle): $package" ;; esac
  case $package in *" versionCode='$code' "*) ;; *) fail "the app's number for $2 is not $code (versionCode in $gradle): $package" ;; esac
  if printf '%s\n' "$about" | grep -q '^application-debuggable'; then fail "$1 is a debug build."; fi
  libraries=$(unzip -Z1 "$1" | grep '^lib/' | sort | tr '\n' ' ')
  [ "$libraries" = "lib/arm64-v8a/libca_phone_jni.so " ] || fail "$1 holds these libraries, and not the engine for arm64 alone: $libraries"
  unzip -Z1 "$1" | grep -qx assets/page/phone.html || fail "the page is not in $1."
  unzip -Z1 "$1" | grep -qx assets/licences.txt || fail "the licences of what the app is made of are not in $1."
  "$tools/zipalign" -c -P 16 4 "$1" >/dev/null || fail "$1 is not laid out for pages of 16 KB."
}

sign() {
  [ -n "${CODE_ARENA_ANDROID_KEY:-}" ] ||
    fail "CODE_ARENA_ANDROID_KEY is empty: the environment \"release\" has no such secret. The app is not given out with another key (docs/releasing.md, \"The app's key\")."
  (
    umask 077
    printf '%s' "$CODE_ARENA_ANDROID_KEY" | tr -d ' \t\r\n' | openssl base64 -d -A >"$tmp/key.pk8" 2>/dev/null
  ) || fail "CODE_ARENA_ANDROID_KEY is not base64."
  mine=$(openssl pkey -inform DER -in "$tmp/key.pk8" -pubout 2>/dev/null) ||
    fail "CODE_ARENA_ANDROID_KEY is not a private key openssl reads (PKCS #8 in DER, as base64)."
  [ "$mine" = "$(openssl x509 -in "$2" -noout -pubkey)" ] ||
    fail "CODE_ARENA_ANDROID_KEY is not the key of the certificate in $2."
  # Version 4 of the signature is a file of its own beside the APK, which only a developer's computer uses.
  "$tools/apksigner" sign --key "$tmp/key.pk8" --cert "$2" --v4-signing-enabled false --out "$tmp/signed.apk" "$1" ||
    fail "apksigner did not sign."
  rm -f "$tmp/key.pk8"
}

# Every signature on $1 is by the certificate in $2, whichever versions of the scheme it has.
signed_by() {
  prints=$("$tools/apksigner" verify --print-certs "$1") || fail "apksigner does not take the signature it made."
  want=$(openssl x509 -in "$2" -outform DER | openssl dgst -sha256 | sed 's/.*= *//')
  have=$(printf '%s\n' "$prints" | sed -n 's/.*certificate SHA-256 digest: *//p' | sort -u)
  [ -n "$want" ] && [ "$have" = "$want" ] || fail "the APK is signed by $have, and not by the certificate in $2 ($want)."
}

command -v openssl >/dev/null 2>&1 || fail "it needs openssl."
case ${1:-}:$# in
  cert:1 | cert:2) cert "${2:-$root/keys/android-cert.pem}" ;;
  check:3)
    tools
    check "$2" "$3"
    ;;
  sign:4 | sign:5)
    certificate=${5:-$root/keys/android-cert.pem}
    out=$4
    rm -f "$out"
    cert "$certificate"
    tools
    check "$2" "$3"
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/android-sign.XXXXXX")
    sign "$2" "$certificate"
    check "$tmp/signed.apk" "$3"
    signed_by "$tmp/signed.apk" "$certificate"
    mv "$tmp/signed.apk" "$out"
    echo "$out is signed: $(wc -c <"$out" | tr -d ' ') bytes, the certificate's SHA-256 is $have."
    out=""
    ;;
  *) fail "cert [CERT], check APK VERSION or sign APK VERSION OUT [CERT]" ;;
esac
