#!/usr/bin/env bash
# Packages one built binary: dist/code-arena-<version>-<rid>.tar.gz (.zip on Windows), with README.txt and LICENSE,
# then writes dist/SHA256SUMS for every package of that version in dist/.
#
#   scripts/package.sh <cargo target> <rid> <version>
#   scripts/package.sh x86_64-unknown-linux-musl linux-x64 0.1.0
set -euo pipefail
target=$1 rid=$2 version=$3
root=$(cd "$(dirname "$0")/.." && pwd)
target_dir=${CARGO_TARGET_DIR:-$root/target}
exe=code-arena
case $rid in win-*) exe=code-arena.exe ;; esac
bin=$target_dir/$target/release/$exe
[ -f "$bin" ] || { echo "no binary at $bin: build it first (cargo build --release --target $target)" >&2; exit 1; }

name=code-arena-$version-$rid
stage=$root/dist/$name
rm -rf "$stage" && mkdir -p "$stage"
cp "$bin" "$stage/"
# The IDE's launcher for the desktop (no console on Windows), when this build has it.
ide=$target_dir/$target/release/${exe/code-arena/code-arena-ide}
[ -f "$ide" ] && cp "$ide" "$stage/"
cp "$root/LICENSE" "$stage/LICENSE"
# macOS shows a program's icon only for an app: one with a launcher for the code-arena-ide beside it. The programs
# themselves stay beside it, where a self-update replaces code-arena.
case $rid in
  osx-*)
    app="$stage/Code Arena.app/Contents"
    mkdir -p "$app/MacOS" "$app/Resources"
    sed "s/@VERSION@/$version/g" "$root/crates/ca-cli/assets/Info.plist" > "$app/Info.plist"
    cp "$root/assets/icon/code-arena.icns" "$app/Resources/"
    cat > "$app/MacOS/code-arena-launcher" <<'SH'
#!/bin/sh
# Starts the code-arena-ide beside this app, in the home folder. An app from the Finder has only the system's
# short PATH, so the agent would not find cargo, node or a Homebrew tool: the system's own list and the usual places.
eval "$(/usr/libexec/path_helper -s 2>/dev/null)"
PATH="$PATH:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:$HOME/.cargo/bin:$HOME/.local/bin"
export PATH
here=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$HOME" 2>/dev/null
[ -x "$here/code-arena-ide" ] && exec "$here/code-arena-ide" "$@"
osascript -e 'display alert "Code Arena" message "code-arena-ide is not beside this app. In Terminal, run code-arena install from the folder you keep code-arena in: it makes an app in your Applications folder."'
exit 1
SH
    chmod 755 "$app/MacOS/code-arena-launcher"
    ;;
esac
case $rid in
  *-static) note="This build serves the IDE to a browser (code-arena ide); it runs on any Linux." ;;
  linux-*) note="code-arena ide opens its own window (it needs glibc 2.35 or later and a GPU driver with Vulkan or
OpenGL); the -static package runs on any Linux and serves the IDE to a browser instead." ;;
  *) note="code-arena ide opens its own window; code-arena ide --browser serves it to a browser instead." ;;
esac
case $rid in
  win-*) desktop="shortcuts, and Open in Code Arena on folders" ;;
  osx-*) desktop="Code Arena.app in your Applications folder" ;;
  *) desktop="the applications menu and Code Arena's icon, and Open in Code Arena on folders" ;;
esac
extra=""
case $rid in
  osx-*) extra="
Code Arena.app here opens the window while it stays beside code-arena-ide. It is not signed: macOS may refuse a
downloaded copy until you allow it (System Settings, Privacy & Security), or may run it from another place, where it
cannot find the program. The app that code-arena install makes has neither trouble.
" ;;
esac
cat > "$stage/README.txt" <<TXT
Code Arena $version ($rid)

Farzan Arena's coding agent. One program, nothing to install.
$note

  1. Put $exe on your PATH.
  2. Sign in:      code-arena login --url https://YOUR-ARENA
                   (your API key is under Your account → API key in Arena)
  3. Check:        code-arena doctor
  4. Use it:       code-arena -p "what does this project do?"
  5. Optionally:   code-arena install   ($desktop)
                   code-arena uninstall takes it away again.
$extra
This is the package the install scripts on the releases page (install.sh, install.ps1) put in place. Its programs
are not signed; SHA256SUMS beside it there holds its SHA-256, from the same place as the package itself.

Your settings are in ~/.config/code-arena (Windows: %APPDATA%\\code-arena).
Source and licence (MIT): https://github.com/Binchitects/code-arena
TXT

cd "$root/dist"
# macOS's tar adds a ._ file for a file's attributes, which an update refuses as not the package's own.
export COPYFILE_DISABLE=1
# The same bytes for the same inputs: no owner, the last commit's time on every file.
stamp=$(git -C "$root" log -1 --format=%ct 2>/dev/null || date +%s)
case $rid in
  win-*)
    rm -f "$name.zip"
    if command -v 7z >/dev/null; then 7z a -tzip -bso0 "$name.zip" "$name" ; else zip -qr "$name.zip" "$name"; fi
    ;;
  *)
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$stamp" -czf "$name.tar.gz" "$name" 2>/dev/null \
      || tar -czf "$name.tar.gz" "$name"
    ;;
esac
rm -rf "$stage"

sums=$(ls code-arena-"$version"-*.tar.gz code-arena-"$version"-*.zip 2>/dev/null || true)
if command -v sha256sum >/dev/null; then sha256sum $sums > SHA256SUMS; else shasum -a 256 $sums > SHA256SUMS; fi
echo "dist/$name: $(ls "$name".* | head -1)"
