#!/bin/sh
# Makes code-arena_VERSION_amd64.deb and code-arena_VERSION_arm64.deb from the release's Linux archives that have the native window
# (code-arena-VERSION-linux-x64.tar.gz, ...-linux-arm64.tar.gz): no compiling; glibc 2.35 or later, and the window's
# libraries are recommended, which apt installs unless told not to.
#
#   scripts/build-deb.sh VERSION [DIST_DIR [OUT_DIR]]      DIST_DIR default dist, OUT_DIR default DIST_DIR
#
# The package holds /usr/bin/code-arena (and code-arena-ide, when the archive has it), the man page, the copyright
# file (the archive's LICENSE), changelog.Debian.gz and /usr/share/code-arena/installed-by (apt), which makes the
# program say "update with apt" and not replace itself. /etc/apt/apt.conf.d/51code-arena, a conffile, lets
# unattended-upgrades take Code Arena's repository where the administrator has that on. dpkg-deb builds it when it is installed; otherwise ar and tar
# do (the same layout; CODE_ARENA_DEB_TOOL=ar forces that). Set CODE_ARENA_DEB_MAINTAINER ("Name <mail>") to the
# maintainer's own: the default is a placeholder. SOURCE_DATE_EPOCH, when set, is the files' time (default: the
# archive's newest file's, else now), so the same inputs give the same files.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
fail() {
  printf 'build-deb: %s\n' "$*" >&2
  exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

[ $# -ge 1 ] && [ $# -le 3 ] || fail "usage: build-deb.sh VERSION [DIST_DIR [OUT_DIR]]"
version=$1
dist=${2:-$here/../dist}
out=${3:-$dist}
case $version in
  '' | [!0-9]* | *[!0-9A-Za-z.+~-]*) fail "'$version' is not a version (2.1.0, no v)." ;;
esac
dist=$(cd "$dist" && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
# A pre-release's - is Debian's ~ (it sorts before the release).
debver=$(printf '%s' "$version" | tr '-' '~')
maintainer=${CODE_ARENA_DEB_MAINTAINER:-Code Arena Packagers <packagers@example.invalid>}
case $maintainer in *'<'*'@'*'>'*) ;; *) fail "CODE_ARENA_DEB_MAINTAINER must be 'Name <mail>'." ;; esac
tool=${CODE_ARENA_DEB_TOOL:-}
if [ -z "$tool" ]; then if has dpkg-deb; then tool=dpkg-deb; else tool=ar; fi; fi
case $tool in dpkg-deb | ar) ;; *) fail "CODE_ARENA_DEB_TOOL is dpkg-deb or ar." ;; esac
[ "$tool" = ar ] && ! has ar && fail "neither dpkg-deb nor ar is installed."
[ "$tool" = dpkg-deb ] && ! has dpkg-deb && fail "dpkg-deb is not installed."

work=$(mktemp -d "${TMPDIR:-/tmp}/build-deb.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

epoch=${SOURCE_DATE_EPOCH:-}
[ -n "$epoch" ] || epoch=$(date +%s)
rfc_date=$(date -u -d "@$epoch" -R 2>/dev/null || date -u -r "$epoch" '+%a, %d %b %Y %H:%M:%S +0000')

# tar with no owner and a fixed time, where tar can.
ctar() {
  if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$epoch" "$@"
  else
    tar "$@"
  fi
}

# The menu's entry, the file managers' items (packaging/linux, the program's own texts) and the icons, under $1.
desktop_files() {
  (cd "$here/../packaging/linux/share" && find . -type f) | while IFS= read -r f; do
    f=${f#./}
    mkdir -p "$1/$(dirname "$f")"
    cp "$here/../packaging/linux/share/$f" "$1/$f"
    chmod 0644 "$1/$f"
  done
  for size in 48 256; do
    mkdir -p "$1/icons/hicolor/${size}x$size/apps"
    cp "$here/../assets/icon/code-arena-$size.png" "$1/icons/hicolor/${size}x$size/apps/code-arena.png"
    chmod 0644 "$1/icons/hicolor/${size}x$size/apps/code-arena.png"
  done
  mkdir -p "$1/icons/hicolor/scalable/apps"
  cp "$here/../assets/icon/code-arena.svg" "$1/icons/hicolor/scalable/apps/code-arena.svg"
  chmod 0644 "$1/icons/hicolor/scalable/apps/code-arena.svg"
}

build_one() {
  rid=$1 arch=$2
  archive=$dist/code-arena-$version-$rid.tar.gz
  [ -f "$archive" ] || fail "$archive is not there."
  src=$work/src-$arch
  mkdir -p "$src"
  tar -xzf "$archive" -C "$src" --strip-components=1
  [ -f "$src/code-arena" ] || fail "$archive holds no code-arena."
  [ -f "$src/LICENSE" ] || fail "$archive holds no LICENSE."

  root=$work/root-$arch
  rm -rf "$root"
  mkdir -p "$root/usr/bin" "$root/usr/share/doc/code-arena" "$root/usr/share/man/man1" "$root/usr/share/code-arena"
  install -m 0755 "$src/code-arena" "$root/usr/bin/code-arena"
  if [ -f "$src/code-arena-ide" ]; then
    install -m 0755 "$src/code-arena-ide" "$root/usr/bin/code-arena-ide"
    desktop_files "$root/usr/share"
  fi
  [ -f "$src/README.txt" ] && install -m 0644 "$src/README.txt" "$root/usr/share/doc/code-arena/README.txt"
  printf 'apt\n' >"$root/usr/share/code-arena/installed-by"
  chmod 0644 "$root/usr/share/code-arena/installed-by"
  # Never another text than the last version's without need: dpkg asks an administrator who changed the file about a
  # new one, and unattended-upgrades holds such an update back.
  mkdir -p "$root/etc/apt/apt.conf.d"
  install -m 0644 "$here/../packaging/deb/51code-arena" "$root/etc/apt/apt.conf.d/51code-arena"

  # The copyright file, in the machine-readable format: the licence text as the archive has it.
  {
    cat <<'COPYRIGHT'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: code-arena
Source: https://github.com/Binchitects/code-arena

Files: *
Copyright: Binchitects
License: MIT
COPYRIGHT
    # The text of the licence: each line indented by one space, an empty line as " .".
    sed -e 's/[[:space:]]*$//' -e 's/^$/ ./' -e 's/^\([^ ]\)/ \1/' "$src/LICENSE" | sed '1{/^ \.$/d;}'
  } >"$root/usr/share/doc/code-arena/copyright"
  chmod 0644 "$root/usr/share/doc/code-arena/copyright"

  cat >"$work/changelog" <<CHANGELOG
code-arena ($debver) stable; urgency=medium

  * Release $version: https://github.com/Binchitects/code-arena/releases/tag/v$version

 -- $maintainer  $rfc_date
CHANGELOG
  gzip -9n -c "$work/changelog" >"$root/usr/share/doc/code-arena/changelog.Debian.gz"
  chmod 0644 "$root/usr/share/doc/code-arena/changelog.Debian.gz"

  # The manual page: the program's own help is the reference.
  cat >"$work/code-arena.1" <<MAN
.TH CODE-ARENA 1 "$(printf '%s' "$rfc_date" | cut -d' ' -f2-4)" "code-arena $version" "User Commands"
.SH NAME
code-arena \\- Farzan Arena's coding agent, for the terminal and an IDE
.SH SYNOPSIS
.B code-arena
[\\fIOPTIONS\\fR] [\\fICOMMAND\\fR]
.br
.B code-arena \\-p
\\fIPROMPT\\fR
.SH DESCRIPTION
Code Arena is Farzan Arena's coding agent: one program for the terminal and an IDE, working with every Farzan Arena
server from 8.0 on. \\fBcode-arena ide\\fR opens its own window; \\fBcode-arena ide \\-\\-web\\fR serves the IDE to a browser.
.SH COMMANDS
Run \\fBcode-arena \\-\\-help\\fR for the commands and options, and \\fBcode-arena doctor\\fR to check the set-up.
Sign in with \\fBcode-arena login \\-\\-url https://YOUR-ARENA\\fR.
.SH UPDATING
This program was installed by apt: update it with \\fBsudo apt update && sudo apt install \\-\\-only\\-upgrade code-arena\\fR.
\\fBcode-arena update\\fR does not replace files that apt owns.
.SH FILES
.TP
.I /etc/apt/apt.conf.d/51code-arena
Lets unattended\-upgrades update Code Arena, where this system updates its packages by itself. It turns nothing on.
.TP
.I ~/.config/code-arena
The person's settings.
.SH SEE ALSO
https://github.com/Binchitects/code-arena
MAN
  gzip -9n -c "$work/code-arena.1" >"$root/usr/share/man/man1/code-arena.1.gz"
  chmod 0644 "$root/usr/share/man/man1/code-arena.1.gz"

  find "$root" -type d -exec chmod 0755 {} +
  find "$root" -exec touch -h -d "@$epoch" {} + 2>/dev/null || true

  # control, md5sums
  ctl=$work/control-$arch
  rm -rf "$ctl"
  mkdir -p "$ctl"
  size=$(du -sk "$root" | cut -f1)
  cat >"$ctl/control" <<CONTROL
Package: code-arena
Version: $debver
Architecture: $arch
Maintainer: $maintainer
Installed-Size: $size
Section: devel
Priority: optional
Depends: libc6 (>= 2.35), libgcc-s1
Recommends: libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libgl1, libegl1, libvulkan1, libfontconfig1
Homepage: https://github.com/Binchitects/code-arena
Description: Farzan Arena's coding agent, for the terminal and an IDE
 Code Arena is Farzan Arena's coding agent, written in Rust: one program for the
 terminal and an IDE, working with every Farzan Arena server from 8.0 on.
 .
 Its IDE (code-arena ide) opens a window of its own; code-arena ide --web serves
 it to a browser instead.
CONTROL
  (cd "$root" && find . -type f | sort | sed 's|^\./||' | while IFS= read -r f; do
    printf '%s  %s\n' "$(md5sum "$f" | cut -d' ' -f1)" "$f"
  done) >"$ctl/md5sums"
  # Without this dpkg would write over what an administrator changed, and leave the file at a purge.
  printf '/etc/apt/apt.conf.d/51code-arena\n' >"$ctl/conffiles"
  chmod 0644 "$ctl/control" "$ctl/md5sums" "$ctl/conffiles"

  deb=$out/code-arena_${debver}_$arch.deb
  rm -f "$deb"
  case $tool in
    dpkg-deb)
      mkdir -p "$root/DEBIAN"
      cp "$ctl/control" "$ctl/md5sums" "$ctl/conffiles" "$root/DEBIAN/"
      chmod 0755 "$root/DEBIAN"
      # xz: every apt since 0.9 reads it; the default (zstd) is newer than some Ubuntu and Debian releases still in use.
      dpkg-deb --root-owner-group -Zxz -b "$root" "$deb" >/dev/null
      rm -rf "$root/DEBIAN"
      ;;
    ar)
      printf '2.0\n' >"$work/debian-binary"
      # (GNU tar, as every Linux has: the files are owned by root in the package.)
      ctar -czf "$work/control.tar.gz" -C "$ctl" ./control ./md5sums ./conffiles
      ctar -czf "$work/data.tar.gz" -C "$root" .
      (cd "$work" && ar rc "$deb" debian-binary control.tar.gz data.tar.gz)
      ;;
  esac
  printf 'build-deb: %s (%s)\n' "$deb" "$tool"
}

build_one linux-x64 amd64
build_one linux-arm64 arm64
