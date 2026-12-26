#!/bin/sh
# For the owner, once in the app's life: makes the key that signs the Android app. The private half goes into the GitHub
# secret CODE_ARENA_ANDROID_KEY of the environment "release" and into a file that only you can read; the certificate, which
# is public, into keys/android-cert.pem, to be committed before the next tag. The key is not printed.
#
#   scripts/android-key.sh [BACKUP_FILE [CERT]]     (default: ~/code-arena-android-key.pem, keys/android-cert.pem)
#
# It can never be changed for another: Android takes a new version of an app only when it is signed with the same key. So
# with a certificate in CERT already it stops. It needs openssl, and gh signed in as an owner of the repository.
# docs/releasing.md ("The app's key") says how the secret is set again from the backup.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
backup=${1:-$HOME/code-arena-android-key.pem}
cert=${2:-$here/../keys/android-cert.pem}
repo=${CODE_ARENA_REPO:-Binchitects/code-arena}

fail() {
  printf 'android-key: %s\n' "$*" >&2
  exit 1
}

[ -f "$cert" ] || fail "$cert is not there."
! grep -q . "$cert" || fail "$cert holds a certificate already, and the app's key cannot be changed for another."
# The file of a run that ended well holds the certificate too: then the key is made, whatever this checkout's $cert says,
# and another one would be a key no phone takes. A run that was cut off leaves the key alone: nothing was signed with it.
if [ -e "$backup" ]; then
  if grep -q '^-----BEGIN CERTIFICATE-----$' "$backup"; then
    fail "$backup holds the app's key and its certificate: the key is made, and no other is. $cert is empty here: put the certificate back with
  sed -n '/BEGIN CERTIFICATE/,/END CERTIFICATE/p' $backup > $cert"
  fi
  fail "$backup is there already: not overwritten. It holds a key and no certificate, as after a run of this script that was cut off: no app was signed with that key. Move the file away and run this again, which sets the secret anew."
fi
command -v openssl >/dev/null 2>&1 || fail "it needs openssl."
gh auth status >/dev/null 2>&1 || fail "sign in first: gh auth login"

work=$(mktemp -d "${TMPDIR:-/tmp}/android-key.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

# RSA with 4096 bits, and a certificate of its own for 30 years: Android asks no authority, only that both stay the same.
(
  umask 077
  openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:4096 -out "$backup" 2>/dev/null
) || fail "openssl made no key."
openssl req -new -x509 -key "$backup" -sha256 -days 10957 -subj "/CN=Code Arena/O=Binchitects" -out "$work/cert.pem" 2>/dev/null ||
  fail "openssl made no certificate (the key is left in $backup)."
sh "$here/android-sign.sh" cert "$work/cert.pem" || fail "the certificate is not one the release takes (the key is left in $backup)."

# As apksigner wants it: PKCS #8 in DER, without a password. A secret is text, so it goes as base64.
(
  umask 077
  openssl pkcs8 -topk8 -nocrypt -in "$backup" -outform DER -out "$work/key.pk8" 2>/dev/null &&
    openssl base64 -A -in "$work/key.pk8" -out "$work/secret"
) || fail "openssl did not read the key it made ($backup)."
[ "$(openssl pkey -inform DER -in "$work/key.pk8" -pubout 2>/dev/null)" = "$(openssl x509 -in "$work/cert.pem" -noout -pubkey)" ] ||
  fail "the key and its certificate do not fit (left in $backup)."

gh secret set CODE_ARENA_ANDROID_KEY --repo "$repo" --env release <"$work/secret" ||
  fail "GitHub did not take the secret: nothing depends on this key yet. Delete $backup and start again."
# The certificate stands in the backup too: with it that one file is enough, should the repository be lost.
cat "$work/cert.pem" >>"$backup"
cat "$work/cert.pem" >"$cert"

cat <<SAID
Done.
  $cert now holds the certificate: commit it, and make the next release from there.
  $backup is the private key: put two copies in two safe places off this computer (GitHub does not show it again), and
  then delete this one. Without it nobody who has the app can ever get a newer version of it; who has it can make a
  version that their phones take for ours.
  Its SHA-256, to compare: $(openssl x509 -in "$cert" -outform DER | openssl dgst -sha256 | sed 's/.*= *//')
SAID
