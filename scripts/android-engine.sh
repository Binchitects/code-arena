#!/bin/sh
# Builds the Android app's engine (crates/ca-phone-jni) with the NDK and puts it where the Android plugin takes it from:
#   android/app/src/main/jniLibs/arm64-v8a/      every build
#   android/app/src/debug/jniLibs/x86_64/        try-out builds alone, for the emulator
# and beside it the licences of what the app is made of, for its About, and the font its signs are drawn with:
#   android/app/src/main/assets/licences.txt and codicon.ttf
# Usage: scripts/android-engine.sh [arm64|x86_64]...   (both without a word)
# Wants python3, web/node_modules (npm ci), the NDK below under $ANDROID_HOME/ndk (or CODE_ARENA_NDK, its folder) and Rust's own library for the targets:
#   rustup target add aarch64-linux-android x86_64-linux-android
set -eu
cd "$(dirname "$0")/.."

# android/app/build.gradle names the same one.
ndk_version=29.0.14206865
# The oldest Android the app runs on: android/app/build.gradle, minSdk.
api=30

ndk=${CODE_ARENA_NDK:-${ANDROID_HOME:-/usr/local/lib/android/sdk}/ndk/$ndk_version}
case "$(uname -s)" in
  Linux) host=linux-x86_64 ;;
  Darwin) host=darwin-x86_64 ;;
  *) echo "android-engine: this script runs on Linux and macOS" >&2; exit 1 ;;
esac
bin=$ndk/toolchains/llvm/prebuilt/$host/bin
if [ ! -x "$bin/llvm-readelf" ]; then
  echo "android-engine: NDK $ndk_version is not at $ndk" >&2
  echo "there are: $(ls "$(dirname "$ndk")" 2>/dev/null | tr '\n' ' ')" >&2
  exit 1
fi

target_dir=${CARGO_TARGET_DIR:-target}
lib=libca_phone_jni.so
[ $# -gt 0 ] || set -- arm64 x86_64

# First, as it is done in a moment and may say no: a package that is new and brings no licence.
mkdir -p "$target_dir"
cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android > "$target_dir/android-metadata.json"
python3 scripts/android-licences.py "$target_dir/android-metadata.json" android/app/src/main/assets/licences.txt
# The window's own signs (crates/ca-native/assets/NOTICE).
cp crates/ca-native/assets/codicon.ttf android/app/src/main/assets/codicon.ttf

for abi in "$@"; do
  case "$abi" in
    arm64) target=aarch64-linux-android; to=android/app/src/main/jniLibs/arm64-v8a ;;
    x86_64) target=x86_64-linux-android; to=android/app/src/debug/jniLibs/x86_64 ;;
    *) echo "android-engine: $abi? arm64 or x86_64" >&2; exit 2 ;;
  esac
  low=$(printf %s "$target" | tr - _)
  up=$(printf %s "$low" | tr '[:lower:]' '[:upper:]')
  # ring and SQLite are C: they are compiled by the NDK too. A phone with pages of 16 KB loads only a library whose
  # parts are laid out for them.
  env \
    "CARGO_TARGET_${up}_LINKER=$bin/$target$api-clang" \
    "CARGO_TARGET_${up}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
    "CC_$low=$bin/$target$api-clang" \
    "AR_$low=$bin/llvm-ar" \
    cargo build --locked --profile phone -p ca-phone-jni --target "$target"
  made=$target_dir/$target/phone/$lib

  # Every part that is loaded, laid out for 16 KB.
  "$bin/llvm-readelf" -lW "$made" | awk '
    $1 == "LOAD" { n++; if ($NF != "0x4000" && $NF != "0x10000") bad = bad " " $NF }
    END {
      if (!n) { print "android-engine: no part of it is loaded?" > "/dev/stderr"; exit 1 }
      if (bad != "") { print "android-engine: laid out for" bad ", not for 16 KB" > "/dev/stderr"; exit 1 }
    }'
  # Java looks its functions up by their names: these five and no other.
  given=$("$bin/llvm-nm" -D --defined-only "$made" | awk '$NF ~ /^Java_/ { sub(/^Java_codearena_shell_Engine_/, "", $NF); print $NF }' | sort | tr '\n' ' ')
  if [ "$given" != "give page shell start stop " ]; then
    echo "android-engine: it gives Java: $given" >&2
    exit 1
  fi
  # What it needs of the system is on every Android: nothing else is in the app.
  needs=$("$bin/llvm-readelf" -dW "$made" | sed -n 's/.*(NEEDED).*\[\(.*\)\].*/\1/p' | grep -vxE 'lib(c|m|dl|log)\.so' || true)
  if [ -n "$needs" ]; then
    echo "android-engine: it needs $needs, which the app does not bring" >&2
    exit 1
  fi
  mkdir -p "$to"
  cp "$made" "$to/$lib"
  echo "android-engine: $to/$lib, $(wc -c < "$made" | tr -d ' ') bytes"
done
