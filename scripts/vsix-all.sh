#!/bin/sh
# The VS Code extension's packages (one .vsix a platform), each carrying the program of the release package of its
# platform, taken from the packages scripts/package.sh made.
#
#   scripts/vsix-all.sh [--no-page-build] [PACKAGES_DIR [OUT_DIR]]      (both default to dist)
#
# For each of linux-x64, linux-arm64, darwin-x64, darwin-arm64, win32-x64 and win32-arm64 it takes
# code-arena-VERSION-RID.tar.gz (.zip for the win-x64 and win-arm64 rids, extracted with unzip) in PACKAGES_DIR
# (VERSION is editors/vscode/package.json's; the Linux ones are the static packages, which run on any Linux) and
# writes OUT_DIR/code-arena-vscode-VERSION-TARGET.vsix. A platform whose package is missing, or holds no program, is
# skipped with a warning, so the rest are still made. The program is not run to read its version (a macOS or arm64
# program cannot run on the machine that builds the packages): the package's name carries the version it was built as. The page is built once (--no-page-build: it is built already).
# Windows is a preview: its stdio guard is proven only by CI on Windows (docs/editor-protocol.md).
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
page=""
while [ $# -gt 0 ]; do
  case "$1" in
    --no-page-build) page=--no-page-build; shift ;;
    -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
    -*) echo "vsix-all: unknown argument $1" >&2; exit 2 ;;
    *) break ;;
  esac
done
[ $# -le 2 ] || { echo "vsix-all: too many arguments" >&2; exit 2; }
pkgs=${1:-dist}
out=${2:-dist}
[ -d "$pkgs" ] || { echo "vsix-all: $pkgs is not a folder" >&2; exit 2; }
mkdir -p "$out"
pkgs=$(cd "$pkgs" && pwd)
out=$(cd "$out" && pwd)
version=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1],"utf8")).version)' "$repo/editors/vscode/package.json")
case $version in ""|*[!0-9A-Za-z.+-]*) echo "vsix-all: bad version '$version' in editors/vscode/package.json" >&2; exit 1 ;; esac

warn() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning::$*"; else echo "vsix-all: warning: $*" >&2; fi
}
work=$(mktemp -d "${TMPDIR:-/tmp}/vsix-all.XXXXXX")
trap 'rm -rf "$work"' EXIT

made=0
for pair in darwin-x64:osx-x64 darwin-arm64:osx-arm64 linux-x64:linux-x64-static linux-arm64:linux-arm64-static win32-x64:win-x64 win32-arm64:win-arm64; do
  target=${pair%%:*}
  rid=${pair#*:}
  name=code-arena-$version-$rid
  case $rid in win-*) ext=zip exe=code-arena.exe ;; *) ext=tar.gz exe=code-arena ;; esac
  archive=$pkgs/$name.$ext
  if [ ! -f "$archive" ]; then
    warn "no $name.$ext: no VS Code package for $target"
    continue
  fi
  d=$work/$target
  mkdir -p "$d"
  if [ "$ext" = zip ]; then
    command -v unzip >/dev/null 2>&1 || { echo "vsix-all: unzip is not installed (needed for $name.zip)" >&2; exit 2; }
    unzip -q -o "$archive" "$name/$exe" -d "$d" 2>/dev/null || true
  else
    tar -xzf "$archive" -C "$d" "$name/$exe" 2>/dev/null || true
  fi
  if [ ! -f "$d/$name/$exe" ]; then
    warn "$name.$ext holds no $name/$exe: no VS Code package for $target"
    continue
  fi
  "$repo/editors/vscode/scripts/build-vsix.sh" $page --no-version-check --binary "$d/$name/$exe" --target "$target" \
    --out "$out/code-arena-vscode-$version-$target.vsix"
  page=--no-page-build
  made=$((made + 1))
done
echo "vsix-all: $made package(s) made in $out"
