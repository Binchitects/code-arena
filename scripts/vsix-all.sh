#!/bin/sh
# The VS Code extension's packages: the universal one, and one for each platform with the program inside, taken from
# the release's archives (scripts/package.sh made them). Nothing is compiled but the page and the extension.
#
#   scripts/vsix-all.sh [--no-page-build] [ARCHIVES_DIR [OUT_DIR]]      (both default to dist)
#
# The program of code-arena-VERSION-RID.tar.gz (.zip for Windows) goes into OUT_DIR/code-arena-vscode-VERSION-TARGET.vsix;
# VERSION is editors/vscode/package.json's. Linux and Alpine get the static build, which runs on any Linux. The
# launcher of the native window and the Mac's app are left out. Each package is looked through (scripts/vsix-check.sh).
# One that cannot be made is said and the others are made all the same; the end is then 1.
set -eu
CDPATH=
repo=$(cd "$(dirname "$0")/.." && pwd)
page=
while [ $# -gt 0 ]; do
  case $1 in
    --no-page-build) page=--no-page-build; shift ;;
    -h | --help) sed -n '2,13p' "$0"; exit 0 ;;
    -*) echo "vsix-all: unknown argument $1" >&2; exit 2 ;;
    *) break ;;
  esac
done
[ $# -le 2 ] || { echo "vsix-all: too many arguments" >&2; exit 2; }
from=${1:-dist}
out=${2:-dist}
[ -d "$from" ] || { echo "vsix-all: $from is not a folder" >&2; exit 2; }
mkdir -p "$out"
from=$(cd "$from" && pwd)
out=$(cd "$out" && pwd)
version=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")).version)' "$repo/editors/vscode/package.json")
case $version in '' | *[!0-9A-Za-z.+-]*) echo "vsix-all: '$version' in editors/vscode/package.json is no version" >&2; exit 1 ;; esac

lost=0
lost() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$*"; else echo "vsix-all: $*" >&2; fi
  lost=$((lost + 1))
}
work=$(mktemp -d "${TMPDIR:-/tmp}/vsix-all.XXXXXX")
trap 'rm -rf "$work"' EXIT

# make FILE TARGET ARGS...: built, looked through, and only then in OUT_DIR.
make() {
  file=$1 target=$2
  shift 2
  if sh "$repo/editors/vscode/scripts/build-vsix.sh" $page "$@" --out "$work/$file" && sh "$repo/scripts/vsix-check.sh" "$work/$file" "$target"; then
    mv -f "$work/$file" "$out/$file"
  else
    lost "no VS Code package for $target"
  fi
}
make "code-arena-vscode-$version.vsix" universal
page=--no-page-build # it is built now
for pair in linux-x64:linux-x64-static linux-arm64:linux-arm64-static alpine-x64:linux-x64-static alpine-arm64:linux-arm64-static \
  darwin-x64:osx-x64 darwin-arm64:osx-arm64 win32-x64:win-x64 win32-arm64:win-arm64; do
  target=${pair%%:*}
  name=code-arena-$version-${pair#*:}
  case $target in win32-*) archive=$name.zip exe=code-arena.exe ;; *) archive=$name.tar.gz exe=code-arena ;; esac
  if [ ! -f "$from/$archive" ]; then
    lost "no $archive: no VS Code package for $target"
    continue
  fi
  d=$work/$target
  mkdir "$d"
  case $archive in
    # The whole of it: an archiver of Windows may write the names with "\", which unzip puts right as it unpacks and
    # which no name asked for would match.
    *.zip) unzip -q "$from/$archive" -d "$d" >/dev/null 2>&1 || true ;;
    *) tar -xzf "$from/$archive" -C "$d" "$name/$exe" 2>/dev/null || true ;;
  esac
  if [ -f "$d/$name/$exe" ]; then
    make "code-arena-vscode-$version-$target.vsix" "$target" --binary "$d/$name/$exe" --target "$target"
  else
    lost "$archive holds no $exe: no VS Code package for $target"
  fi
  rm -rf "$d"
done
[ "$lost" -eq 0 ] || { echo "vsix-all: $lost of 9 packages could not be made" >&2; exit 1; }
echo "vsix-all: all 9 packages are in $out"
