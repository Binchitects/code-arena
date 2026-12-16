#!/bin/sh
# Installs Code Arena for this user (no sudo): Linux (x64, arm64) and macOS (x64, arm64).
#
#   curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh
#
# It takes the latest release (or CODE_ARENA_VERSION, e.g. 1.6.0) from the project's GitHub releases, or from
# CODE_ARENA_MIRROR: a folder an admin serves (http or https) holding a release's files as they are on the releases
# page, SHA256SUMS, SHA256SUMS.sig and the archives (your Arena's mirror of the releases, when its admins keep one:
# they give its address; CURL_CA_BUNDLE names your company's CA when the mirror's certificate is from it). The
# archive is checked against SHA256SUMS and refused when its line is missing or does not match.
#
# A released install.sh carries Code Arena's release key (put below by the release), and checks with openssl that
# SHA256SUMS is signed with it: refused when the signature does not match; from CODE_ARENA_MIRROR, refused too when
# there is no signature or no openssl. Without openssl or a signature on GitHub, it says the signature was not
# checked, and SHA256SUMS (from the same place as the archive) catches a broken download only. A copy that carries no
# key checks no signature, and says so.
#
# The archive's files (code-arena, code-arena-ide, Code Arena.app on macOS, README.txt, LICENSE) go together into
# CODE_ARENA_INSTALL_DIR (default ~/.code-arena/bin); other files there are left as they are. On Linux the build
# that opens its own window needs glibc 2.35 or later: on musl or an older glibc the -static build is taken, whose
# IDE runs in a browser. CODE_ARENA_STATIC=1 takes the -static build anyway, CODE_ARENA_STATIC=0 never.
#
# The script is one function, called on its last line: a download of it that is cut short runs nothing.
set -eu

RELEASES="https://github.com/Binchitects/code-arena/releases"

# Code Arena's release keys (PUBLIC KEY blocks), put here by the release (scripts/release-keys.sh stamp); none here:
# no signature is checked.
release_keys() {
  cat <<'RELEASE_KEYS'
RELEASE_KEYS
}

say() { printf '%s\n' "$*"; }
fail() {
  printf 'Code Arena was not installed: %s\n' "$*" >&2
  exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

# fetch URL FILE: the whole file, or a failure (an error status or a transfer cut short fails both tools).
fetch() {
  case $1 in
    https://*)
      if has curl; then
        curl -fsSL --retry 2 --proto '=https' --proto-redir '=https' -o "$2" "$1" || fail "$1 could not be downloaded."
      elif has wget; then
        wget -q -O "$2" "$1" || fail "$1 could not be downloaded."
      else
        fail "it needs curl or wget."
      fi
      ;;
    http://*)
      if has curl; then
        curl -fsSL --retry 2 -o "$2" "$1" || fail "$1 could not be downloaded."
      elif has wget; then
        wget -q -O "$2" "$1" || fail "$1 could not be downloaded."
      else
        fail "it needs curl or wget."
      fi
      ;;
    *) fail "$1 is not an http or https address." ;;
  esac
}

# fetch, but a failure is said by the return code only.
try_fetch() {
  case $1 in
    https://*)
      if has curl; then
        curl -fsSL --retry 2 --proto '=https' --proto-redir '=https' -o "$2" "$1" 2>/dev/null
      else
        wget -q -O "$2" "$1"
      fi
      ;;
    *)
      if has curl; then curl -fsSL --retry 2 -o "$2" "$1" 2>/dev/null; else wget -q -O "$2" "$1"; fi
      ;;
  esac
}

# Whether SHA256SUMS ($tmp/SHA256SUMS, from $from) is signed with one of the release keys: $signed is yes when it is
# checked and is, nothing when it could not be checked (said); a signature that does not match fails, and from a
# mirror so does none at all.
check_signature() {
  signed=""
  release_keys >"$tmp/keys.pem"
  if ! grep -q '^-----BEGIN PUBLIC KEY-----$' "$tmp/keys.pem"; then
    say "This install.sh carries no release key: no signature is checked."
    return 0
  fi
  if ! has openssl; then
    [ -z "$mirror" ] || fail "it needs openssl to check that the release at $from is signed with Code Arena's release key."
    say "openssl is not here: the release's signature is not checked."
    return 0
  fi
  if ! try_fetch "$from/SHA256SUMS.sig" "$tmp/SHA256SUMS.sig"; then
    [ -z "$mirror" ] || fail "$from has no SHA256SUMS.sig: a mirror's release must be signed with Code Arena's release key."
    say "There is no SHA256SUMS.sig at $from: the release's signature is not checked."
    return 0
  fi
  mkdir "$tmp/keys"
  awk -v d="$tmp/keys" '/^-----BEGIN PUBLIC KEY-----$/ { n++; f = d "/key." n ".pem"; inside = 1 } inside { print > f } /^-----END PUBLIC KEY-----$/ { if (inside) close(f); inside = 0 }' "$tmp/keys.pem"
  for k in "$tmp"/keys/key.*.pem; do
    if openssl dgst -sha256 -verify "$k" -signature "$tmp/SHA256SUMS.sig" "$tmp/SHA256SUMS" >/dev/null 2>&1; then
      signed=yes
      return 0
    fi
  done
  fail "SHA256SUMS at $from is not signed with Code Arena's release key: nothing was installed."
}

# The SHA-256 of a file, in lower case.
sum_of() {
  if has sha256sum; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif has shasum; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  elif has openssl; then
    openssl dgst -sha256 "$1" | sed 's/^.*= *//'
  else
    fail "it needs sha256sum, shasum or openssl to check the download."
  fi
}

# Whether this Linux takes the -static build: musl, or glibc older than 2.35, or no glibc found.
wants_static() {
  case ${CODE_ARENA_STATIC:-} in
    1 | yes | true) why="CODE_ARENA_STATIC is set" && return 0 ;;
    0 | no | false) return 1 ;;
  esac
  if has ldd && ldd --version 2>&1 | grep -qi musl; then
    why="this system's C library is musl"
    return 0
  fi
  glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed -n 's/^glibc \([0-9][0-9]*\)\.\([0-9][0-9]*\).*/\1 \2/p') || glibc=""
  if [ -z "$glibc" ]; then
    why="no glibc was found"
    return 0
  fi
  major=${glibc% *}
  minor=${glibc#* }
  if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 35 ]; }; then
    why="this system's glibc is $major.$minor, older than 2.35"
    return 0
  fi
  return 1
}

# This system as the releases name it: linux-x64, linux-arm64-static, osx-arm64...
platform() {
  os=$(uname -s)
  machine=$(uname -m)
  case $machine in
    x86_64 | amd64) arch=x64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *) fail "there is no Code Arena build for this processor ($machine); the builds are for x64 and arm64." ;;
  esac
  case $os in
    Linux)
      rid=linux-$arch
      why=""
      if wants_static; then
        rid=$rid-static
        say "Taking the -static build: $why. Its IDE runs in a browser (code-arena ide)."
      fi
      ;;
    Darwin)
      # A shell under Rosetta says x86_64 on an Apple processor: the arm64 build is the one to run there.
      if [ "$arch" = x64 ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
        arch=arm64
      fi
      rid=osx-$arch
      ;;
    *) fail "there is no Code Arena build for $os here; on Windows, use install.ps1." ;;
  esac
}

# The names in SHA256SUMS (a leading * is sha256sum's binary mark) that are archives of this system's build. A line
# may end in \r: the file copied with Windows line ends.
archives_for() {
  awk -v rid="$2" '{ sub(/\r$/, ""); f = $2; sub(/^\*/, "", f); if (f ~ ("^code-arena-[0-9A-Za-z.+-]+-" rid "\\.tar\\.gz$")) print f }' "$1"
}

# The sum SHA256SUMS lists for one file name, or nothing.
listed() {
  awk -v n="$2" '{ sub(/\r$/, ""); f = $2; sub(/^\*/, "", f); if (f == n) print tolower($1) }' "$1" | sort -u
}

# A folder moved aside into the staging folder and not yet replaced (a failed or interrupted swap) goes back.
put_back() {
  for old in "$stage"/.old-*; do
    [ -e "$old" ] || continue
    base=${old#"$stage"/.old-}
    if [ ! -e "$dest/$base" ]; then
      mv "$old" "$dest/$base" || return 1
    fi
  done
  return 0
}

cleanup() {
  [ -n "${tmp:-}" ] && rm -rf "$tmp"
  if [ -n "${stage:-}" ]; then
    if put_back; then
      rm -rf "$stage"
    else
      printf 'The earlier files in %s could not all be put back: they are in %s.\n' "$dest" "$stage" >&2
    fi
  fi
  return 0
}

main() {
  tmp=""
  stage=""
  trap cleanup EXIT
  trap 'exit 1' INT TERM HUP

  [ -n "${HOME:-}" ] || fail "HOME is not set."
  dest=${CODE_ARENA_INSTALL_DIR:-$HOME/.code-arena/bin}
  version=${CODE_ARENA_VERSION:-}
  version=${version#v}
  case $version in
    *[!0-9A-Za-z.+-]*) fail "CODE_ARENA_VERSION ($version) is not a version." ;;
  esac
  mirror=${CODE_ARENA_MIRROR:-}
  while [ -n "$mirror" ] && [ "${mirror%/}" != "$mirror" ]; do mirror=${mirror%/}; done

  platform
  if [ -n "$mirror" ]; then
    from=$mirror
  elif [ -n "$version" ]; then
    from=$RELEASES/download/v$version
  else
    from=$RELEASES/latest/download
  fi

  tmp=$(mktemp -d "${TMPDIR:-/tmp}/code-arena-install.XXXXXX") || fail "no temporary folder could be made."
  say "Looking in $from for Code Arena ${version:-(latest)} for $rid"
  fetch "$from/SHA256SUMS" "$tmp/SHA256SUMS"
  check_signature

  if [ -n "$version" ]; then
    name=code-arena-$version-$rid.tar.gz
  else
    names=$(archives_for "$tmp/SHA256SUMS" "$rid")
    [ -n "$names" ] || fail "SHA256SUMS at $from lists no build for $rid."
    case $names in
      *"
"*) fail "SHA256SUMS at $from lists more than one version for $rid: set CODE_ARENA_VERSION to the one to install." ;;
    esac
    name=$names
    version=${name#code-arena-}
    version=${version%-"$rid".tar.gz}
  fi

  want=$(listed "$tmp/SHA256SUMS" "$name")
  [ -n "$want" ] || fail "SHA256SUMS at $from has no line for $name, so it cannot be checked."
  case $want in
    *[!0-9a-f]*) fail "SHA256SUMS at $from does not give one SHA-256 for $name." ;;
  esac
  [ "${#want}" -eq 64 ] || fail "SHA256SUMS at $from does not give a SHA-256 for $name."

  say "Downloading $name"
  fetch "$from/$name" "$tmp/$name"
  got=$(sum_of "$tmp/$name" | tr 'A-F' 'a-f')
  [ "$got" = "$want" ] \
    || fail "$name does not match SHA256SUMS (its SHA-256 is ${got:-unknown}, the list's $want): it was not installed."
  if [ -n "$signed" ]; then
    say "Checked: SHA256SUMS is signed with Code Arena's release key, and $name matches it."
  else
    say "Checked against SHA256SUMS from the same place (not a signature: it catches a broken download only)."
  fi

  mkdir "$tmp/x"
  tar -xzf "$tmp/$name" -C "$tmp/x" || fail "$name could not be unpacked."
  src=$tmp/x/code-arena-$version-$rid
  [ -f "$src/code-arena" ] || fail "$name does not hold code-arena-$version-$rid/code-arena."

  case $dest in
    /*) ;;
    *) dest=$(pwd)/$dest ;;
  esac
  mkdir -p "$dest" || fail "$dest could not be made."
  was=""
  [ -e "$dest/code-arena" ] && was=yes
  # Copied beside the install first (the same file system), then each renamed into place: a program that is
  # running keeps running, and a failure before the renames leaves the install as it was. A folder moved aside is
  # put back by cleanup when the swap fails or is interrupted.
  stage=$(mktemp -d "$dest/.code-arena-install.XXXXXX") || fail "$dest is not writable."
  cp -R "$src/." "$stage/" || fail "the files could not be copied to $dest."
  chmod 755 "$stage/code-arena"
  [ -f "$stage/code-arena-ide" ] && chmod 755 "$stage/code-arena-ide"
  for f in "$stage"/* "$stage"/.[!.]*; do
    [ -e "$f" ] || continue
    base=$(basename "$f")
    [ "$base" = code-arena ] && continue
    if [ -d "$f" ]; then
      # A folder (Code Arena.app) is swapped whole: the old one moved aside, the new one in, the old one gone.
      if [ -e "$dest/$base" ]; then
        mv "$dest/$base" "$stage/.old-$base" || fail "$dest/$base could not be replaced."
      fi
      mv "$f" "$dest/$base" || fail "$dest/$base could not be put in place."
      rm -rf "$stage/.old-$base"
    else
      mv -f "$f" "$dest/$base" || fail "$dest/$base could not be replaced."
    fi
  done
  mv -f "$stage/code-arena" "$dest/code-arena" || fail "$dest/code-arena could not be replaced."
  rm -rf "$stage"
  stage=""

  say ""
  if [ -n "$was" ]; then
    say "Code Arena $version ($rid) replaced the one in $dest. A Code Arena that is running goes on as it was until it is started again."
  else
    say "Code Arena $version ($rid) is in $dest."
  fi
  if ! "$dest/code-arena" --version </dev/null >/dev/null 2>&1; then
    case $rid in
      linux-*-static) say "But it did not start here: see $dest/README.txt." ;;
      linux-*) say "But it did not start here: run this again with CODE_ARENA_STATIC=1 for the build that runs on any Linux." ;;
      *) say "But it did not start here: see $dest/README.txt." ;;
    esac
  fi
  run=code-arena
  case ":${PATH:-}:" in
    *":$dest:"*) ;;
    *)
      run="\"$dest/code-arena\""
      say ""
      say "$dest is not on your PATH. To run code-arena by name, add this line to your shell's profile"
      say "(~/.profile, ~/.bashrc or ~/.zshrc) and open a new terminal:"
      say "  export PATH=\"$dest:\$PATH\""
      ;;
  esac
  say ""
  say "Next, sign in to your Arena (your API key is under Your account, API key):"
  say "  $run login --url https://YOUR-ARENA"
  say "Then $run doctor checks it, and $run install adds Code Arena to your desktop."
}

main "$@"
