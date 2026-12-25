#!/bin/sh
# Builds the extension (and the page, through the web build's vscode mode) into one .vsix, with zip; no vsce.
# With a program it is the package for one of VS Code's platforms, which needs nothing installed; without, the
# universal one, for the systems that have none of those: it uses the code-arena installed on the machine.
#   scripts/build-vsix.sh [--binary FILE --target T] [--out FILE] [--no-page-build] [--allow-stub]
#   --binary FILE      the code-arena program to put inside (extension/bin/code-arena, .exe on Windows)
#   --target T         the platform it is for: linux-x64 linux-arm64 alpine-x64 alpine-arm64 darwin-x64 darwin-arm64
#                      win32-x64 win32-arm64. The two go together. The program must be for that platform (static on
#                      Linux) and of package.json's version: its file is read for that, it is not run.
#   --out FILE         where to write the .vsix (a relative path is taken from the directory you run this in);
#                      default editors/vscode/code-arena-vscode-VERSION[-T].vsix
#   --no-page-build    use an existing web/dist-vscode instead of building it
#   --allow-stub       when the page is missing, ship a stub page (testing only; the package says so)
# SOURCE_DATE_EPOCH (seconds) sets the time stamp of every file in the package; default 2020-01-01. The same inputs give the same bytes.
# PAGE_DIR names another built page folder. TSC and VITE name other tools; by default web/node_modules/.bin/ is used. No downloads are made.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
out="" binary="" target="" build_page=1 stub=0
while [ $# -gt 0 ]; do
  case "$1" in
    --out) out=${2:?--out needs a file}; case "$out" in /*|[A-Za-z]:*|\\*) ;; *) out="$PWD/$out" ;; esac; shift 2 ;;
    --no-page-build) build_page=0; shift ;;
    --allow-stub) stub=1; shift ;;
    --binary) binary=${2:?--binary needs a file}; case "$binary" in /*|[A-Za-z]:*|\\*) ;; *) binary="$PWD/$binary" ;; esac; shift 2 ;;
    --target) target=${2:?--target needs a name}; shift 2 ;;
    -h|--help) sed -n '2,18p' "$0"; exit 0 ;;
    *) echo "build-vsix: unknown argument $1" >&2; exit 2 ;;
  esac
done
[ -z "$binary$target" ] || { [ -n "$binary" ] && [ -n "$target" ]; } || { echo "build-vsix: --binary and --target go together: a package for one platform carries that platform's program" >&2; exit 2; }
case $target in
  ''|linux-x64|linux-arm64|alpine-x64|alpine-arm64|darwin-x64|darwin-arm64) exe=code-arena ;;
  win32-x64|win32-arm64) exe=code-arena.exe ;;
  *) echo "build-vsix: unknown --target '$target' (linux-x64 linux-arm64 alpine-x64 alpine-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64)" >&2; exit 2 ;;
esac
[ -z "$binary" ] || [ -f "$binary" ] || { echo "build-vsix: no such file: $binary" >&2; exit 2; }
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
[ -n "$out" ] || out="$here/code-arena-vscode-$version${target:+-$target}.vsix"
[ -z "$binary" ] || node "$repo/scripts/vsix-program.js" "$binary" "$target" "$version" || exit 1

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
# What the program inside knows itself by: crates/ca-core/src/inside.rs reads the file beside it.
if [ -n "$binary" ]; then
  mkdir -p "$x/bin"
  cp "$binary" "$x/bin/$exe"
  printf 'vscode\n' > "$x/bin/installed-by"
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
    else fs.chmodSync(p, p === process.argv[3] ? 0o755 : 0o644);
    fs.utimesSync(p, t, t);
  }
})(process.argv[1]);
fs.utimesSync(process.argv[1], t, t);
' "$stage" "$epoch" "$x/bin/$exe"
rm -f "$out"
(cd "$stage" && find '[Content_Types].xml' extension.vsixmanifest extension -type f | LC_ALL=C sort | TZ=UTC zip -X -D -q "$out" -@)
echo "build-vsix: wrote $out"
