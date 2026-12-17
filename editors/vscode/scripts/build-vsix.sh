#!/bin/sh
# Builds the extension (and the page, through the web build's vscode mode) into a .vsix, with zip; no vsce.
#   scripts/build-vsix.sh [--binary PATH --target linux-x64] [--out FILE] [--no-page-build] [--allow-stub]
#   --binary PATH      the code-arena program to bundle, staged as bin/<target>/code-arena[.exe]; needs --target
#   --target T         VS Code platform name, like linux-x64, linux-arm64, darwin-arm64, win32-x64; needs --binary
#   --out FILE         where to write the .vsix (a relative path is taken from the directory you run this in)
#   --no-page-build    use an existing web/dist-vscode instead of building it
#   --allow-stub       when the page is missing, ship a stub page (testing only; the package says so)
# PAGE_DIR names another built page folder. TSC and VITE name other tools; by default web/node_modules/.bin/ is used. No downloads are made.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
binary="" target="" out="" build_page=1 stub=0
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary=${2:?--binary needs a path}; shift 2 ;;
    --target) target=${2:?--target needs a name}; shift 2 ;;
    --out) out=${2:?--out needs a file}; case "$out" in /*) ;; *) out="$PWD/$out" ;; esac; shift 2 ;;
    --no-page-build) build_page=0; shift ;;
    --allow-stub) stub=1; shift ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "build-vsix: unknown argument $1" >&2; exit 2 ;;
  esac
done
case "$binary" in ""|/*) ;; *) binary="$PWD/$binary" ;; esac
if [ -n "$binary" ] && [ -z "$target" ]; then echo "build-vsix: --binary needs --target (for example --target linux-x64)" >&2; exit 2; fi
if [ -n "$target" ] && [ -z "$binary" ]; then echo "build-vsix: --target needs --binary (a package for one platform must carry that platform's program)" >&2; exit 2; fi
if [ -n "$target" ] && ! printf '%s\n' "$target" | grep -Eq '^[a-z0-9]+-[a-z0-9]+$'; then
  echo "build-vsix: bad --target '$target': expected <os>-<arch> in lower case, like linux-x64" >&2; exit 2
fi
if [ -n "$binary" ] && [ ! -f "$binary" ]; then echo "build-vsix: no such file: $binary" >&2; exit 2; fi
for t in zip node; do command -v "$t" >/dev/null 2>&1 || { echo "build-vsix: $t is not installed" >&2; exit 2; }; done
page=${PAGE_DIR:-$repo/web/dist-vscode}
tsc=${TSC:-$repo/web/node_modules/.bin/tsc}
vite=${VITE:-$repo/web/node_modules/.bin/vite}
[ -x "$tsc" ] || { echo "build-vsix: tsc not found at $tsc (run npm ci in web/ or set TSC)" >&2; exit 2; }

cd "$here"
rm -rf out
"$tsc" -p .

# The page: web/dist-vscode, from vite's vscode mode.
if [ "$build_page" = 1 ]; then
  if [ -x "$vite" ]; then
    rm -rf "$repo/web/dist-vscode"  # never package a page left over from an earlier build
    if ! (cd "$repo/web" && "$vite" build --mode vscode --outDir dist-vscode); then
      [ "$stub" = 1 ] || { echo "build-vsix: the page build failed" >&2; exit 1; }
      echo "build-vsix: the page build failed; --allow-stub given, going on" >&2
    fi
  elif [ "$stub" != 1 ]; then
    echo "build-vsix: vite not found at $vite (run npm ci in web/ or set VITE)" >&2; exit 1
  fi
fi
rm -rf media
mkdir -p media/page
if [ -f "$page/index.html" ]; then
  cp -R "$page/." media/page/
elif [ "$stub" = 1 ]; then
  echo "build-vsix: web/dist-vscode is missing; shipping a STUB page" >&2
  printf '%s\n' '<!doctype html><html><head><meta charset="utf-8"></head><body><p>Stub page: this package was built without the chat page.</p></body></html>' > media/page/index.html
else
  echo "build-vsix: web/dist-vscode/index.html is missing. Build it ('vite build --mode vscode --outDir dist-vscode' in web/) or pass --allow-stub for a test package." >&2
  exit 1
fi

version=$(node -e 'console.log(JSON.parse(require("fs").readFileSync("package.json","utf8")).version)')
[ -n "$out" ] || out="$here/code-arena-$version${target:+-$target}.vsix"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
x="$stage/extension"
mkdir -p "$x"
cp package.json README.md .vscodeignore "$x/"
cp "$repo/LICENSE" "$x/LICENSE.txt"
cp -R resources "$x/resources"
mkdir -p "$x/out"
cp out/*.js "$x/out/"
cp -R media "$x/media"
if [ -n "$binary" ]; then
  case "$target" in win32-*) exe=code-arena.exe ;; *) exe=code-arena ;; esac
  mkdir -p "$x/bin/$target"
  cp "$binary" "$x/bin/$target/$exe"
  chmod 755 "$x/bin/$target/$exe"
fi
node scripts/vsix-manifest.js "$stage" "$target"
rm -f "$out"
(cd "$stage" && zip -X -D -q -r "$out" '[Content_Types].xml' extension.vsixmanifest extension)
echo "build-vsix: wrote $out"
