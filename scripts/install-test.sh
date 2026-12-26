#!/bin/sh
# Tests scripts/install.sh, and scripts/install.ps1 where pwsh is installed, against releases made up here and served
# from a temporary folder on 127.0.0.1. Nothing is downloaded, and HOME and the install folders are temporary too.
#
#   sh scripts/install-test.sh            (TEST_SH='busybox sh', say, runs install.sh with another shell)
#
# It needs python3 (the file server and the zip), tar, gzip, sha256sum and openssl (throwaway release keys, made
# here and never kept). install.sh is told it runs on another system by a uname found first on PATH; an mv there too
# fails, or interrupts, the move a case names. Where there is neither curl nor wget (a build image), a stand-in curl
# in python3 fetches from the test's server. It tests scripts/release-keys.sh and scripts/mirror-release.sh too.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/code-arena-install-test.XXXXXX")
server=""
finish() {
  [ -n "$server" ] && kill "$server" 2>/dev/null
  rm -rf "$work"
  return 0
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

failed=0
check() {
  what=$1
  shift
  if "$@"; then
    printf 'ok    %s\n' "$what"
  else
    printf 'FAIL  %s\n' "$what"
    failed=$((failed + 1))
  fi
}
has_text() { grep -qF -- "$2" "$1"; }
holds() { [ "$(cat "$1" 2>/dev/null)" = "$2" ]; }
no_leftovers() { [ -z "$(find "$1" -name '.code-arena-install.*' 2>/dev/null)" ]; }
show_out() { sed 's/^/      | /' "$work/out"; }

# A release's package: version $1, platform $2, in the folder $3.
package() {
  p=$3/code-arena-$1-$2
  mkdir -p "$p"
  case $2 in
    win-*)
      for f in code-arena.exe code-arena-ide.exe README.txt LICENSE; do printf '%s\n' "$1" >"$p/$f"; done
      ;;
    *)
      printf '#!/bin/sh\n[ "${1:-}" = install ] && echo ran-install\necho %s\n' "$1" >"$p/code-arena"
      for f in code-arena-ide README.txt LICENSE; do printf '%s\n' "$1" >"$p/$f"; done
      chmod 755 "$p/code-arena" "$p/code-arena-ide"
      case $2 in
        osx-*) mkdir -p "$p/Code Arena.app/Contents" && printf '%s\n' "$1" >"$p/Code Arena.app/Contents/version" ;;
      esac
      ;;
  esac
}

# An install of version $2 for platform $3 already in the folder $1.
installed() {
  mkdir -p "$1"
  package "$2" "$3" "$work/old"
  cp -R "$work/old/code-arena-$2-$3/." "$1/"
}

# The release served: 1.6.0 for linux-x64, osx-arm64 and win-x64, its SHA256SUMS in lf/ and, with Windows line
# ends, in crlf/.
mkdir -p "$work/www/lf" "$work/www/crlf" "$work/src"
for rid in linux-x64 osx-arm64; do
  package 1.6.0 "$rid" "$work/src"
  tar -czf "$work/www/lf/code-arena-1.6.0-$rid.tar.gz" -C "$work/src" "code-arena-1.6.0-$rid"
done
package 1.6.0 win-x64 "$work/src"
python3 - "$work/src" "$work/www/lf/code-arena-1.6.0-win-x64.zip" code-arena-1.6.0-win-x64 <<'EOF'
import os, sys, zipfile
src, out, top = sys.argv[1:4]
with zipfile.ZipFile(out, "w") as z:
    for name in sorted(os.listdir(os.path.join(src, top))):
        z.write(os.path.join(src, top, name), top + "/" + name)
EOF
# The extension's packages are in the release too (code-arena-vscode-VERSION[-TARGET].vsix, listed in SHA256SUMS): the installer, the mirror and the updater take archives by their names
# (code-arena-VERSION-RID.tar.gz or .zip) only.
printf 'PK vsix universal\n' >"$work/www/lf/code-arena-vscode-1.6.0.vsix"
for t in linux-x64 linux-arm64 alpine-x64 alpine-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64; do
  printf 'PK vsix %s\n' "$t" >"$work/www/lf/code-arena-vscode-1.6.0-$t.vsix"
done
# A package of another version in the same SHA256SUMS must not read as a second release version.
printf 'PK vsix other\n' >"$work/www/lf/code-arena-vscode-9.9.9.vsix"
printf 'PK vsix other\n' >"$work/www/lf/code-arena-vscode-9.9.9-linux-x64.vsix"
# The Android app (2.13.0 on): for a phone alone, so nothing here may take it for a computer's archive.
printf 'PK apk\n' >"$work/www/lf/code-arena-android-1.6.0.apk"
# The package-manager assets of a release (2.1.0 on): .deb, .rpm and the manifests' archive, in SHA256SUMS too.
printf 'deb\n' >"$work/www/lf/code-arena_1.6.0_amd64.deb"
printf 'deb\n' >"$work/www/lf/code-arena_1.6.0_arm64.deb"
printf 'rpm\n' >"$work/www/lf/code-arena-1.6.0-1.x86_64.rpm"
printf 'rpm\n' >"$work/www/lf/code-arena-1.6.0-1.aarch64.rpm"
printf 'manifests\n' >"$work/www/lf/code-arena-packaging-1.6.0.tar.gz"
(cd "$work/www/lf" && sha256sum code-arena-* code-arena_* >SHA256SUMS)
cp "$work/www/lf"/code-arena-* "$work/www/lf"/code-arena_* "$work/www/crlf/"
sed 's/$/\r/' "$work/www/lf/SHA256SUMS" >"$work/www/crlf/SHA256SUMS"

# Throwaway release keys, made for this run only: the project's (key) and another (other).
mkdir -p "$work/keys"
for k in key other; do
  openssl ecparam -name prime256v1 -genkey -noout -out "$work/keys/$k.pem"
  openssl pkey -in "$work/keys/$k.pem" -pubout -out "$work/keys/$k.pub.pem"
done
: >"$work/keys/none.pem"
# The release signed with the key (signed/), with the other key (badsig/); lf/ has no signature.
for d in signed badsig; do
  mkdir -p "$work/www/$d"
  cp "$work/www/lf"/* "$work/www/$d/"
done
CODE_ARENA_RELEASE_SIGNING_KEY=$(cat "$work/keys/key.pem") sh "$here/release-keys.sh" sign "$work/keys/key.pub.pem" "$work/www/signed" >/dev/null
CODE_ARENA_RELEASE_SIGNING_KEY=$(cat "$work/keys/other.pem") sh "$here/release-keys.sh" sign "$work/keys/other.pub.pem" "$work/www/badsig" >/dev/null
# The installers as a release stamps them, with the key.
mkdir -p "$work/stamped"
cp "$here/install.sh" "$here/install.ps1" "$work/stamped/"
sh "$here/release-keys.sh" stamp "$work/keys/key.pub.pem" "$work/stamped/install.sh" "$work/stamped/install.ps1"

python3 - "$work/www" "$work/port" <<'EOF' 2>/dev/null &
import functools, http.server, os, sys
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
with open(sys.argv[2] + ".part", "w") as f:
    f.write(str(server.server_address[1]))
os.rename(sys.argv[2] + ".part", sys.argv[2])
server.serve_forever()
EOF
server=$!
tries=0
while [ ! -s "$work/port" ]; do
  tries=$((tries + 1))
  [ "$tries" -lt 100 ] || { echo "the file server did not start" >&2; exit 1; }
  sleep 0.1
done
port=$(cat "$work/port")

# The uname and mv install.sh finds first.
real_mv=$(command -v mv)
mkdir -p "$work/fake"
cat >"$work/fake/uname" <<'EOF'
#!/bin/sh
case ${1:-} in
  -m) echo "$FAKE_MACHINE" ;;
  *) echo "$FAKE_OS" ;;
esac
EOF
cat >"$work/fake/mv" <<EOF
#!/bin/sh
# FAKE_MV_FAIL and FAKE_MV_INT are patterns on "source -> target": the move fails, or is made and then the
# script that asked for it is interrupted.
from=""
to=""
for a; do from=\$to; to=\$a; done
case "\$from -> \$to" in
  \${FAKE_MV_FAIL:-/nothing/}) echo "mv: refused for the test" >&2; exit 1 ;;
esac
"$real_mv" "\$@" || exit
case "\$from -> \$to" in
  \${FAKE_MV_INT:-/nothing/}) kill -INT "\$PPID" ;;
esac
EOF
chmod 755 "$work/fake/uname" "$work/fake/mv"
mkdir -p "$work/home"
if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
  echo "(no curl or wget here: a stand-in curl in python3 fetches from the test's server)"
  cat >"$work/fake/curl" <<'CURL'
#!/usr/bin/env python3
# curl -fsSL [--retry N] [--proto P] [--proto-redir P] -o FILE URL, from http only: 22 on an error status.
import sys, urllib.request, urllib.error
args, out, url, i = sys.argv[1:], None, None, 0
while i < len(args):
    a = args[i]
    if a == "-o": out = args[i + 1]; i += 2; continue
    if a in ("--retry", "--proto", "--proto-redir"): i += 2; continue
    if a.startswith("-"): i += 1; continue
    url = a; i += 1
try:
    with urllib.request.urlopen(url) as r: body = r.read()
except urllib.error.HTTPError: sys.exit(22)
except Exception: sys.exit(7)
open(out, "wb").write(body)
CURL
  chmod 755 "$work/fake/curl"
fi

# install.sh from the mirror folder $1, as the system $2 $3, with the settings after them; $rc and $work/out.
run_sh() {
  mirror=$1
  os=$2
  machine=$3
  shift 3
  set +e
  env HOME="$work/home" PATH="$work/fake:$PATH" FAKE_OS="$os" FAKE_MACHINE="$machine" CODE_ARENA_STATIC=0 \
    CODE_ARENA_MIRROR="http://127.0.0.1:$port/$mirror" "$@" ${TEST_SH:-sh} "${script:-$here/install.sh}" >"$work/out" 2>&1
  rc=$?
  set -e
}

echo "install.sh"

dest=$work/t1
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "installs the linux-x64 build" [ "$rc" = 0 ]
check "  in the folder named" holds "$dest/README.txt" 1.6.0
[ "$rc" = 0 ] || show_out

dest=$work/t2
run_sh crlf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "takes a SHA256SUMS with Windows line ends" [ "$rc" = 0 ]
check "  and installs from it" holds "$dest/README.txt" 1.6.0
[ "$rc" = 0 ] || show_out

mkdir -p "$work/here"
cd "$work/here"
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR=rel
cd "$work"
check "installs into a relative CODE_ARENA_INSTALL_DIR" holds "$work/here/rel/README.txt" 1.6.0
check "  and names it by its full path" has_text "$work/out" "export PATH=\"$work/here/rel:\$PATH\""
has_text "$work/out" "export PATH=\"$work/here/rel:" || show_out

dest=$work/menus
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest" PATH="$work/fake:$work/home/.local/bin:$PATH"
check "install.sh runs the program's own install" has_text "$work/out" ran-install
check "  and links it into ~/.local/bin, which is on PATH" [ "$(readlink "$work/home/.local/bin/code-arena")" = "$dest/code-arena" ]
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$work/menus-off" CODE_ARENA_NO_DESKTOP=1
check "  but not with CODE_ARENA_NO_DESKTOP=1" sh -c "! grep -q ran-install '$work/out'"
rm -rf "$work/home/.local"

echo "install.sh and the release key"

dest=$work/s1
script=$work/stamped/install.sh run_sh signed Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "a stamped install.sh installs a release signed with the key" [ "$rc" = 0 ]
check "  and says it was checked" has_text "$work/out" "SHA256SUMS is signed with Code Arena's release key"
[ "$rc" = 0 ] || show_out

dest=$work/s2
script=$work/stamped/install.sh run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "a stamped install.sh refuses a mirror's release with no signature" [ "$rc" != 0 ]
check "  saying why" has_text "$work/out" "has no SHA256SUMS.sig"
check "  and installs nothing" [ ! -e "$dest/code-arena" ]

dest=$work/s3
script=$work/stamped/install.sh run_sh badsig Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "a stamped install.sh refuses a release signed with another key" [ "$rc" != 0 ]
check "  saying why" has_text "$work/out" "is not signed with Code Arena's release key"
check "  and installs nothing" [ ! -e "$dest/code-arena" ]
script=""

dest=$work/s4
script="" run_sh signed Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "an install.sh with no key installs as before" [ "$rc" = 0 ]
check "  and says no signature was checked" has_text "$work/out" "carries no release key"

no_marks_refused() {
  printf 'echo no marks\n' >"$work/nomarks.sh"
  ! sh "$here/release-keys.sh" stamp "$work/keys/key.pub.pem" "$work/nomarks.sh" 2>/dev/null
}
cp "$work/stamped/install.sh" "$work/again.sh"
sh "$here/release-keys.sh" stamp "$work/keys/key.pub.pem" "$work/again.sh"
check "stamping again gives the same script" cmp -s "$work/again.sh" "$work/stamped/install.sh"
sh "$here/release-keys.sh" stamp "$work/keys/none.pem" "$work/again.sh"
check "  and stamping no key gives the script as it is in the repository" cmp -s "$work/again.sh" "$here/install.sh"
check "  a file with no place for the keys is refused" no_marks_refused
check "  the stamped install.ps1 carries the key" has_text "$work/stamped/install.ps1" "$(sed -n 2p "$work/keys/key.pub.pem")"

echo "release-keys.sh"
sign_in() {
  rm -rf "$work/sign"
  mkdir -p "$work/sign"
  printf 'abc  code-arena-1.6.0-linux-x64.tar.gz\n' >"$work/sign/SHA256SUMS"
  set +e
  env CODE_ARENA_RELEASE_SIGNING_KEY="$2" sh "$here/release-keys.sh" sign "$1" "$work/sign" >"$work/out" 2>&1
  rc=$?
  set -e
}
signed_ok() { [ "$rc" = 0 ] && sh "$here/release-keys.sh" check "$1" "$work/sign" >/dev/null 2>&1; }
refused_unsigned() { [ "$rc" != 0 ] && [ ! -e "$work/sign/SHA256SUMS.sig" ]; }
not_in_out() { ! grep -q -- "$1" "$work/out"; }
sign_in "$work/keys/none.pem" ""
check "no key in the repository: nothing is signed" [ "$rc" = 0 ] && [ ! -e "$work/sign/SHA256SUMS.sig" ]
sign_in "$work/keys/key.pub.pem" ""
check "a key in the repository and no secret: the release fails" refused_unsigned
check "  saying so" has_text "$work/out" "the secret is missing"
sign_in "$work/keys/key.pub.pem" "$(cat "$work/keys/other.pem")"
check "a secret that is not the key's: the release fails" refused_unsigned
sign_in "$work/keys/key.pub.pem" "not a key"
check "a secret that is no key: the release fails" refused_unsigned
check "  and the secret is not printed" not_in_out "not a key"
sign_in "$work/keys/key.pub.pem" "$(cat "$work/keys/key.pem")"
check "the key's secret: signed, and checked" signed_ok "$work/keys/key.pub.pem"
check "  and nothing printed holds the private key" not_in_out "PRIVATE KEY"
cat "$work/keys/other.pub.pem" "$work/keys/key.pub.pem" >"$work/keys/both.pem"
sign_in "$work/keys/both.pem" "$(cat "$work/keys/key.pem")"
check "two keys in the repository (a change of key): signed, and checked with either" signed_ok "$work/keys/both.pem"
printf 'junk\n' >"$work/keys/junk.pem"
sign_in "$work/keys/junk.pem" "$(cat "$work/keys/key.pem")"
check "a key file that holds something else fails" refused_unsigned
# The same key written with its point compressed: openssl signs and checks with it, but the clients take only the
# 91-byte SubjectPublicKeyInfo of an uncompressed point, so a release with it would be refused by every client.
openssl ec -in "$work/keys/key.pem" -pubout -conv_form compressed -out "$work/keys/compressed.pem" 2>/dev/null
der_size() { sed '1d;$d' "$1" | tr -d '\r\n' | openssl base64 -d -A | wc -c | tr -d ' '; }
check "  (a compressed key is not 91 bytes)" [ "$(der_size "$work/keys/compressed.pem")" != 91 ]
sign_in "$work/keys/compressed.pem" "$(cat "$work/keys/key.pem")"
check "a key written compressed fails the release" refused_unsigned
check "  saying why" has_text "$work/out" "not an uncompressed ECDSA P-256 public key"
stamp_refused() {
  cp "$here/install.sh" "$work/refused.sh"
  ! sh "$here/release-keys.sh" stamp "$1" "$work/refused.sh" 2>/dev/null && cmp -s "$work/refused.sh" "$here/install.sh"
}
check "  and stamp refuses it" stamp_refused "$work/keys/compressed.pem"
check_refused() { ! sh "$here/release-keys.sh" check "$1" "$work/www/signed" >/dev/null 2>&1; }
check "  and so does check" check_refused "$work/keys/compressed.pem"
# Blank lines around and between the keys (as a hand-edited file may have) are white space, not part of a key.
{ echo; cat "$work/keys/other.pub.pem"; echo; cat "$work/keys/key.pub.pem"; echo; } >"$work/keys/spaced.pem"
sign_in "$work/keys/spaced.pem" "$(cat "$work/keys/key.pem")"
check "keys with blank lines around them: signed, and checked" signed_ok "$work/keys/spaced.pem"
[ "$rc" = 0 ] || show_out
cp "$here/install.sh" "$work/spaced.sh"
sh "$here/release-keys.sh" stamp "$work/keys/spaced.pem" "$work/spaced.sh"
dest=$work/s5
script=$work/spaced.sh run_sh signed Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "  and an install.sh stamped with them installs a release signed with one" [ "$rc" = 0 ]
[ "$rc" = 0 ] || show_out
script=""

echo "mirror-release.sh"
# The releases as GitHub lays them out (latest/download/ and download/v1.6.0/): signed (rel), unsigned (rel-u), and
# signed with archives of two versions (rel-mixed).
for r in rel rel-u rel-mixed; do
  for d in latest/download download/v1.6.0; do
    mkdir -p "$work/www/$r/$d"
    cp "$work/www/lf"/* "$work/www/$r/$d/"
  done
done
for d in latest/download download/v1.6.0; do
  cp "$work/www/signed/SHA256SUMS.sig" "$work/www/rel/$d/"
  printf '%s  code-arena-1.5.0-osx-x64.tar.gz\n' "$(printf x | sha256sum | cut -d ' ' -f 1)" >>"$work/www/rel-mixed/$d/SHA256SUMS"
  CODE_ARENA_RELEASE_SIGNING_KEY=$(cat "$work/keys/key.pem") sh "$here/release-keys.sh" sign "$work/keys/key.pub.pem" "$work/www/rel-mixed/$d" >/dev/null
done
mirror_release() {
  rel=$1
  shift
  set +e
  (cd "$work/mr" && env PATH="$work/fake:$PATH" CODE_ARENA_RELEASES="http://127.0.0.1:$port/$rel" \
    CODE_ARENA_RELEASE_KEYS="${mr_keys:-$work/keys/key.pub.pem}" sh "$here/mirror-release.sh" "$@") >"$work/out" 2>&1
  rc=$?
  set -e
}
packed() { [ "$rc" = 0 ] && [ -f "$work/mr/code-arena-releases-1.6.0.tar" ]; }
refused_saying() { [ "$rc" != 0 ] && has_text "$work/out" "$1"; }
mkdir -p "$work/mr"
mirror_release rel fetch
check "fetch packs the latest signed release" packed
[ "$rc" = 0 ] || show_out
(cd "$work/www" && tar -xf "$work/mr/code-arena-releases-1.6.0.tar")
mirror_release rel verify "$work/www/code-arena-releases-1.6.0"
check "verify takes it where it is unpacked" [ "$rc" = 0 ]
check "  saying its version" has_text "$work/out" "Code Arena 1.6.0"
check "  with the .deb, .rpm and manifests assets in the release, the version is still 1.6.0 and they are listed" sh -c "
  grep -q 'code-arena_1.6.0_amd64.deb' '$work/www/code-arena-releases-1.6.0/SHA256SUMS' &&
  grep -q 'code-arena-packaging-1.6.0.tar.gz' '$work/www/code-arena-releases-1.6.0/SHA256SUMS'"
check "  with the extension's packages in the release, listed and kept" [ -f "$work/www/code-arena-releases-1.6.0/code-arena-vscode-1.6.0.vsix" ] \
  && [ -f "$work/www/code-arena-releases-1.6.0/code-arena-vscode-1.6.0-linux-x64.vsix" ] \
  && has_text "$work/www/code-arena-releases-1.6.0/SHA256SUMS" "code-arena-vscode-1.6.0-darwin-arm64.vsix" \
  && has_text "$work/www/code-arena-releases-1.6.0/SHA256SUMS" "code-arena-vscode-1.6.0.vsix"
check "  and the Android app, listed and kept" [ -f "$work/www/code-arena-releases-1.6.0/code-arena-android-1.6.0.apk" ] \
  && has_text "$work/www/code-arena-releases-1.6.0/SHA256SUMS" "code-arena-android-1.6.0.apk"
mr_keys=$work/keys/spaced.pem mirror_release rel verify "$work/www/code-arena-releases-1.6.0"
check "  also with blank lines around the keys" [ "$rc" = 0 ]
[ "$rc" = 0 ] || show_out
mr_keys=""
dest=$work/m1
script=$work/stamped/install.sh run_sh code-arena-releases-1.6.0 Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "  and a stamped install.sh installs from it" [ "$rc" = 0 ]
check "  checking the key" has_text "$work/out" "SHA256SUMS is signed with Code Arena's release key"
script=""
rm -f "$work/mr/code-arena-releases-1.6.0.tar"
mirror_release rel fetch 1.6.0
check "fetch takes a version named" packed
mirror_release rel fetch 1.6.0
check "  and does not write over one fetched before" [ "$rc" != 0 ]
rm -f "$work/mr/code-arena-releases-1.6.0.tar"
mirror_release rel-u fetch
check "fetch refuses a release with no signature" refused_saying "SHA256SUMS.sig"
mirror_release rel-mixed fetch
check "fetch refuses a list of two versions" refused_saying "more than one version"
cp -R "$work/www/code-arena-releases-1.6.0" "$work/tampered"
printf 'x' >>"$work/tampered/code-arena-1.6.0-linux-x64.tar.gz"
mirror_release rel verify "$work/tampered"
check "verify refuses a file changed after it was signed" refused_saying "does not match"
cp -R "$work/www/code-arena-releases-1.6.0" "$work/extra"
printf 'x' >"$work/extra/notes.txt"
mirror_release rel verify "$work/extra"
check "verify refuses a file the list does not name" refused_saying "notes.txt"
cp -R "$work/www/code-arena-releases-1.6.0" "$work/badsig"
cp "$work/www/badsig/SHA256SUMS.sig" "$work/badsig/"
mirror_release rel verify "$work/badsig"
check "verify refuses a signature by another key" refused_saying "not signed with Code Arena's release key"

echo "install.sh from GitHub, with the release key"
# The stamped install.sh with its GitHub address turned to the releases laid out here as GitHub lays them out:
# signed (rel), unsigned (rel-u), and signed with another key (rel-bad).
for d in latest/download download/v1.6.0; do
  mkdir -p "$work/www/rel-bad/$d"
  cp "$work/www/lf"/* "$work/www/rel-bad/$d/"
  cp "$work/www/badsig/SHA256SUMS.sig" "$work/www/rel-bad/$d/"
done
for r in rel rel-u rel-bad; do
  sed "s|^RELEASES=.*|RELEASES=\"http://127.0.0.1:$port/$r\"|" "$work/stamped/install.sh" >"$work/gh-$r.sh"
  grep -q "^RELEASES=\"http://127.0.0.1:$port/$r\"$" "$work/gh-$r.sh" || { echo "install.sh's GitHub address was not replaced" >&2; exit 1; }
done
# A PATH that has every program the one here has, but openssl.
mkdir -p "$work/nossl"
old_ifs=$IFS
IFS=:
for d in $PATH; do
  for f in "$d"/*; do
    n=${f##*/}
    [ "$n" = openssl ] || [ -e "$work/nossl/$n" ] || [ ! -x "$f" ] || ln -s "$f" "$work/nossl/$n"
  done
done
IFS=$old_ifs
nothing_in() { [ ! -e "$1/code-arena" ]; }

dest=$work/g1
script=$work/gh-rel.sh run_sh - Linux x86_64 CODE_ARENA_MIRROR= CODE_ARENA_INSTALL_DIR="$dest"
check "a stamped install.sh installs GitHub's release signed with the key" [ "$rc" = 0 ]
check "  and says it was checked" has_text "$work/out" "SHA256SUMS is signed with Code Arena's release key"
[ "$rc" = 0 ] || show_out
dest=$work/g2
script=$work/gh-rel-u.sh run_sh - Linux x86_64 CODE_ARENA_MIRROR= CODE_ARENA_INSTALL_DIR="$dest"
check "a stamped install.sh refuses GitHub's release when its signature cannot be had" [ "$rc" != 0 ]
check "  saying how to take an older, unsigned one" has_text "$work/out" "CODE_ARENA_ALLOW_UNSIGNED=1"
check "  and installs nothing" nothing_in "$dest"
dest=$work/g3
script=$work/gh-rel-u.sh run_sh - Linux x86_64 CODE_ARENA_MIRROR= CODE_ARENA_ALLOW_UNSIGNED=1 CODE_ARENA_INSTALL_DIR="$dest"
check "  with CODE_ARENA_ALLOW_UNSIGNED=1 it installs it" [ "$rc" = 0 ]
check "  saying the signature was not checked" has_text "$work/out" "signature is not checked"
[ "$rc" = 0 ] || show_out
dest=$work/g4
script=$work/gh-rel-bad.sh run_sh - Linux x86_64 CODE_ARENA_MIRROR= CODE_ARENA_ALLOW_UNSIGNED=1 CODE_ARENA_INSTALL_DIR="$dest"
check "  but never one signed with another key" [ "$rc" != 0 ]
check "  saying why" has_text "$work/out" "is not signed with Code Arena's release key"
check "  and installs nothing" nothing_in "$dest"
dest=$work/g5
script=$work/gh-rel.sh run_sh - Linux x86_64 PATH="$work/fake:$work/nossl" CODE_ARENA_MIRROR= CODE_ARENA_INSTALL_DIR="$dest"
check "without openssl, a stamped install.sh refuses GitHub's release" [ "$rc" != 0 ]
check "  saying why" has_text "$work/out" "openssl"
check "  and installs nothing" nothing_in "$dest"
dest=$work/g6
script=$work/gh-rel.sh run_sh - Linux x86_64 PATH="$work/fake:$work/nossl" CODE_ARENA_MIRROR= CODE_ARENA_ALLOW_UNSIGNED=1 CODE_ARENA_INSTALL_DIR="$dest"
check "  and with CODE_ARENA_ALLOW_UNSIGNED=1 installs it unchecked" [ "$rc" = 0 ]
check "  saying so" has_text "$work/out" "signature is not checked"
[ "$rc" = 0 ] || show_out
dest=$work/g7
script=$work/stamped/install.sh run_sh lf Linux x86_64 CODE_ARENA_ALLOW_UNSIGNED=1 CODE_ARENA_INSTALL_DIR="$dest"
check "CODE_ARENA_ALLOW_UNSIGNED does not let a mirror's unsigned release in" [ "$rc" != 0 ]
check "  and installs nothing" nothing_in "$dest"
dest=$work/g8
script=$work/stamped/install.sh run_sh signed Linux x86_64 PATH="$work/fake:$work/nossl" CODE_ARENA_ALLOW_UNSIGNED=1 CODE_ARENA_INSTALL_DIR="$dest"
check "  nor a mirror's release without openssl" [ "$rc" != 0 ]
check "  and installs nothing" nothing_in "$dest"
script=""

echo "install.sh and the version installed"
dest=$work/v1
installed "$dest" 2.0.0 linux-x64
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "the latest release older than the one installed is refused" [ "$rc" != 0 ]
check "  saying how to take it anyway" has_text "$work/out" "CODE_ARENA_VERSION=1.6.0"
check "  and the one installed is left" has_text "$dest/code-arena" "echo 2.0.0"
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest" CODE_ARENA_VERSION=1.6.0
check "  named by CODE_ARENA_VERSION, it is installed" [ "$rc" = 0 ]
check "  in place of the newer one" has_text "$dest/code-arena" "echo 1.6.0"
[ "$rc" = 0 ] || show_out
dest=$work/v2
installed "$dest" 1.6.1-rc.1 linux-x64
printf '#!/bin/sh\necho code-arena 1.6.1-rc.1\n' >"$dest/code-arena"
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "the program's own --version is read (code-arena 1.6.1-rc.1 is newer than 1.6.0)" [ "$rc" != 0 ]
check "  and it is left" has_text "$dest/code-arena" "1.6.1-rc.1"
for have in 1.5.0 1.6.0 1.6.0-rc.2; do
  dest=$work/v-$have
  installed "$dest" "$have" linux-x64
  run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
  check "$have installed: the latest (1.6.0) is installed" holds "$dest/README.txt" 1.6.0
  [ "$rc" = 0 ] || show_out
done
dest=$work/v3
installed "$dest" 2.0.0 linux-x64
printf 'not a program\n' >"$dest/code-arena"
run_sh lf Linux x86_64 CODE_ARENA_INSTALL_DIR="$dest"
check "a code-arena there that does not run is replaced as before" holds "$dest/README.txt" 1.6.0
[ "$rc" = 0 ] || show_out

# A shell that runs its own uname and mv (busybox sh) is not told it is on macOS: those cases are left out.
faked=$(env PATH="$work/fake:$PATH" FAKE_OS=Darwin FAKE_MACHINE=arm64 ${TEST_SH:-sh} -c 'uname -s')
if [ "$faked" != Darwin ]; then
  echo "macOS cases: not tested, ${TEST_SH:-sh} does not run the uname and mv on PATH"
else

dest=$work/t3
installed "$dest" 1.5.0 osx-arm64
run_sh lf Darwin arm64 CODE_ARENA_INSTALL_DIR="$dest"
check "replaces an install on macOS" [ "$rc" = 0 ]
check "  its Code Arena.app too" holds "$dest/Code Arena.app/Contents/version" 1.6.0
check "  and leaves nothing behind" no_leftovers "$dest"
[ "$rc" = 0 ] || show_out

dest=$work/t4
installed "$dest" 1.5.0 osx-arm64
run_sh lf Darwin arm64 CODE_ARENA_INSTALL_DIR="$dest" FAKE_MV_FAIL='*/.code-arena-install.*/Code Arena.app -> *'
check "fails when the new Code Arena.app cannot be put in place" [ "$rc" != 0 ]
check "  and the old one is still there" holds "$dest/Code Arena.app/Contents/version" 1.5.0
check "  and so is the old code-arena" has_text "$dest/code-arena" "echo 1.5.0"
check "  and nothing is left behind" no_leftovers "$dest"
holds "$dest/Code Arena.app/Contents/version" 1.5.0 || show_out

dest=$work/t5
installed "$dest" 1.5.0 osx-arm64
run_sh lf Darwin arm64 CODE_ARENA_INSTALL_DIR="$dest" FAKE_MV_INT="$dest/Code Arena.app -> *"
check "stops when interrupted between the old Code Arena.app moved aside and the new one in" [ "$rc" != 0 ]
check "  and the old one is put back" holds "$dest/Code Arena.app/Contents/version" 1.5.0
check "  and the old code-arena is still there" has_text "$dest/code-arena" "echo 1.5.0"
check "  and nothing is left behind" no_leftovers "$dest"
holds "$dest/Code Arena.app/Contents/version" 1.5.0 || show_out

fi

if command -v pwsh >/dev/null 2>&1; then
  echo "install.ps1"
  # install.ps1 run by pwsh -Command, $1 being how (file: as a file; iex: through iex, as the README says;
  # after-failure: through iex after a program that failed, then $LASTEXITCODE said), after a
  # Set-Location to the folder $2 (not the process's own folder), with the settings after them; $rc and $work/out.
  run_ps() {
    how=$1
    there=$2
    shift 2
    case $how in
      file) cmd="Set-Location -LiteralPath '$there'; & '${psscript:-$here/install.ps1}'" ;;
      after-failure)
        cmd="Set-Location -LiteralPath '$there'; & /bin/sh -c 'exit 3'"
        cmd="$cmd; Get-Content -Raw -LiteralPath '${psscript:-$here/install.ps1}' | Invoke-Expression; \"LASTEXITCODE=\$LASTEXITCODE\""
        ;;
      *) cmd="Set-Location -LiteralPath '$there'; Get-Content -Raw -LiteralPath '${psscript:-$here/install.ps1}' | Invoke-Expression" ;;
    esac
    set +e
    (cd "$work" && env HOME="$work/home" CODE_ARENA_PLATFORM=win-x64 CODE_ARENA_MIRROR="http://127.0.0.1:$port/lf" \
      "$@" pwsh -NoProfile -NonInteractive -Command "$cmd") >"$work/out" 2>&1
    rc=$?
    set -e
  }

  mkdir -p "$work/pshere"
  run_ps iex "$work/pshere" CODE_ARENA_INSTALL_DIR=rel
  check "installs into a relative CODE_ARENA_INSTALL_DIR, from the current location" [ "$rc" = 0 ]
  check "  there" holds "$work/pshere/rel/README.txt" 1.6.0
  check "  and names it by its full path" has_text "$work/out" "is in $work/pshere/rel."
  has_text "$work/out" "is in $work/pshere/rel." || show_out
  run_ps after-failure "$work/pshere" CODE_ARENA_INSTALL_DIR=rel2
  check "  and leaves \$LASTEXITCODE 0 after an install" has_text "$work/out" "LASTEXITCODE=0"

  why="Code Arena was not installed: ftp://nowhere"
  run_ps iex "$work" CODE_ARENA_INSTALL_DIR="$work/p2" CODE_ARENA_MIRROR=ftp://nowhere
  check "a failed install through iex ends pwsh -Command with an error" [ "$rc" != 0 ]
  check "  and says why" has_text "$work/out" "$why"
  [ "$rc" != 0 ] || show_out
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p2" CODE_ARENA_MIRROR=ftp://nowhere
  check "a failed install run as a file ends with 1" [ "$rc" = 1 ]
  check "  and says why" has_text "$work/out" "$why"

  psscript=$work/stamped/install.ps1
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p3" CODE_ARENA_MIRROR="http://127.0.0.1:$port/signed"
  check "a stamped install.ps1 installs a release signed with the key" [ "$rc" = 0 ]
  check "  and says it was checked" has_text "$work/out" "SHA256SUMS is signed with Code Arena's release key"
  [ "$rc" = 0 ] || show_out
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p4" CODE_ARENA_MIRROR="http://127.0.0.1:$port/lf"
  check "a stamped install.ps1 refuses a mirror's release with no signature" [ "$rc" = 1 ]
  check "  saying why" has_text "$work/out" "has no SHA256SUMS.sig"
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p5" CODE_ARENA_MIRROR="http://127.0.0.1:$port/badsig"
  check "a stamped install.ps1 refuses a release signed with another key" [ "$rc" = 1 ]
  check "  saying why" has_text "$work/out" "is not signed with Code Arena's release key"
  check "  and installs nothing" [ ! -e "$work/p5/code-arena.exe" ]
  psscript=""
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p6" CODE_ARENA_MIRROR="http://127.0.0.1:$port/signed"
  check "an install.ps1 with no key installs as before, saying no signature was checked" has_text "$work/out" "carries no release key"

  # From GitHub (its address turned to the releases laid out here as GitHub lays them out).
  for r in rel rel-u; do
    sed "s|^\(    \$releases = \).*|\1'http://127.0.0.1:$port/$r'|" "$work/stamped/install.ps1" >"$work/gh-$r.ps1"
    grep -q "^    \$releases = 'http://127.0.0.1:$port/$r'$" "$work/gh-$r.ps1" || { echo "install.ps1's GitHub address was not replaced" >&2; exit 1; }
  done
  psscript=$work/gh-rel.ps1
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p7" CODE_ARENA_MIRROR=
  check "a stamped install.ps1 installs GitHub's release signed with the key" [ "$rc" = 0 ]
  [ "$rc" = 0 ] || show_out
  psscript=$work/gh-rel-u.ps1
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p8" CODE_ARENA_MIRROR=
  check "a stamped install.ps1 refuses GitHub's release when its signature cannot be had" [ "$rc" = 1 ]
  check "  saying how to take an older, unsigned one" has_text "$work/out" "CODE_ARENA_ALLOW_UNSIGNED = '1'"
  check "  and installs nothing" [ ! -e "$work/p8/code-arena.exe" ]
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p9" CODE_ARENA_MIRROR= CODE_ARENA_ALLOW_UNSIGNED=1
  check "  with CODE_ARENA_ALLOW_UNSIGNED=1 it installs it" [ "$rc" = 0 ]
  check "  saying the signature was not checked" has_text "$work/out" "signature is not checked"
  [ "$rc" = 0 ] || show_out
  psscript=$work/stamped/install.ps1
  run_ps file "$work" CODE_ARENA_INSTALL_DIR="$work/p10" CODE_ARENA_ALLOW_UNSIGNED=1
  check "CODE_ARENA_ALLOW_UNSIGNED does not let a mirror's unsigned release in" [ "$rc" = 1 ]
  psscript=""
else
  echo "install.ps1: not tested, there is no pwsh here"
fi

if [ "$failed" -ne 0 ]; then
  echo "$failed failed"
  exit 1
fi
echo "all passed"
