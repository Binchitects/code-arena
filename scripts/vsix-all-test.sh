#!/bin/sh
# Tests scripts/vsix-all.sh with release packages made up here (a shell script for a program), a made-up page and no
# network: each platform's .vsix is named code-arena-vscode-VERSION-TARGET.vsix and holds that platform's program
# only (Windows ones from .zip packages, as code-arena.exe); a missing or empty package skips its platform with a warning.
#   sh scripts/vsix-all-test.sh
# It needs node, tar, zip and unzip, and web/node_modules (tsc) as build-vsix.sh does.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/vsix-all-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0
check() {
  what=$1
  shift
  if "$@"; then printf 'ok    %s\n' "$what"; else printf 'FAIL  %s\n' "$what"; failed=$((failed + 1)); fi
}
version=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1],"utf8")).version)' "$repo/editors/vscode/package.json")

mkdir -p "$work/dist" "$work/src" "$work/page"
printf '<!doctype html><html><body>page</body></html>\n' >"$work/page/index.html"
pack() {
  rid=$1
  p=$work/src/code-arena-$version-$rid
  mkdir -p "$p"
  printf '#!/bin/sh\necho %s\n' "$rid" >"$p/code-arena"
  chmod 755 "$p/code-arena"
  printf 'readme\n' >"$p/README.txt"
  tar -czf "$work/dist/code-arena-$version-$rid.tar.gz" -C "$work/src" "code-arena-$version-$rid"
}
for rid in linux-x64-static osx-arm64 osx-x64 linux-x64; do pack "$rid"; done
# win-x64: a .zip package, as scripts/package.sh makes it, with code-arena.exe.
p=$work/src/code-arena-$version-win-x64
mkdir -p "$p"
printf 'MZ fake exe win-x64\n' >"$p/code-arena.exe"
printf 'readme\n' >"$p/README.txt"
(cd "$work/src" && zip -qr "$work/dist/code-arena-$version-win-x64.zip" "code-arena-$version-win-x64")
# win-arm64: a .zip with no program in it.
p=$work/src/code-arena-$version-win-arm64
mkdir -p "$p"
printf 'readme\n' >"$p/README.txt"
(cd "$work/src" && zip -qr "$work/dist/code-arena-$version-win-arm64.zip" "code-arena-$version-win-arm64")
# linux-arm64-static: a package with no program in it.
mkdir -p "$work/src/code-arena-$version-linux-arm64-static"
printf 'readme\n' >"$work/src/code-arena-$version-linux-arm64-static/README.txt"
tar -czf "$work/dist/code-arena-$version-linux-arm64-static.tar.gz" -C "$work/src" "code-arena-$version-linux-arm64-static"

set +e
PAGE_DIR="$work/page" sh "$here/vsix-all.sh" --no-page-build "$work/dist" "$work/out" >"$work/log" 2>&1
rc=$?
set -e
check "it succeeds with a platform missing" [ "$rc" = 0 ]
[ "$rc" = 0 ] || sed 's/^/      | /' "$work/log"
for t in linux-x64 darwin-x64 darwin-arm64; do
  f=$work/out/code-arena-vscode-$version-$t.vsix
  check "$t: a package" [ -f "$f" ]
  check "  holds bin/$t/code-arena only" sh -c "unzip -Z1 '$f' | grep -qx 'extension/bin/$t/code-arena' && [ \"\$(unzip -Z1 '$f' | grep -c '^extension/bin/')\" -le 2 ]"
  check "  with its own program" sh -c "unzip -p '$f' extension/bin/$t/code-arena | grep -q 'echo ${t#*-}\\|echo osx-${t#darwin-}\\|echo linux-x64-static'"
done
check "linux-arm64 (no program in its package): skipped with a warning" sh -c "[ ! -e '$work/out/code-arena-vscode-$version-linux-arm64.vsix' ] && grep -q 'warning.*linux-arm64' '$work/log'"
f=$work/out/code-arena-vscode-$version-win32-x64.vsix
check "win32-x64: a package from the .zip" [ -f "$f" ]
check "  holds bin/win32-x64/code-arena.exe only, with its own program" sh -c "[ \"\$(unzip -Z1 '$f' | grep '^extension/bin/')\" = 'extension/bin/win32-x64/code-arena.exe' ] && unzip -p '$f' extension/bin/win32-x64/code-arena.exe | grep -q 'fake exe win-x64'"
check "  passes vsix-check.sh" sh "$here/vsix-check.sh" "$f" win32-x64
check "  is declared for win32-x64 in its manifest" sh -c "unzip -p '$f' extension.vsixmanifest | grep -q 'TargetPlatform=\"win32-x64\"'"
check "win32-arm64 (no program in its zip): skipped with a warning" sh -c "[ ! -e '$work/out/code-arena-vscode-$version-win32-arm64.vsix' ] && grep -q 'warning.*win32-arm64' '$work/log'"
check "four packages, no more" sh -c "[ \"\$(ls '$work/out' | wc -l | tr -d ' ')\" = 4 ]"
# The release's own readers take no .vsix for an archive: the names are not <version>-<rid>.tar.gz or .zip.
for f in "$work"/out/*.vsix; do
  b=$(basename "$f")
  check "$b is not an installable archive name" sh -c "! printf '%s\n' '$b' | grep -Eq '^code-arena-[0-9A-Za-z.+-]+-[a-z0-9-]+\\.(tar\\.gz|zip)\$'"
done

# build-vsix.sh's own refusals, and a rebuild with the same bytes.
bv=$repo/editors/vscode/scripts/build-vsix.sh
prog=$work/prog
printf '#!/bin/sh\necho "code-arena %s"\n' "$version" >"$prog"
chmod 755 "$prog"
refused() { # refused CODE TEXT ARGS...: build-vsix exits with CODE and says TEXT, and writes no package
  want=$1 text=$2
  shift 2
  rm -f "$work/r.vsix"
  set +e
  PAGE_DIR="$work/page" sh "$bv" --no-page-build "$@" --out "$work/r.vsix" >"$work/r.log" 2>&1
  got=$?
  set -e
  [ "$got" = "$want" ] && grep -q "$text" "$work/r.log" && [ ! -e "$work/r.vsix" ]
}
check "linux-armhf is refused (not shipped)" refused 2 "not shipped" --binary "$prog" --target linux-armhf
check "win32-x64 is taken (the version check is skipped off Windows, with a note)" sh -c "PAGE_DIR='$work/page' sh '$bv' --no-page-build --binary '$prog' --target win32-x64 --out '$work/w.vsix' >'$work/w.log' 2>&1 && sh '$here/vsix-check.sh' '$work/w.vsix' win32-x64 >/dev/null && case \"\$(uname -s)\" in MINGW*|MSYS*|CYGWIN*) true ;; *) grep -q 'cannot run on this machine' '$work/w.log' ;; esac"
# a Windows path (drive or UNC) is absolute: it must not get the current directory put in front (git-bash on a runner passes D:\a\_temp as is)
check "a Windows drive path is not prefixed with the current directory" refused 2 "no such file: D:.a._temp.nothing-here" --binary 'D:\a\_temp\nothing-here\code-arena.exe' --target win32-x64
check "a UNC path is not prefixed with the current directory" refused 2 "no such file: ..host" --binary '\\host\share\code-arena.exe' --target win32-x64
check "an unknown target is refused" refused 2 "unknown --target" --binary "$prog" --target plan9-x64
mkdir -p "$work/stubpage"
printf '<html><body>Stub page: made without the chat page</body></html>\n' >"$work/stubpage/index.html"
check "a stub page is refused" sh -c "PAGE_DIR='$work/stubpage' sh '$bv' --no-page-build --binary '$prog' --target linux-x64 --no-version-check --out '$work/r.vsix' >'$work/r.log' 2>&1; [ \$? = 1 ] && grep -q 'is a stub' '$work/r.log' && [ ! -e '$work/r.vsix' ]"
printf '#!/bin/sh\necho "code-arena 0.0.1"\n' >"$work/old-prog"
chmod 755 "$work/old-prog"
check "a program of another version is refused" refused 1 "must carry the same version" --binary "$work/old-prog" --target linux-x64
check "a program of the extension's version is taken" sh -c "PAGE_DIR='$work/page' sh '$bv' --no-page-build --binary '$prog' --target linux-x64 --out '$work/ok.vsix' >/dev/null 2>&1 && [ -f '$work/ok.vsix' ]"
export SOURCE_DATE_EPOCH=1700000000
check "a rebuild gives the same bytes" sh -c "PAGE_DIR='$work/page' sh '$bv' --no-page-build --binary '$prog' --target linux-x64 --out '$work/a.vsix' >/dev/null 2>&1 && sleep 1 && PAGE_DIR='$work/page' sh '$bv' --no-page-build --binary '$prog' --target linux-x64 --out '$work/b.vsix' >/dev/null 2>&1 && cmp -s '$work/a.vsix' '$work/b.vsix'"
if [ "$failed" -ne 0 ]; then echo "$failed failed"; exit 1; fi
echo "all passed"
