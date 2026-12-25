#!/bin/sh
# Whether Mac programs are for the system a package's name says, and signed as that system asks.
#
#   scripts/mac-arch.sh osx-arm64|osx-x64 PROGRAM...
set -eu

[ $# -ge 2 ] || { echo "usage: mac-arch.sh osx-arm64|osx-x64 PROGRAM..." >&2; exit 2; }
case $1 in
  osx-arm64) want=arm64 ;;
  osx-x64) want=x86_64 ;;
  *) echo "mac-arch: '$1' is no Mac's package" >&2; exit 2 ;;
esac
shift
for program in "$@"; do
  have=$(lipo -archs "$program") || { echo "mac-arch: $program cannot be read" >&2; exit 1; }
  [ "$have" = "$want" ] || { echo "mac-arch: $program is for '$have', not for $want" >&2; exit 1; }
  if [ "$want" = arm64 ]; then
    codesign --verify "$program" || { echo "mac-arch: $program has no good signature: Apple silicon would not start it" >&2; exit 1; }
  fi
  echo "$program: $have"
done
