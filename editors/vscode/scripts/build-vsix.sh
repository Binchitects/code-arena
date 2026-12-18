#!/bin/sh
# Builds the extension (and the page, through the web build's vscode mode) into a .vsix, with zip; no vsce.
#   scripts/build-vsix.sh [--binary PATH --target linux-x64] [--out FILE] [--no-page-build] [--allow-stub]
#                         [--no-version-check] [--allow-any-target]
#   --binary PATH      the code-arena program to bundle, staged as bin/<target>/code-arena[.exe]; needs --target
#   --target T         one of the shipped VS Code platforms: linux-x64 linux-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64
#                      (win32-* bundle the program as bin/<target>/code-arena.exe; Windows is a preview, see docs/vscode-publishing.md); needs --binary
#   --allow-any-target also accept the other names VS Code knows (linux-armhf alpine-x64 alpine-arm64 web); tests only
#   --no-version-check do not run the program to compare its --version with package.json (dummy programs in tests).
#                      Without it a win32-* program is run only where it can run (Windows shells; win32-arm64 only on an arm64
#                      Windows); anywhere else the check is skipped with a note
#   --out FILE         where to write the .vsix (a relative path is taken from the directory you run this in)
#   --no-page-build    use an existing web/dist-vscode instead of building it
#   --allow-stub       when the page is missing, ship a stub page (testing only; the package says so)
# SOURCE_DATE_EPOCH (seconds) sets the time stamp of every file in the package; default 2020-01-01. The same inputs give the same bytes.
# PAGE_DIR names another built page folder. TSC and VITE name other tools; by default web/node_modules/.bin/ is used. No downloads are made.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
binary="" target="" out="" build_page=1 stub=0 vcheck=1 anytarget=0
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary=${2:?--binary needs a path}; shift 2 ;;
    --target) target=${2:?--target needs a name}; shift 2 ;;
    --out) out=${2:?--out needs a file}; case "$out" in /*|[A-Za-z]:*|\\*) ;; *) out="$PWD/$out" ;; esac; shift 2 ;;
    --no-page-build) build_page=0; shift ;;
    --allow-stub) stub=1; shift ;;
    --no-version-check) vcheck=0; shift ;;
    --allow-any-target) anytarget=1; shift ;;
    -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
    *) echo "build-vsix: unknown argument $1" >&2; exit 2 ;;
  esac
done
# absolute: unix /x, a Windows drive (D:\a, D:/a) or a UNC path (\\host); git-bash on a runner passes those unchanged
case "$binary" in ""|/*|[A-Za-z]:*|\\*) ;; *) binary="$PWD/$binary" ;; esac
if [ -n "$binary" ] && [ -z "$target" ]; then echo "build-vsix: --binary needs --target (for example --target linux-x64)" >&2; exit 2; fi
if [ -n "$target" ] && [ -z "$binary" ]; then echo "build-vsix: --target needs --binary (a package for one platform must carry that platform's program)" >&2; exit 2; fi
if [ -n "$target" ]; then
  case "$target" in
    linux-x64|linux-arm64|darwin-x64|darwin-arm64|win32-x64|win32-arm64) ;;
    linux-armhf|alpine-x64|alpine-arm64|web)
      if [ "$anytarget" != 1 ]; then
        echo "build-vsix: target '$target' is a VS Code platform but is not shipped (shipped: linux-x64 linux-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64)" >&2; exit 2
      fi ;;
    *) echo "build-vsix: unknown --target '$target' (shipped: linux-x64 linux-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64)" >&2; exit 2 ;;
  esac
fi
if [ -n "$binary" ] && [ ! -f "$binary" ]; then printf 'build-vsix: no such file: %s\n' "$binary" >&2; exit 2; fi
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

if [ "$stub" != 1 ] && grep -q 'Stub page:' media/page/index.html; then
  echo "build-vsix: the page is a stub; build the real page or pass --allow-stub" >&2; exit 1
fi

version=$(node -e 'console.log(JSON.parse(require("fs").readFileSync("package.json","utf8")).version)')
# A Windows program can be run only on Windows (git bash: MINGW/MSYS/CYGWIN), and an arm64 one only on arm64 Windows.
if [ -n "$binary" ] && [ "$vcheck" = 1 ]; then
  case "$target" in
    win32-*)
      host_os=$(uname -s 2>/dev/null || echo unknown)
      host_arch=$(uname -m 2>/dev/null || echo unknown)
      case "$host_os" in
        MINGW*|MSYS*|CYGWIN*)
          if [ "$target" = win32-arm64 ]; then case "$host_arch" in aarch64|arm64|ARM64) ;; *) vcheck=0 ;; esac; fi ;;
        *) vcheck=0 ;;
      esac
      [ "$vcheck" = 1 ] || echo "build-vsix: the $target program cannot run on this machine ($host_os $host_arch); its version is not checked here" >&2 ;;
  esac
fi
if [ -n "$binary" ] && [ "$vcheck" = 1 ]; then
  got=$("$binary" --version 2>/dev/null | grep -Eo '[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?' | head -n 1) || got=""
  if [ "$got" != "$version" ]; then
    echo "build-vsix: the program reports version '${got:-none}' but package.json says $version; the extension and the program must carry the same version" >&2; exit 1
  fi
fi
[ -n "$out" ] || out="$here/code-arena-vscode-$version${target:+-$target}.vsix"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
x="$stage/extension"
mkdir -p "$x"
cp package.json README.md CHANGELOG.md "$x/"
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
# Same inputs, same bytes: fixed modes, fixed time stamps, sorted names, no extra fields.
epoch=${SOURCE_DATE_EPOCH:-1577836800}
node -e '
const fs = require("fs"), path = require("path");
const t = Number(process.argv[2]);
(function walk(d) {
  for (const e of fs.readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    if (e.isDirectory()) { fs.chmodSync(p, 0o755); walk(p); }
    else fs.chmodSync(p, e.name === "code-arena" || e.name === "code-arena.exe" ? 0o755 : 0o644);
    fs.utimesSync(p, t, t);
  }
})(process.argv[1]);
fs.utimesSync(process.argv[1], t, t);
' "$stage" "$epoch"
rm -f "$out"
(cd "$stage" && find '[Content_Types].xml' extension.vsixmanifest extension -type f | LC_ALL=C sort | TZ=UTC zip -X -D -q "$out" -@)
echo "build-vsix: wrote $out"
