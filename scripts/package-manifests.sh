#!/bin/sh
# Renders every package manager's manifest from the templates in packaging/ for one release:
#
#   scripts/package-manifests.sh VERSION [SUMS_FILE]
#
# VERSION is the release's (2.1.0, no v). SUMS_FILE is the release's SHA256SUMS (default dist/SHA256SUMS): the hashes
# of its program archives are put into the manifests. The result is in $PACKAGING_OUT (default dist/packaging), one
# folder per tool. PACKAGING_TOOLS="rpm deb" renders only those (no SUMS_FILE is needed when none of them holds a
# hash). RELEASE_DATE (YYYY-MM-DD) is the release's date, today's (UTC) when unset; SOURCE_DATE_EPOCH, when set, gives it.
#
# Templates are the files named *.in under packaging/TOOL/ (subfolders too); README.md files are copied as they are.
# A placeholder is @NAME@:
#   @VERSION@              the version
#   @DATE@                 the release date, YYYY-MM-DD
#   @DATE_RPM@             the release date as an RPM changelog has it ("Sat Dec 19 2026")
#   @SHA256_RID@           the archive's SHA-256, lowercase hex; @SHA256UP_RID@ uppercase; @SRI_RID@ "sha256-" and base64
#   RID is the archive's system with - as _ and capitals: LINUX_X64, LINUX_ARM64, LINUX_X64_STATIC, LINUX_ARM64_STATIC,
#   OSX_X64, OSX_ARM64, WIN_X64, WIN_ARM64.
# A placeholder left unfilled (an archive that SUMS_FILE does not list) fails the run: nothing half-made is kept.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
RIDS="linux-x64 linux-arm64 linux-x64-static linux-arm64-static osx-x64 osx-arm64 win-x64 win-arm64"

fail() {
  printf 'package-manifests: %s\n' "$*" >&2
  exit 1
}

[ $# -ge 1 ] && [ $# -le 2 ] || fail "usage: package-manifests.sh VERSION [SUMS_FILE]"
version=$1
sums=${2:-$root/dist/SHA256SUMS}
case $version in
  '' | [!0-9]* | *[!0-9A-Za-z.+~-]*) fail "'$version' is not a version (2.1.0, no v)." ;;
esac
out=${PACKAGING_OUT:-$root/dist/packaging}
tools=${PACKAGING_TOOLS:-}

if [ -n "${RELEASE_DATE:-}" ]; then
  date_iso=$RELEASE_DATE
elif [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
  date_iso=$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y-%m-%d 2>/dev/null || date -u -r "$SOURCE_DATE_EPOCH" +%Y-%m-%d)
else
  date_iso=$(date -u +%Y-%m-%d)
fi
case $date_iso in
  [0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]) ;;
  *) fail "'$date_iso' is not a date (YYYY-MM-DD)." ;;
esac
date_rpm=$(date -u -d "$date_iso" '+%a %b %d %Y' 2>/dev/null || date -u -j -f %Y-%m-%d "$date_iso" '+%a %b %d %Y')

# The SRI body (base64 of the raw digest) of a 64-digit hex hash, in plain sh: each byte is made with an octal escape.
sri_of() {
  h=$1
  octal=""
  while [ -n "$h" ]; do
    byte=${h%"${h#??}"}
    h=${h#??}
    octal="$octal$(printf '\\%03o' "$((0x$byte))")"
  done
  # shellcheck disable=SC2059
  printf "$octal" | base64 | tr -d '\n'
}

# The sed script that fills the placeholders.
work=$(mktemp -d "${TMPDIR:-/tmp}/package-manifests.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP
script=$work/fill.sed
{
  printf 's|@VERSION@|%s|g\n' "$version"
  printf 's|@DATE@|%s|g\n' "$date_iso"
  printf 's|@DATE_RPM@|%s|g\n' "$date_rpm"
  # The name in an rpm's %changelog: CODE_ARENA_RPM_PACKAGER ("Name <mail>"), else the placeholder the README names.
  packager=${CODE_ARENA_RPM_PACKAGER:-Code Arena Packagers <packagers@example.invalid>}
  printf 's|@PACKAGER_RPM@|%s|g\n' "$(printf '%s' "$packager" | sed 's/[&|\\]/\\&/g')"
} >"$script"

if [ -f "$sums" ]; then
  for rid in $RIDS; do
    case $rid in win-*) ext=zip ;; *) ext=tar.gz ;; esac
    name=code-arena-$version-$rid.$ext
    # The line whose file is exactly this name (a leading * is sha256sum's binary mark; a line may end in \r).
    hash=$(awk -v n="$name" '{ sub(/\r$/, ""); f = $2; sub(/^\*/, "", f); if (f == n) { print $1; exit } }' "$sums")
    [ -n "$hash" ] || continue
    case $hash in *[!0-9a-fA-F]* | '') fail "the hash of $name is not hex." ;; esac
    [ "${#hash}" -eq 64 ] || fail "the hash of $name is not 64 characters."
    lower=$(printf '%s' "$hash" | tr 'A-F' 'a-f')
    upper=$(printf '%s' "$lower" | tr 'a-f' 'A-F')
    sri=sha256-$(sri_of "$lower")
    key=$(printf '%s' "$rid" | tr 'a-z-' 'A-Z_')
    {
      printf 's|@SHA256_%s@|%s|g\n' "$key" "$lower"
      printf 's|@SHA256UP_%s@|%s|g\n' "$key" "$upper"
      printf 's|@SRI_%s@|%s|g\n' "$key" "$sri"
    } >>"$script"
  done
elif [ -z "$tools" ]; then
  fail "$sums is not there: pass the release's SHA256SUMS."
fi

rm -rf "$out.partial"
mkdir -p "$out.partial"
for dir in "$root"/packaging/*/; do
  tool=$(basename "$dir")
  if [ -n "$tools" ]; then
    case " $tools " in *" $tool "*) ;; *) continue ;; esac
  fi
  (cd "$dir" && find . -type f | sort) | while IFS= read -r f; do
    f=${f#./}
    case $f in
      *.in)
        mkdir -p "$out.partial/$tool/$(dirname "${f%.in}")"
        sed -f "$script" "$dir/$f" >"$out.partial/$tool/${f%.in}"
        if [ -x "$dir/$f" ]; then chmod 755 "$out.partial/$tool/${f%.in}"; fi
        ;;
      *)
        mkdir -p "$out.partial/$tool/$(dirname "$f")"
        cp "$dir/$f" "$out.partial/$tool/$f"
        ;;
    esac
  done
done

# Nothing may be left unfilled: an archive missing from SHA256SUMS fails here, not in a package manager later.
left=$(grep -rEl '@(VERSION|DATE|DATE_RPM|PACKAGER_RPM|SHA256_[A-Z0-9_]+|SHA256UP_[A-Z0-9_]+|SRI_[A-Z0-9_]+)@' "$out.partial" 2>/dev/null || true)
if [ -n "$left" ]; then
  names=$(grep -rhoE '@(SHA256|SHA256UP|SRI)_[A-Z0-9_]+@' "$out.partial" | sort -u | tr '\n' ' ')
  rm -rf "$out.partial"
  fail "unfilled placeholders ($names): $sums lacks those archives of $version."
fi
rm -rf "$out"
mv "$out.partial" "$out"
printf 'package-manifests: %s rendered for %s into %s\n' "$(ls "$out" | tr '\n' ' ')" "$version" "$out"
