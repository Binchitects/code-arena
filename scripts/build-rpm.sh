#!/bin/sh
# Makes code-arena-VERSION-1.x86_64.rpm and code-arena-VERSION-1.aarch64.rpm from the release's Linux archives that have the native window:
#
#   scripts/build-rpm.sh VERSION [DIST_DIR [OUT_DIR]]      DIST_DIR default dist, OUT_DIR default DIST_DIR
#
# With rpmbuild installed, packaging/rpm/code-arena.spec.in is built once for each architecture (no compiling: the spec has
# no %build). Without rpmbuild, the spec is only checked (its tags and sections) and the script says that no rpm
# was made, and exits 0 unless CODE_ARENA_REQUIRE_RPMBUILD=1 (the release's job sets that, after installing rpm).
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
fail() {
  printf 'build-rpm: %s\n' "$*" >&2
  exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

[ $# -ge 1 ] && [ $# -le 3 ] || fail "usage: build-rpm.sh VERSION [DIST_DIR [OUT_DIR]]"
version=$1
dist=${2:-$here/../dist}
out=${3:-$dist}
case $version in
  '' | [!0-9]* | *[!0-9A-Za-z.+~-]*) fail "'$version' is not a version (2.1.0, no v)." ;;
esac
case $version in *-*) fail "an RPM version has no '-': a pre-release ($version) is not packaged as an rpm." ;; esac
dist=$(cd "$dist" && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)

work=$(mktemp -d "${TMPDIR:-/tmp}/build-rpm.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

PACKAGING_OUT=$work/rendered PACKAGING_TOOLS=rpm sh "$here/package-manifests.sh" "$version" "$dist/SHA256SUMS" >/dev/null
spec=$work/rendered/rpm/code-arena.spec
[ -f "$spec" ] || fail "the spec was not rendered."

# The spec's text: what rpmbuild needs and this package promises.
for needle in '^Name:[[:space:]]*code-arena$' "^Version:[[:space:]]*$version\$" '^Release:' '^Summary:' '^License:[[:space:]]*MIT$' '^URL:' \
  '^%description' '^%prep' '^%install' '^%files' '^%changelog' '^ExclusiveArch:[[:space:]]*x86_64 aarch64'; do
  grep -Eq "$needle" "$spec" || fail "the spec lacks $needle."
done
grep -Eq '^%build' "$spec" && fail "the spec has a %build: this package is a prebuilt binary."
grep -q '@[A-Z_0-9]*@' "$spec" && fail "the spec has an unfilled placeholder."

if ! has rpmbuild; then
  [ "${CODE_ARENA_REQUIRE_RPMBUILD:-0}" = 1 ] && fail "rpmbuild is not installed."
  printf 'build-rpm: rpmbuild is not installed: the spec was only checked as text, no rpm was made.\n'
  exit 0
fi

top=$work/rpmbuild
mkdir -p "$top/SOURCES" "$top/SPECS" "$top/BUILD" "$top/RPMS" "$top/SRPMS" "$top/BUILDROOT"
for rid in linux-x64 linux-arm64; do
  f=$dist/code-arena-$version-$rid.tar.gz
  [ -f "$f" ] || fail "$f is not there."
  cp "$f" "$top/SOURCES/"
done
cp "$spec" "$top/SPECS/"
# The menu's entry, the file managers' items and the icons, as they sit under /usr/share.
share=$work/share
mkdir -p "$share/icons/hicolor/48x48/apps" "$share/icons/hicolor/256x256/apps" "$share/icons/hicolor/scalable/apps"
cp -R "$here/../packaging/linux/share/." "$share/"
cp "$here/../assets/icon/code-arena-48.png" "$share/icons/hicolor/48x48/apps/code-arena.png"
cp "$here/../assets/icon/code-arena-256.png" "$share/icons/hicolor/256x256/apps/code-arena.png"
cp "$here/../assets/icon/code-arena.svg" "$share/icons/hicolor/scalable/apps/code-arena.svg"
find "$share" -type d -exec chmod 0755 {} +
find "$share" -type f -exec chmod 0644 {} +
tar -czf "$top/SOURCES/code-arena-$version-desktop.tar.gz" -C "$share" .
for arch in x86_64 aarch64; do
  rpmbuild -bb --target "$arch" --define "_topdir $top" --define "_binary_payload w9.xzdio" "$top/SPECS/code-arena.spec" >"$work/log" 2>&1 \
    || { cat "$work/log" >&2; fail "rpmbuild failed for $arch."; }
  rpm=$(ls "$top/RPMS/$arch"/code-arena-"$version"-1.*.rpm 2>/dev/null | head -1)
  [ -f "$rpm" ] || fail "rpmbuild made no rpm for $arch."
  cp "$rpm" "$out/"
  printf 'build-rpm: %s\n' "$out/$(basename "$rpm")"
done
