#!/bin/sh
# Tests the VS Code extension's packaging: build-vsix.sh makes ONE universal .vsix (the same for every platform, with no
# program inside), vsix-check.sh accepts it and refuses what it must not hold, the old per-platform options are refused,
# and a rebuild gives the same bytes. A made-up page, no network, nothing installed.
#   sh scripts/vsix-all-test.sh
# It needs node, zip and unzip, and web/node_modules (tsc) as build-vsix.sh does.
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
bv=$repo/editors/vscode/scripts/build-vsix.sh
vc=$here/vsix-check.sh

mkdir -p "$work/page"
printf '<!doctype html><html><body>page</body></html>\n' >"$work/page/index.html"
f=$work/code-arena-vscode-$version.vsix
export SOURCE_DATE_EPOCH=1700000000
set +e
PAGE_DIR="$work/page" sh "$bv" --no-page-build --out "$f" >"$work/b.log" 2>&1
rc=$?
set -e
check "one package is built" sh -c "[ '$rc' = 0 ] && [ -f '$f' ]"
[ "$rc" = 0 ] || sed 's/^/      | /' "$work/b.log"
check "  vsix-check.sh accepts it" sh "$vc" "$f"
check "  it holds the manifest, README, CHANGELOG, licence, icons, code and page" sh -c "
  for e in '[Content_Types].xml' extension.vsixmanifest extension/package.json extension/README.md extension/CHANGELOG.md extension/LICENSE.txt \
    extension/resources/icon.svg extension/resources/chat.svg extension/resources/icon.png extension/out/extension.js extension/media/page/index.html; do
    unzip -Z1 '$f' | grep -qxF \"\$e\" || { echo \"lacks \$e\"; exit 1; }
  done"
check "  no bin/ folder and no file named code-arena or code-arena.exe" sh -c "! unzip -Z1 '$f' | grep -E '(^|/)bin(/|\$)|(^|/)code-arena(\\.exe)?\$'"
check "  no sources, tests, scripts or source maps" sh -c "! unzip -Z1 '$f' | grep -E '^extension/(src|test|scripts)/|\\.map\$'"
check "  no TargetPlatform: it is the same for every platform" sh -c "! unzip -p '$f' extension.vsixmanifest | grep -q TargetPlatform"
check "  declared for the workspace side (it runs where the folder is)" sh -c "unzip -p '$f' extension.vsixmanifest | grep -q 'Microsoft.VisualStudio.Code.ExtensionKind\" Value=\"workspace\"' && unzip -p '$f' extension/package.json | grep -q '\"workspace\"'"
check "  the version is the extension's" sh -c "unzip -p '$f' extension.vsixmanifest | grep -q 'Version=\"$version\"'"
check "  the README says Code Arena must be installed on the host, and mentions no bundled program" sh -c "unzip -p '$f' extension/README.md | grep -q 'Install Code Arena on the machine where your folder is, then open this view' && ! unzip -p '$f' extension/README.md | grep -qi 'bundled\\|code-arena-vscode-<version>-<platform>'"
check "  its name is not an installable archive name" sh -c "! printf '%s\n' '$(basename "$f")' | grep -Eq '^code-arena-[0-9A-Za-z.+-]+-[a-z0-9-]+\\.(tar\\.gz|zip)\$'"
check "  the default file name is code-arena-vscode-VERSION.vsix" grep -q 'code-arena-vscode-\$version.vsix' "$bv"

# A README picture a registry refuses, or that would show nothing, is refused.
readme_with() { # readme_with TEXT WORDS: with TEXT at the README's end the check says WORDS and fails
  rm -rf "$work/rp"; mkdir -p "$work/rp/extension"; cp "$f" "$work/rp/p.vsix"
  { unzip -p "$f" extension/README.md; printf '%s\n' "$1"; } >"$work/rp/extension/README.md"
  (cd "$work/rp" && zip -q p.vsix extension/README.md)
  if sh "$vc" "$work/rp/p.vsix" >"$work/rp.log" 2>&1; then return 1; fi
  grep -q "$2" "$work/rp.log"
}
check "a README with an SVG picture is refused" readme_with '![x](https://example.invalid/x.svg)' 'SVG picture'
check "a README with a relative picture is refused" readme_with '![x](resources/x.png)' 'not an https address'

# The old per-platform options are refused, with words, and no package is written.
refused() { # refused TEXT ARGS...: build-vsix exits 2, says TEXT, writes no package
  text=$1
  shift
  rm -f "$work/r.vsix"
  set +e
  PAGE_DIR="$work/page" sh "$bv" --no-page-build "$@" --out "$work/r.vsix" >"$work/r.log" 2>&1
  got=$?
  set -e
  [ "$got" = 2 ] && grep -q "$text" "$work/r.log" && [ ! -e "$work/r.vsix" ]
}
check "--binary is refused (the package carries no program)" refused "carries no program" --binary /bin/sh
check "--target is refused" refused "same for every platform" --target linux-x64
check "--allow-any-target is refused" refused "is gone" --allow-any-target
check "--no-version-check is refused" refused "is gone" --no-version-check
check "an unknown argument is refused" refused "unknown argument" --nonsense

mkdir -p "$work/stubpage"
printf '<html><body>Stub page: made without the chat page</body></html>\n' >"$work/stubpage/index.html"
check "a stub page is refused" sh -c "PAGE_DIR='$work/stubpage' sh '$bv' --no-page-build --out '$work/r.vsix' >'$work/r.log' 2>&1; [ \$? = 1 ] && grep -q 'is a stub' '$work/r.log' && [ ! -e '$work/r.vsix' ]"
check "a missing page is refused" sh -c "PAGE_DIR='$work/none' sh '$bv' --no-page-build --out '$work/r.vsix' >'$work/r.log' 2>&1; [ \$? = 1 ] && [ ! -e '$work/r.vsix' ]"
check "a rebuild gives the same bytes" sh -c "sleep 1 && PAGE_DIR='$work/page' sh '$bv' --no-page-build --out '$work/b.vsix' >/dev/null 2>&1 && cmp -s '$f' '$work/b.vsix'"

# vsix-check.sh refuses what a universal package must not hold, and what it must.
bad() { # bad NAME TEXT: a package made from the good one with a change; vsix-check exits 1 and says TEXT
  sh -c "$3" >/dev/null 2>&1 || return 1
  set +e
  sh "$vc" "$work/$1.vsix" >"$work/c.log" 2>&1
  got=$?
  set -e
  [ "$got" = 1 ] && grep -q "$2" "$work/c.log"
}
mkdir -p "$work/x/extension/bin/linux-x64"
printf '#!/bin/sh\n' >"$work/x/extension/bin/linux-x64/code-arena"
check "a package with a bundled program is refused" bad withbin "bin" "cp '$f' '$work/withbin.vsix' && cd '$work/x' && zip -q '$work/withbin.vsix' extension/bin/linux-x64/code-arena"
mkdir -p "$work/y/extension"
printf 'x\n' >"$work/y/extension/code-arena.exe"
check "a program anywhere in the package is refused" bad withexe "a program" "cp '$f' '$work/withexe.vsix' && cd '$work/y' && zip -q '$work/withexe.vsix' extension/code-arena.exe"
check "a package without its README is refused" bad noreadme "lacks extension/README.md" "cp '$f' '$work/noreadme.vsix' && zip -q -d '$work/noreadme.vsix' extension/README.md"
check "a package without its CHANGELOG is refused" bad nochange "lacks extension/CHANGELOG.md" "cp '$f' '$work/nochange.vsix' && zip -q -d '$work/nochange.vsix' extension/CHANGELOG.md"
check "a package without an icon is refused" bad noicon "lacks extension/resources/icon.png" "cp '$f' '$work/noicon.vsix' && zip -q -d '$work/noicon.vsix' extension/resources/icon.png"
mkdir -p "$work/z"
unzip -q "$f" -d "$work/z/u"
sed 's/<Identity /<Identity TargetPlatform="linux-x64" /' "$work/z/u/extension.vsixmanifest" >"$work/z/m" && cp "$work/z/m" "$work/z/u/extension.vsixmanifest"
check "a package made for one platform is refused" bad onlyone "universal" "cd '$work/z/u' && zip -q -r '$work/onlyone.vsix' ."
check "a missing file is refused" sh -c "! sh '$vc' '$work/nowhere.vsix' >/dev/null 2>&1"
check "no argument is refused" sh -c "! sh '$vc' >/dev/null 2>&1"
if [ "$failed" -ne 0 ]; then echo "$failed failed"; exit 1; fi
echo "all passed"
