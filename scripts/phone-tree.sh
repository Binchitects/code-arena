#!/bin/sh
# What the Android app's library is made of: fails when a package is in it that has no business on a phone, or that is
# written around the computer's own store and programs. Without the tests' own packages (-e no-dev).
# Needs cargo and no Android: the tree is worked out from Cargo.lock.
set -eu
cd "$(dirname "$0")/.."
tree=$(cargo tree --locked -e no-dev -p ca-phone-jni --target aarch64-linux-android --prefix none --format '{p}')
printf '%s\n' "$tree" | grep -q '^ca-phone ' || { echo "phone-tree: ca-phone is not in the tree: this looks at the wrong thing" >&2; exit 1; }
bad=0
for name in ca-agent ca-tools ca-pty ca-workspace ca-sync ca-session ca-cli ca-native aws-lc-rs aws-lc-sys openssl-sys; do
  if printf '%s\n' "$tree" | grep -q "^$name "; then
    echo "phone-tree: $name is in the Android app's library:" >&2
    cargo tree --locked -e no-dev -p ca-phone-jni --target aarch64-linux-android -i "$name" >&2
    bad=1
  fi
done
[ "$bad" = 0 ] && echo "phone-tree: $(printf '%s\n' "$tree" | sed 's/ (\*)$//' | sort -u | wc -l | tr -d ' ') packages, none of the computer's own"
exit "$bad"
