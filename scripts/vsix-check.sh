#!/bin/sh
# Checks the listing of the .vsix: what the universal package must hold (the manifest, the extension's code, the page,
# the README, the changelog, the icons) and what it must not: a program (no bin/, nothing named code-arena), a platform
# (no TargetPlatform in the manifest), the sources, the tests, the scripts, a README picture a registry refuses.
#   scripts/vsix-check.sh FILE.vsix
set -eu
[ $# -eq 1 ] || { echo "usage: vsix-check.sh FILE.vsix" >&2; exit 2; }
file=$1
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
want 'extension/LICENSE.txt'
want 'extension/resources/icon.svg'
want 'extension/resources/chat.svg'
want 'extension/resources/icon.png'
want 'extension/out/extension.js'
want 'extension/media/page/index.html'
none '^extension/bin/' "a bin folder: the extension carries no program"
none '/bin/' "a bin folder"
none '\(^\|/\)code-arena\(\.exe\)\?$' "a program (a file named code-arena)"
none '^extension/src/' "sources"
none '^extension/test/' "tests"
none '^extension/scripts/' "scripts"
none '\.map$' "source maps"
manifest=$(unzip -p "$file" extension.vsixmanifest)
case $manifest in *TargetPlatform*) echo "vsix-check: $file is made for one platform (TargetPlatform in its manifest); the package is universal" >&2; bad=1 ;; esac
case $manifest in *'Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace"'*) ;; *) echo "vsix-check: $file does not declare ExtensionKind workspace (it must run where the folder is)" >&2; bad=1 ;; esac
unzip -p "$file" extension/package.json | grep -q '"extensionKind"' || { echo "vsix-check: extension/package.json has no extensionKind" >&2; bad=1; }
# The Marketplace refuses a README with an SVG picture, and a relative link shows nothing in a package not made by its tool.
pictures=$(unzip -p "$file" extension/README.md | grep -oE '!\[[^]]*\]\([^)]*\)|<img[^>]*>' || true)
if printf '%s\n' "$pictures" | grep -qi '\.svg'; then echo "vsix-check: the README of $file has an SVG picture; use PNG" >&2; bad=1; fi
if [ -n "$pictures" ] && printf '%s\n' "$pictures" | grep -qv 'https://'; then echo "vsix-check: a picture in the README of $file is not an https address" >&2; bad=1; fi
[ "$bad" = 0 ] || exit 1
echo "vsix-check: $file holds what the universal package should ($(wc -l <"$list" | tr -d ' ') entries, no program)"
