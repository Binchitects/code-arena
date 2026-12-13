#!/bin/sh
# Tests scripts/install.sh, and scripts/install.ps1 where pwsh is installed, against releases made up here and served
# from a temporary folder on 127.0.0.1. Nothing is downloaded, and HOME and the install folders are temporary too.
#
#   sh scripts/install-test.sh            (TEST_SH='busybox sh', say, runs install.sh with another shell)
#
# It needs python3 (the file server and the zip), tar, gzip and sha256sum. install.sh is told it runs on another
# system by a uname found first on PATH; an mv there too fails, or interrupts, the move a case names.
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
      printf '#!/bin/sh\necho %s\n' "$1" >"$p/code-arena"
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
(cd "$work/www/lf" && sha256sum code-arena-* >SHA256SUMS)
cp "$work/www/lf"/code-arena-* "$work/www/crlf/"
sed 's/$/\r/' "$work/www/lf/SHA256SUMS" >"$work/www/crlf/SHA256SUMS"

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

# install.sh from the mirror folder $1, as the system $2 $3, with the settings after them; $rc and $work/out.
run_sh() {
  mirror=$1
  os=$2
  machine=$3
  shift 3
  set +e
  env HOME="$work/home" PATH="$work/fake:$PATH" FAKE_OS="$os" FAKE_MACHINE="$machine" CODE_ARENA_STATIC=0 \
    CODE_ARENA_MIRROR="http://127.0.0.1:$port/$mirror" "$@" ${TEST_SH:-sh} "$here/install.sh" >"$work/out" 2>&1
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
      file) cmd="Set-Location -LiteralPath '$there'; & '$here/install.ps1'" ;;
      after-failure)
        cmd="Set-Location -LiteralPath '$there'; & /bin/sh -c 'exit 3'"
        cmd="$cmd; Get-Content -Raw -LiteralPath '$here/install.ps1' | Invoke-Expression; \"LASTEXITCODE=\$LASTEXITCODE\""
        ;;
      *) cmd="Set-Location -LiteralPath '$there'; Get-Content -Raw -LiteralPath '$here/install.ps1' | Invoke-Expression" ;;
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
else
  echo "install.ps1: not tested, there is no pwsh here"
fi

if [ "$failed" -ne 0 ]; then
  echo "$failed failed"
  exit 1
fi
echo "all passed"
