#!/bin/sh
# Tests the VS Code extension's packaging: build-vsix.sh makes the universal .vsix, with no program inside, and one for a
# platform with its program; vsix-all.sh makes them all from a release's archives; vsix-check.sh accepts them and refuses
# what they must not hold; and a rebuild gives the same bytes. A made-up page and made-up programs, which are no more
# than their files' heads and the version: no network, nothing installed, none of them is run.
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
check "  its README says where the program comes from in both kinds of package" sh -c "unzip -p '$f' extension/README.md | grep -q 'the program inside' && unzip -p '$f' extension/README.md | grep -q 'Install Code Arena on the machine where your folder is, then open this view'"
check "  its name is not an installable archive name" sh -c "! printf '%s\n' '$(basename "$f")' | grep -Eq '^code-arena-[0-9A-Za-z.+-]+-[a-z0-9-]+\\.(tar\\.gz|zip)\$'"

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

refused() { # refused CODE TEXT ARGS...: build-vsix ends with CODE, says TEXT, writes no package
  code=$1 text=$2
  shift 2
  rm -f "$work/r.vsix"
  set +e
  PAGE_DIR="$work/page" sh "$bv" --no-page-build "$@" --out "$work/r.vsix" >"$work/r.log" 2>&1
  got=$?
  set -e
  [ "$got" = "$code" ] && grep -q -- "$text" "$work/r.log" && [ ! -e "$work/r.vsix" ] || { sed 's/^/      | /' "$work/r.log"; return 1; }
}
check "an unknown argument is refused" refused 2 "unknown argument" --nonsense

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
mkdir -p "$work/x/extension/bin"
printf '#!/bin/sh\n' >"$work/x/extension/bin/code-arena"
check "a universal package with a program is refused" bad withbin "carries no program" "cp '$f' '$work/withbin.vsix' && cd '$work/x' && zip -q '$work/withbin.vsix' extension/bin/code-arena"
mkdir -p "$work/y/extension"
printf 'x\n' >"$work/y/extension/code-arena.exe"
check "a program anywhere in the package is refused" bad withexe "a program" "cp '$f' '$work/withexe.vsix' && cd '$work/y' && zip -q '$work/withexe.vsix' extension/code-arena.exe"
check "a package without its README is refused" bad noreadme "lacks extension/README.md" "cp '$f' '$work/noreadme.vsix' && zip -q -d '$work/noreadme.vsix' extension/README.md"
check "a package without its CHANGELOG is refused" bad nochange "lacks extension/CHANGELOG.md" "cp '$f' '$work/nochange.vsix' && zip -q -d '$work/nochange.vsix' extension/CHANGELOG.md"
check "a package without an icon is refused" bad noicon "lacks extension/resources/icon.png" "cp '$f' '$work/noicon.vsix' && zip -q -d '$work/noicon.vsix' extension/resources/icon.png"
mkdir -p "$work/z"
unzip -q "$f" -d "$work/z/u"
sed 's/<Identity /<Identity TargetPlatform="linux-x64" /' "$work/z/u/extension.vsixmanifest" >"$work/z/m" && cp "$work/z/m" "$work/z/u/extension.vsixmanifest"
check "a package that says it is for a platform and holds no program is refused" bad onlyone "lacks extension/bin/code-arena" "cd '$work/z/u' && zip -q -r '$work/onlyone.vsix' ."

check "a missing file is refused" sh -c "! sh '$vc' '$work/nowhere.vsix' >/dev/null 2>&1"
check "no argument is refused" sh -c "! sh '$vc' >/dev/null 2>&1"
# ---- the packages with a program ----

# A release's are made on Linux. Windows keeps no mode that says "executable", so the packages for the others are not
# made there; ci.yml makes and checks its own one.
case $(uname -s) in
  MINGW* | MSYS* | CYGWIN*)
    [ "$failed" -eq 0 ] || { echo "$failed failed"; exit 1; }
    echo "all passed; the packages with a program are not tested on Windows"
    exit 0 ;;
esac

# program FILE KIND MACHINE VERSION [loader|unsigned]: a file with a program's head and the line that names its version.
cat >"$work/program.js" <<'EOF'
const [file, kind, machine, version, more] = process.argv.slice(2);
const b = Buffer.alloc(512);
const m = Number(machine);
if (kind === "elf") {
  b.set([0x7f, 0x45, 0x4c, 0x46, 2, 1]);
  b.writeUInt16LE(m, 18);
  b.writeBigUInt64LE(64n, 32);
  b.writeUInt16LE(56, 54);
  b.writeUInt16LE(2, 56);
  b.writeUInt32LE(1, 64);
  b.writeUInt32LE(more === "loader" ? 3 : 2, 120);
} else if (kind === "macho") {
  b.writeUInt32LE(0xfeedfacf, 0);
  b.writeUInt32LE(m, 4);
  b.writeUInt32LE(2, 16);
  b.writeUInt32LE(0x19, 32);
  b.writeUInt32LE(72, 36);
  b.writeUInt32LE(more === "unsigned" ? 2 : 0x1d, 104);
  b.writeUInt32LE(16, 108);
} else {
  b.write("MZ");
  b.writeUInt32LE(128, 0x3c);
  b.write("PE\0\0", 128);
  b.writeUInt16LE(m, 132);
}
require("node:fs").writeFileSync(file, Buffer.concat([b, Buffer.from(`code-arena ${version}\n`)]));
EOF
program() { node "$work/program.js" "$@"; }
export VSIX_CHECK_RUN=no
mkdir -p "$work/dist" "$work/out" "$work/p"
# A release's archives, as scripts/package.sh lays them out: with the window's launcher, which goes in no package.
archive() { # archive RID KIND MACHINE
  a=$work/arch/code-arena-$version-$1
  mkdir -p "$a"
  case $1 in win-*) x=.exe ;; *) x= ;; esac
  program "$a/code-arena$x" "$2" "$3" "$version"
  chmod 755 "$a/code-arena$x"
  cp "$a/code-arena$x" "$a/code-arena-ide$x"
  echo licence >"$a/LICENSE"
  case $1 in
    win-*) (cd "$work/arch" && zip -q -r "$work/dist/code-arena-$version-$1.zip" "code-arena-$version-$1") ;;
    *) tar -czf "$work/dist/code-arena-$version-$1.tar.gz" -C "$work/arch" "code-arena-$version-$1" ;;
  esac
}
archive linux-x64-static elf 62
archive linux-arm64-static elf 183
archive osx-x64 macho 0x01000007
archive osx-arm64 macho 0x0100000c
archive win-x64 pe 0x8664
archive win-arm64 pe 0xaa64
all() { PAGE_DIR="$work/page" sh "$here/vsix-all.sh" --no-page-build "$work/dist" "$1" >"$work/all.log" 2>&1; }
check "vsix-all.sh makes the packages of a release's archives" all "$work/out"
[ -f "$work/out/code-arena-vscode-$version-linux-x64.vsix" ] || sed 's/^/      | /' "$work/all.log"
check "  the universal one and one for each platform" [ "$(LC_ALL=C ls "$work/out" | tr '\n' ' ')" = "$(for t in -alpine-arm64 -alpine-x64 -darwin-arm64 -darwin-x64 -linux-arm64 -linux-x64 -win32-arm64 -win32-x64 ''; do printf 'code-arena-vscode-%s%s.vsix ' "$version" "$t"; done)" ]
check "  the universal one is the one built alone" cmp -s "$f" "$work/out/code-arena-vscode-$version.vsix"
o=$work/out/code-arena-vscode-$version
for t in linux-x64:linux-x64-static alpine-x64:linux-x64-static linux-arm64:linux-arm64-static alpine-arm64:linux-arm64-static darwin-x64:osx-x64 darwin-arm64:osx-arm64 win32-x64:win-x64 win32-arm64:win-arm64; do
  target=${t%%:*} x=
  case $target in win32-*) x=.exe ;; esac
  check "  $target: the archive's own program, the file that says whose it is, and nothing else more than the universal one" sh -c "
    unzip -p '$o-$target.vsix' extension/bin/code-arena$x | cmp -s - '$work/arch/code-arena-$version-${t#*:}/code-arena$x' &&
    [ \"\$(unzip -p '$o-$target.vsix' extension/bin/installed-by)\" = vscode ] &&
    unzip -p '$o-$target.vsix' extension.vsixmanifest | grep -q 'Id=\"binchitects-code-arena\" Version=\"$version\" .*TargetPlatform=\"$target\"' &&
    [ \"\$( (unzip -Z1 '$f'; echo extension/bin/code-arena$x; echo extension/bin/installed-by) | sort)\" = \"\$(unzip -Z1 '$o-$target.vsix' | sort)\" ]"
done
check "  made again they have the same bytes" sh -c "PAGE_DIR='$work/page' sh '$here/vsix-all.sh' --no-page-build '$work/dist' '$work/out2' >/dev/null 2>&1 && diff -r '$work/out' '$work/out2'"
check "  vsix-check.sh knows which it is asked for" sh -c "sh '$vc' '$o-linux-x64.vsix' linux-x64 >/dev/null && ! sh '$vc' '$o-linux-x64.vsix' alpine-x64 2>/dev/null && ! sh '$vc' '$o-linux-x64.vsix' universal 2>/dev/null && ! sh '$vc' '$f' linux-x64 2>/dev/null"
# A Windows archive whose names are written with "\" (as some archivers there do) gives the same package.
mkdir -p "$work/dist-b" "$work/out-b"
cp "$work"/dist/*.tar.gz "$work/dist-b/"
for z in win-x64 win-arm64; do
  node -e '
const fs = require("node:fs");
const b = fs.readFileSync(process.argv[1]);
const turn = (from, n) => { for (let j = from; j < from + n; j++) if (b[j] === 0x2f) b[j] = 0x5c; };
for (let i = 0; i + 46 < b.length; i++) {
  if (b.readUInt32LE(i) === 0x04034b50) turn(i + 30, b.readUInt16LE(i + 26));
  if (b.readUInt32LE(i) === 0x02014b50) { b[i + 5] = 0; turn(i + 46, b.readUInt16LE(i + 28)); } // made on FAT
}
fs.writeFileSync(process.argv[2], b);' "$work/dist/code-arena-$version-$z.zip" "$work/dist-b/code-arena-$version-$z.zip"
done
check "a Windows archive with \\ in its names is unpacked all the same" sh -c "unzip -Z1 '$work/dist-b/code-arena-$version-win-x64.zip' | grep -qF 'code-arena-$version-win-x64\\code-arena.exe' &&
  PAGE_DIR='$work/page' sh '$here/vsix-all.sh' --no-page-build '$work/dist-b' '$work/out-b' >'$work/all.log' 2>&1 && diff -r '$work/out' '$work/out-b'"
[ -f "$work/out-b/code-arena-vscode-$version-win32-x64.vsix" ] || sed 's/^/      | /' "$work/all.log"

# The archives scripts/package.sh itself makes, of made-up programs: the layout vsix-all.sh takes them by is its own.
# A copy of the script in a folder of its own, since it writes into the dist of the tree it is in.
pk=$work/pk
mkdir -p "$pk/scripts" "$pk/crates/ca-cli/assets" "$pk/assets/icon" "$work/out-pk"
cp "$here/package.sh" "$pk/scripts/"
cp "$repo/LICENSE" "$pk/"
cp "$repo/crates/ca-cli/assets/Info.plist" "$pk/crates/ca-cli/assets/"
cp "$repo/assets/icon/code-arena.icns" "$pk/assets/icon/"
packaged() {
  for r in linux-x64-static:elf:62 linux-arm64-static:elf:183 osx-x64:macho:0x01000007 osx-arm64:macho:0x0100000c win-x64:pe:0x8664 win-arm64:pe:0xaa64; do
    rid=${r%%:*} rest=${r#*:}
    case $rid in win-*) x=.exe ;; *) x= ;; esac
    mkdir -p "$pk/target/$rid/release"
    program "$pk/target/$rid/release/code-arena$x" "${rest%%:*}" "${rest#*:}" "$version" && chmod 755 "$pk/target/$rid/release/code-arena$x" &&
      cp "$pk/target/$rid/release/code-arena$x" "$pk/target/$rid/release/code-arena-ide$x" &&
      CARGO_TARGET_DIR="$pk/target" bash "$pk/scripts/package.sh" "$rid" "$rid" "$version" || return 1
  done
  PAGE_DIR="$work/page" sh "$here/vsix-all.sh" --no-page-build "$pk/dist" "$work/out-pk"
}
packaged_quiet() { packaged >"$work/pk.log" 2>&1 && [ "$(ls "$work/out-pk" | wc -l | tr -d ' ')" = 9 ] && diff -r "$work/out" "$work/out-pk"; }
if command -v bash >/dev/null 2>&1; then
  check "the archives package.sh itself makes are taken: all nine packages, the same as of the ones made here" packaged_quiet
  [ -f "$work/out-pk/code-arena-vscode-$version-win32-arm64.vsix" ] || sed 's/^/      | /' "$work/pk.log"
fi
rm "$work/dist/code-arena-$version-osx-arm64.tar.gz"
check "an archive that is not there is said, and the others are made" sh -c "! PAGE_DIR='$work/page' sh '$here/vsix-all.sh' --no-page-build '$work/dist' '$work/out3' >'$work/all.log' 2>&1 && grep -q 'no VS Code package for darwin-arm64' '$work/all.log' && [ \"\$(ls '$work/out3' | wc -l | tr -d ' ')\" = 8 ]"

p=$work/p
program "$p/good" elf 62 "$version"
program "$p/arm" elf 183 "$version"
program "$p/dynamic" elf 62 "$version" loader
program "$p/old" elf 62 1.2.3
program "$p/longer" elf 62 "${version}0"
program "$p/mac" macho 0x0100000c "$version"
program "$p/unsigned" macho 0x0100000c "$version" unsigned
echo text >"$p/text"
check "--binary and --target go together" refused 2 "go together" --binary "$p/good"
check "  each way" refused 2 "go together" --target linux-x64
check "a platform that is none is refused" refused 2 "unknown --target" --binary "$p/good" --target web
check "a program for another processor is refused" refused 1 "another processor" --binary "$p/arm" --target linux-x64
check "one of another system" refused 1 "a macOS program" --binary "$p/mac" --target linux-arm64
check "one that is not static, on Linux" refused 1 "not static" --binary "$p/dynamic" --target linux-x64
check "one of another version" refused 1 "it is Code Arena 1.2.3, not $version" --binary "$p/old" --target alpine-x64
check "  also where that version starts with this one" refused 1 "not $version" --binary "$p/longer" --target alpine-x64
check "one with no signature, on Apple silicon" refused 1 "no signature" --binary "$p/unsigned" --target darwin-arm64
check "a file that is no program" refused 1 "no program of Linux" --binary "$p/text" --target linux-x64
g=$o-linux-x64.vsix
repack() { printf "rm -rf '%s' && mkdir '%s' && cd '%s' && unzip -q '%s' && %s && zip -q -X -r '%s' ." "$work/w" "$work/w" "$work/w" "$g" "$2" "$work/$1.vsix"; }
check "a package whose program is not executable is refused" bad nomode "not executable" "$(repack nomode 'chmod 644 extension/bin/code-arena')"
check "one with another program in it" bad other "holds another program" "$(repack other "cp '$p/old' extension/bin/code-arena")"
check "one without the file that says whose it is" bad nomark "installed-by" "$(repack nomark 'rm extension/bin/installed-by')"
check "one with a second program" bad second "no part of a package" "$(repack second 'cp extension/bin/code-arena extension/bin/code-arena-ide')"
check "one with a file from elsewhere" bad stray "no part of a package" "$(repack stray 'echo x >extension/notes.txt')"
case $(uname -s)-$(uname -m) in
  Linux-x86_64) check "a program for this very machine is asked its version" sh -c "VSIX_CHECK_RUN= sh '$vc' '$g' 2>&1 | grep -q 'when it is asked its version'" ;;
esac
if [ "$failed" -ne 0 ]; then echo "$failed failed"; exit 1; fi
echo "all passed"
