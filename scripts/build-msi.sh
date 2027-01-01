#!/bin/sh
# Builds dist/code-arena-VERSION-win-x64.msi from the release's win-x64 archive with WiX v4 (`wix`, a .NET tool). Runs on
# Windows (release.yml's job "msi", in Git Bash); on Linux it can only be asked what it would do: --check.
#
#   scripts/build-msi.sh VERSION ARCHIVE_OR_FOLDER [OUT]
#       ARCHIVE_OR_FOLDER: code-arena-VERSION-win-x64.zip, or a folder holding code-arena.exe (and code-arena-ide.exe).
#   scripts/build-msi.sh --version VERSION    prints the MSI's version (x.y.z.0) for a program's version.
#   scripts/build-msi.sh --cargo-version      the same for Cargo.toml's version.
#
# docs/msi.md says what the package is and what has and has not been checked.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)

# x.y.z.0 for x.y.z, and for a pre-release (2.15.0-rc1) the same: Windows Installer compares the first three fields.
msi_version() {
  core=${1%%[-+]*}
  case $core in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "build-msi: '$1' is not a version x.y.z" >&2; return 1 ;;
  esac
  case $core in *[!0-9.]*) echo "build-msi: '$1' is not a version x.y.z" >&2; return 1 ;; esac
  [ "$(printf '%s' "$core" | tr -cd . | wc -c)" -eq 2 ] || { echo "build-msi: '$1' is not a version x.y.z" >&2; return 1; }
  printf '%s.0\n' "$core"
}
cargo_version() { sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -n 1; }

case ${1:-} in
  --version) [ $# -eq 2 ] || { echo "usage: build-msi.sh --version VERSION" >&2; exit 2; }; msi_version "$2"; exit ;;
  --cargo-version) msi_version "$(cargo_version)"; exit ;;
esac
[ $# -ge 2 ] && [ $# -le 3 ] || { echo "usage: build-msi.sh VERSION ARCHIVE_OR_FOLDER [OUT]" >&2; exit 2; }
version=$1
from=$2
out=${3:-$root/dist/code-arena-$version-win-x64.msi}
msiv=$(msi_version "$version")
command -v wix >/dev/null 2>&1 || { echo "build-msi: wix is not installed (dotnet tool install --global wix --version 4.0.5)" >&2; exit 1; }

work=$(mktemp -d "${TMPDIR:-/tmp}/code-arena-msi.XXXXXX")
trap 'rm -rf "$work"' EXIT
if [ -d "$from" ]; then
  src=$from
else
  mkdir "$work/src"
  if command -v unzip >/dev/null 2>&1; then unzip -q "$from" -d "$work/src"; else 7z x -bso0 -o"$work/src" "$from"; fi
  # The archive holds one folder, code-arena-VERSION-win-x64/.
  src=$(dirname "$(find "$work/src" -name code-arena.exe | head -n 1)")
fi
[ -f "$src/code-arena.exe" ] || { echo "build-msi: no code-arena.exe in $from" >&2; exit 1; }
[ -f "$src/LICENSE" ] || cp "$root/LICENSE" "$src/LICENSE"
haside=0
gui=code-arena.exe
if [ -f "$src/code-arena-ide.exe" ]; then haside=1; gui=code-arena-ide.exe; fi

# The licence page wants RTF: the text, with a line a paragraph.
rtf=$work/license.rtf
{
  printf '{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Consolas;}}\\f0\\fs18\n'
  sed -e 's/\\/\\\\/g' -e 's/{/\\{/g' -e 's/}/\\}/g' -e 's/$/\\par/' "$root/LICENSE"
  printf '}\n'
} >"$rtf"

mkdir -p "$(dirname "$out")"
# Paths for wix are Windows' or Git Bash's own; -arch x64 for the 64-bit Program Files.
wix build -arch x64 -ext WixToolset.UI.wixext \
  -d Version="$msiv" -d SourceDir="$src" -d HasIde="$haside" -d Gui="$gui" \
  -d IconFile="$root/assets/icon/code-arena.ico" -d LicenseRtf="$rtf" \
  -o "$out" "$root/packaging/msi/Package.wxs"
[ -s "$out" ] || { echo "build-msi: wix made no $out" >&2; exit 1; }
echo "$out ($msiv)"
