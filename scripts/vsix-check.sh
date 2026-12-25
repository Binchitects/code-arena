#!/bin/sh
# Checks what a .vsix holds: the manifest, the extension's code, the page, the README, the changelog, the licence, the
# icons, and nothing else (no sources, tests, scripts, or a README picture a registry refuses).
#   scripts/vsix-check.sh FILE.vsix [TARGET]
# Two kinds are known, by the TargetPlatform in the manifest:
# - the universal package: no platform, and no program;
# - the package for one of VS Code's platforms: the program for it, which runs (its mode in the zip), is of the
#   extension's version, and has the file beside it that says it is the extension's (crates/ca-core/src/inside.rs).
#   The program is read, not run (scripts/vsix-program.js); one for this very machine is asked its version too, unless
#   VSIX_CHECK_RUN=no (the tests' made-up programs).
# TARGET is what it must be made for: a platform's name, or "universal".
set -eu
{ [ $# -ge 1 ] && [ $# -le 2 ]; } || { echo "usage: vsix-check.sh FILE.vsix [TARGET|universal]" >&2; exit 2; }
file=$1
[ -f "$file" ] || { echo "vsix-check: no such file: $file" >&2; exit 2; }
for t in unzip node; do command -v "$t" >/dev/null 2>&1 || { echo "vsix-check: $t is not installed" >&2; exit 2; }; done
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/vsix-check.XXXXXX")
trap 'rm -rf "$work"' EXIT
list=$work/list
unzip -Z1 "$file" >"$list"
bad=0
say() { echo "vsix-check: $file $*" >&2; bad=1; }
want() { grep -qxF -- "$1" "$list" || say "lacks $1"; }
none() { if grep -q -- "$1" "$list"; then say "holds $2"; fi; }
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
none '^extension/src/' "sources"
none '^extension/test/' "tests"
none '^extension/scripts/' "scripts"
none '\.map$' "source maps"

manifest=$(unzip -p "$file" extension.vsixmanifest)
target=$(printf '%s\n' "$manifest" | sed -n 's/.*<Identity [^>]*TargetPlatform="\([^"]*\)".*/\1/p')
version=$(unzip -p "$file" extension/package.json | node -e 'console.log(JSON.parse(require("fs").readFileSync(0, "utf8")).version)')
case $manifest in *" Version=\"$version\" "*) ;; *) say "says another version in its manifest than in package.json ($version)" ;; esac
if [ $# -eq 2 ] && [ "${target:-universal}" != "$2" ]; then say "is made for ${target:-every platform (it is universal)}, not for $2"; fi

exe='' kind="the universal package, no program"
case $target in
  '')
    none '^extension/bin/' "a bin folder: the universal package carries no program"
    none '\(^\|/\)code-arena\(\.exe\)\?$' "a program (a file named code-arena)" ;;
  linux-x64 | linux-arm64 | alpine-x64 | alpine-arm64 | darwin-x64 | darwin-arm64) exe=extension/bin/code-arena ;;
  win32-x64 | win32-arm64) exe=extension/bin/code-arena.exe ;;
  *) say "is made for $target, which is none of the platforms it is released for" ;;
esac
if [ -n "$exe" ]; then
  kind="the package for $target, with its program"
  want "$exe"
  want extension/bin/installed-by
  if grep -qxF -- "$exe" "$list"; then
    unzip -p "$file" "$exe" >"$work/program"
    node "$here/vsix-program.js" "$work/program" "$target" "$version" || say "holds another program than it must"
    case $exe in
      *.exe) ;;
      *) unzip -Z "$file" "$exe" | grep -q '^-rwxr-xr-x ' || say "holds a program that is not executable" ;;
    esac
    case $target:$(uname -s)-$(uname -m)${VSIX_CHECK_RUN:+-$VSIX_CHECK_RUN} in
      linux-x64:Linux-x86_64 | alpine-x64:Linux-x86_64 | linux-arm64:Linux-aarch64 | alpine-arm64:Linux-aarch64 | \
        darwin-x64:Darwin-x86_64 | darwin-arm64:Darwin-arm64)
        chmod 755 "$work/program"
        said=$("$work/program" --version 2>&1) || true
        [ "$said" = "code-arena $version" ] || say "holds a program that says '$said' when it is asked its version, not 'code-arena $version'"
        kind="$kind (it runs here)" ;;
    esac
  fi
  [ "$(unzip -p "$file" extension/bin/installed-by 2>/dev/null)" = vscode ] || say "does not say beside its program that it is the extension's (bin/installed-by)"
fi
# Whatever else is in it was put there by mistake.
others=$(grep -vxE '\[Content_Types\]\.xml|extension\.vsixmanifest|extension/((package\.json|README\.md|CHANGELOG\.md|LICENSE\.txt)|(resources|out|media)/.*|bin/(code-arena(\.exe)?|installed-by))' "$list" || true)
[ -z "$others" ] || say "holds what is no part of a package:" $others
[ "$(grep -c '^extension/bin/' "$list")" = "$([ -n "$exe" ] && echo 2 || echo 0)" ] || say "holds another number of files in bin than it must"

case $manifest in *'Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace"'*) ;; *) say "does not declare ExtensionKind workspace (it must run where the folder is)" ;; esac
unzip -p "$file" extension/package.json | grep -q '"extensionKind"' || say "has no extensionKind in extension/package.json"
# The Marketplace refuses a README with an SVG picture, and a relative link shows nothing in a package not made by its tool.
pictures=$(unzip -p "$file" extension/README.md | grep -oE '!\[[^]]*\]\([^)]*\)|<img[^>]*>' || true)
if printf '%s\n' "$pictures" | grep -qi '\.svg'; then say "has an SVG picture in its README; use PNG"; fi
if [ -n "$pictures" ] && printf '%s\n' "$pictures" | grep -qv 'https://'; then say "has a picture in its README that is not an https address"; fi
[ "$bad" = 0 ] || exit 1
echo "vsix-check: $file holds what it should ($(wc -l <"$list" | tr -d ' ') entries): $kind"
