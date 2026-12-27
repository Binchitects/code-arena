#!/bin/sh
# The app used as a person uses it, on an Android that is started and answers adb (the emulator of the workflow
# "Android"; never your own phone: it sets a screen lock and takes it off again): installed, paired by the pasted code
# with a real `code-arena phone serve` of this computer, its list, the phone turned, Back, killed and opened again.
#
#   scripts/android-emulator.sh APK PROGRAM
#   scripts/android-emulator.sh --test PROGRAM BRIDGE    the computer's half and the reading of a screen, without Android
#
# PROGRAM is `code-arena` as it was built, BRIDGE the example phone-bridge of ca-phone. OUT, a folder, is given a
# picture of each screen on the way, and what stood on the screen when something was not as it should be. Pairing, the
# sign-in and a certificate are black in theirs, but with the try-out APK in the emulator: what stands there is made
# up for the walk. Wants adb on the PATH and python3.
# PAIR_WORDS: the words of the page's button that opens "Connect a computer", when they are others.
set -eu
cd "$(dirname "$0")/.."
exec python3 scripts/android-emulator.py "$@"
