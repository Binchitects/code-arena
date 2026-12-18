#!/bin/sh
# Checks the listing of a .vsix: what a package for TARGET must hold (the manifest, the extension's code, the page, the
# program of TARGET) and what it must not (the sources, the tests, the scripts, the other platforms' programs).
#   scripts/vsix-check.sh FILE.vsix TARGET      (TARGET like linux-x64)
set -eu
[ $# -eq 2 ] || { echo "usage: vsix-check.sh FILE.vsix TARGET" >&2; exit 2; }
file=$1 target=$2
[ -f "$file" ] || { echo "vsix-check: no such file: $file" >&2; exit 2; }
command -v unzip >/dev/null 2>&1 || { echo "vsix-check: unzip is not installed" >&2; exit 2; }
list=$(mktemp "${TMPDIR:-/tmp}/vsix-check.XXXXXX")
trap 'rm -f "$list"' EXIT
unzip -Z1 "$file" >"$list"
bad=0
want() { grep -qxF -- "$1" "$list" || { echo "vsix-check: $file lacks $1" >&2; bad=1; }; }
none() { if grep -q -- "$1" "$list"; then echo "vsix-check: $file holds $2" >&2; bad=1; fi; }
want '[Content_Types].xml'
want 'extension.vsixmanifest'
want 'extension/package.json'
want 'extension/CHANGELOG.md'
want 'extension/README.md'
want 'extension/resources/icon.svg'
want 'extension/resources/chat.svg'
want 'extension/resources/icon.png'
want 'extension/out/extension.js'
want 'extension/media/page/index.html'
case "$target" in win32-*) exe=code-arena.exe ;; *) exe=code-arena ;; esac
want "extension/bin/$target/$exe"
none '^extension/src/' "sources"
none '^extension/test/' "tests"
none '^extension/scripts/' "scripts"
none '\.map$' "source maps"
others=$(grep '^extension/bin/' "$list" | grep -v "^extension/bin/$target/" || true)
[ -z "$others" ] || { echo "vsix-check: $file holds another platform's program: $others" >&2; bad=1; }
[ "$bad" = 0 ] || exit 1
echo "vsix-check: $file holds what a $target package should ($(wc -l <"$list" | tr -d ' ') entries)"
