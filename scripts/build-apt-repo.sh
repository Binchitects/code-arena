#!/bin/sh
# Makes an apt repository from .deb files:
#
#   scripts/build-apt-repo.sh DEB_DIR REPO_DIR
#
#   REPO_DIR/pool/main/c/code-arena/*.deb
#   REPO_DIR/dists/stable/main/binary-ARCH/Packages, Packages.gz   (ARCH: every architecture the .deb files have)
#   REPO_DIR/dists/stable/Release
#   REPO_DIR/dists/stable/InRelease, Release.gpg, REPO_DIR/code-arena-archive-keyring.asc   (only when signing)
#
# Signing happens only when CODE_ARENA_APT_KEY_ID names a secret key that gpg already holds (GNUPGHOME and the
# passphrase, if any, are the environment's; CODE_ARENA_APT_GPG_PASSPHRASE_FILE names a file holding it for a batch
# run). No key is ever made here. Without it, the repository is made unsigned and the script says so: an unsigned
# repository is for trying only (apt refuses it unless the source says [trusted=yes]); publish a signed one.
# The Packages stanzas are made from each .deb's control file with dpkg-deb when it is installed, else with ar and tar.
set -eu

CDPATH=
fail() {
  printf 'build-apt-repo: %s\n' "$*" >&2
  exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

[ $# -eq 2 ] || fail "usage: build-apt-repo.sh DEB_DIR REPO_DIR"
debs=$1
repo=$2
[ -d "$debs" ] || fail "$debs is not a folder."
debs=$(cd "$debs" && pwd)
mkdir -p "$repo"
repo=$(cd "$repo" && pwd)
set -- "$debs"/*.deb
[ -f "$1" ] || fail "$debs holds no .deb file."
suite=${CODE_ARENA_APT_SUITE:-stable}
component=main
key=${CODE_ARENA_APT_KEY_ID:-}

work=$(mktemp -d "${TMPDIR:-/tmp}/build-apt-repo.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

# The control file of a .deb, on stdout.
control_of() {
  if has dpkg-deb; then
    dpkg-deb -f "$1"
  else
    d=$work/ctl.$$
    rm -rf "$d"
    mkdir -p "$d"
    (cd "$d" && ar x "$1")
    for c in "$d"/control.tar.*; do
      case $c in
        *.gz) tar -xzOf "$c" ./control ;;
        *.xz) tar -xJOf "$c" ./control ;;
        *.zst) tar --zstd -xOf "$c" ./control ;;
        *) fail "$1's control archive ($c) is in a format this script cannot read." ;;
      esac
    done
    rm -rf "$d"
  fi
}

field_of() { control_of "$1" | sed -n "s/^$2: *//p" | head -1; }

rm -rf "$repo/pool" "$repo/dists"
mkdir -p "$repo/pool/$component/c/code-arena"
for deb in "$debs"/*.deb; do cp "$deb" "$repo/pool/$component/c/code-arena/"; done

archs=""
for deb in "$repo/pool/$component/c/code-arena"/*.deb; do
  a=$(field_of "$deb" Architecture)
  [ -n "$a" ] || fail "$deb has no Architecture."
  case " $archs " in *" $a "*) ;; *) archs="$archs $a" ;; esac
done
archs=${archs# }

for a in $archs; do
  d=$repo/dists/$suite/$component/binary-$a
  mkdir -p "$d"
  : >"$d/Packages"
  for deb in "$repo/pool/$component/c/code-arena"/*.deb; do
    [ "$(field_of "$deb" Architecture)" = "$a" ] || continue
    rel=pool/$component/c/code-arena/$(basename "$deb")
    {
      control_of "$deb" | sed '/^$/d'
      printf 'Filename: %s\n' "$rel"
      printf 'Size: %s\n' "$(wc -c <"$deb" | tr -d ' ')"
      printf 'MD5sum: %s\n' "$(md5sum "$deb" | cut -d' ' -f1)"
      printf 'SHA256: %s\n' "$(sha256sum "$deb" | cut -d' ' -f1)"
      printf '\n'
    } >>"$d/Packages"
  done
  gzip -9n -c "$d/Packages" >"$d/Packages.gz"
done

# Release: the suite's metadata and the hashes of every index.
rel=$repo/dists/$suite/Release
{
  printf 'Origin: Code Arena\n'
  printf 'Label: Code Arena\n'
  printf 'Suite: %s\n' "$suite"
  printf 'Codename: %s\n' "$suite"
  printf 'Date: %s\n' "$(date -u '+%a, %d %b %Y %H:%M:%S UTC')"
  printf 'Architectures: %s\n' "$archs"
  printf 'Components: %s\n' "$component"
  printf 'Description: Code Arena, Farzan Arena'"'"'s coding agent\n'
  for algo in MD5Sum:md5sum SHA256:sha256sum; do
    printf '%s:\n' "${algo%%:*}"
    (cd "$repo/dists/$suite" && find "$component" -type f | sort | while IFS= read -r f; do
      printf ' %s %16s %s\n' "$(${algo##*:} "$f" | cut -d' ' -f1)" "$(wc -c <"$f" | tr -d ' ')" "$f"
    done)
  done
} >"$rel"

if [ -n "$key" ]; then
  has gpg || fail "CODE_ARENA_APT_KEY_ID is set but gpg is not installed."
  gpg_args="--batch --yes --pinentry-mode loopback"
  [ -n "${CODE_ARENA_APT_GPG_PASSPHRASE_FILE:-}" ] && gpg_args="$gpg_args --passphrase-file $CODE_ARENA_APT_GPG_PASSPHRASE_FILE"
  # shellcheck disable=SC2086
  gpg $gpg_args --default-key "$key" --clearsign -o "$repo/dists/$suite/InRelease" "$rel" \
    || fail "gpg could not sign with $key (is the secret key in this GNUPGHOME?)."
  # shellcheck disable=SC2086
  gpg $gpg_args --default-key "$key" --detach-sign --armor -o "$repo/dists/$suite/Release.gpg" "$rel" \
    || fail "gpg could not sign with $key."
  # The public half only: what a user's apt is told to trust.
  gpg --batch --yes --armor --export "$key" >"$repo/code-arena-archive-keyring.asc"
  [ -s "$repo/code-arena-archive-keyring.asc" ] || fail "the public key $key could not be exported."
  printf 'build-apt-repo: %s signed with %s\n' "$repo" "$key"
else
  rm -f "$repo/dists/$suite/InRelease" "$repo/dists/$suite/Release.gpg" "$repo/code-arena-archive-keyring.asc"
  printf 'build-apt-repo: %s is NOT signed (CODE_ARENA_APT_KEY_ID is not set): for trying only, do not publish it.\n' "$repo" >&2
fi
printf 'build-apt-repo: %s: %s\n' "$repo" "$archs"
