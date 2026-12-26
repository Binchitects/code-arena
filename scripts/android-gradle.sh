#!/bin/sh
# Gradle for android/: the runner's own, with its Java 17. There is no Gradle wrapper in the repository (its jar is a
# file nobody can read), so whether that Gradle is new enough for the Android plugin is looked at first.
#
#   scripts/android-gradle.sh :app:assembleDebug ...
set -eu
cd "$(dirname "$0")/.."

# What the Android plugin named in android/settings.gradle wants.
wanted=9.6.0
have=$(gradle --version | sed -n 's/^Gradle //p')
if [ "$(printf '%s\n%s\n' "$wanted" "$have" | sort -V | head -n 1)" != "$wanted" ]; then
  echo "::error::This runner has Gradle $have, and the Android plugin in android/settings.gradle wants $wanted or later: take an older plugin there, or wait for the runner's next image."
  exit 1
fi
if [ -n "${JAVA_HOME_17_X64:-}" ]; then
  JAVA_HOME=$JAVA_HOME_17_X64
  export JAVA_HOME
fi
exec gradle -p android --no-daemon --console=plain "$@"
