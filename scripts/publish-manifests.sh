#!/bin/sh
# Writes the Homebrew formulae (Formula/) and the Scoop manifest (bucket/) of this repository, which is the tap and the
# bucket itself:
#
#   scripts/publish-manifests.sh SUMS_DIR [OUT_DIR]
#
# SUMS_DIR holds each release's SHA256SUMS as VERSION.sums. The newest version is Formula/code-arena.rb and
# bucket/code-arena.json; every version is also Formula/code-arena@VERSION.rb. Scoop makes an older version from the
# manifest's autoupdate (`scoop install code-arena@2.5.0`); such a version is pinned until it is uninstalled.
set -eu
CDPATH=
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 1 ] || { echo "usage: publish-manifests.sh SUMS_DIR [OUT_DIR]" >&2; exit 1; }
sums=$(cd "$1" && pwd)
out=${2:-$root}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
versions=$(cd "$sums" && for f in *.sums; do printf '%s\n' "${f%.sums}"; done | sort -V)
[ -n "$versions" ] || { echo "no .sums file in $sums" >&2; exit 1; }
mkdir -p "$out/Formula" "$out/bucket"
rm -f "$out"/Formula/code-arena.rb "$out"/Formula/code-arena@*.rb
for v in $versions; do
  PACKAGING_OUT=$work/$v PACKAGING_TOOLS="homebrew scoop" sh "$root/scripts/package-manifests.sh" "$v" "$sums/$v.sums" >/dev/null
  # Homebrew names the class of code-arena@2.5.0 CodeArenaAT250.
  sed "s/^class CodeArena < Formula/class CodeArenaAT$(printf '%s' "$v" | tr -d '.') < Formula/" \
    "$work/$v/homebrew/code-arena.rb" >"$out/Formula/code-arena@$v.rb"
  latest=$v
done
cp "$work/$latest/homebrew/code-arena.rb" "$out/Formula/code-arena.rb"
cp "$work/$latest/scoop/code-arena.json" "$out/bucket/code-arena.json"
printf 'publish-manifests: %s versions, newest %s\n' "$(printf '%s\n' "$versions" | wc -l)" "$latest"
