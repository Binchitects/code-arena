#!/bin/sh
# Tests what decides that a release is made public (scripts/release-complete.sh, scripts/release-publish.sh) and that
# one which failed is tried again (scripts/release-retry.sh), with made-up releases and a stand-in for gh. Nothing is
# downloaded, and GitHub is not asked.
#
#   sh scripts/release-test.sh
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/code-arena-release-test.XXXXXX")
trap 'rm -rf "${work:?}"' EXIT
trap 'exit 1' INT TERM HUP

failed=0
check() {
  what=$1
  shift
  if "$@"; then
    printf 'ok    %s\n' "$what"
  else
    printf 'FAIL  %s\n' "$what"
    failed=$((failed + 1))
  fi
}
fails() { ! "$@"; }
is() { [ "$1" = "$2" ] || { printf '      %s\n      is not %s\n' "$1" "$2"; return 1; }; }

V=9.9.9
: >"$work/no-keys"
printf -- '-----BEGIN PUBLIC KEY-----\nx\n-----END PUBLIC KEY-----\n' >"$work/keys"
FILES="code-arena-$V-linux-x64.tar.gz code-arena-$V-linux-arm64.tar.gz code-arena-$V-linux-x64-static.tar.gz
code-arena-$V-linux-arm64-static.tar.gz code-arena-$V-osx-x64.tar.gz code-arena-$V-osx-arm64.tar.gz
code-arena-$V-win-x64.zip code-arena-$V-win-arm64.zip code-arena-vscode-$V.vsix code-arena_${V}_amd64.deb
code-arena_${V}_arm64.deb code-arena-$V-1.x86_64.rpm code-arena-$V-1.aarch64.rpm code-arena-packaging-$V.tar.gz
install.sh install.ps1"

# A made-up release in a new folder, $d, without the file named (none: with every file).
n=0
release_without() {
  n=$((n + 1))
  d=$work/dist-$n
  mkdir "$d"
  for f in $FILES; do
    [ "$f" = "$1" ] || echo "$f" >"$d/$f"
  done
  sums="$(cd "$d" && sha256sum *)"
  [ "$1" = SHA256SUMS ] || printf '%s\n' "$sums" >"$d/SHA256SUMS"
}
complete() { sh "$here/release-complete.sh" "$V" "$1" "${2:-$work/no-keys}" 2>"$work/err"; }

# ---- the list ----
release_without none
check "a folder with every file is whole" complete "$d"
for lost in $FILES SHA256SUMS; do
  release_without "$lost"
  check "without $lost it is not, and that is what is said" is "$(complete "$d" || true)" "$lost: missing"
done
release_without none
: >"$d/install.ps1"
check "an empty file does not count" is "$(complete "$d" || true)" "install.ps1: empty"
release_without none
echo other >"$d/install.sh"
check "nor one that is not the one in SHA256SUMS" is "$(complete "$d" || true)" "install.sh: not in SHA256SUMS with its hash"
release_without none
check "with a key the signature must be there" is "$(complete "$d" "$work/keys" || true)" "SHA256SUMS.sig: missing"
echo sig >"$d/SHA256SUMS.sig"
check "and is enough" complete "$d" "$work/keys"
release_without none
echo x >"$d/notes.txt"
check "a file more does not hold it back" complete "$d"
check "but is named" grep -q 'notes.txt is not on the list' "$work/err"
names() { ls "$d" | sh "$here/release-complete.sh" "$V" - "$work/no-keys"; }
release_without none
check "names on stdin are looked at alike" names
release_without "code-arena-$V-osx-arm64.tar.gz"
check "and what is missing there is named" is "$(names || true)" "code-arena-$V-osx-arm64.tar.gz: missing"
check "a version with a v is refused" fails sh "$here/release-complete.sh" "v$V" "$d" 2>/dev/null

# The systems of the build matrix are those of the list.
matrix=$(sed -n 's/^ *- { rid: \([a-z0-9-]*\),.*/\1/p' "$root/.github/workflows/release.yml" | sort)
listed=$(printf '%s\n' $FILES | grep -E -- '-(linux|osx|win)-' | sed "s/^code-arena-$V-//; s/\.tar\.gz\$//; s/\.zip\$//" | sort)
check "the build matrix makes the archives of the list" is "$matrix" "$listed"

# ---- the draft made public ----
# A gh whose release is a folder: assets/, and the files "draft", "pre" and "latest" for what it is. GH_DOWN: what
# GitHub does not answer.
mkdir -p "$work/bin"
cat >"$work/bin/gh" <<'GH'
#!/bin/sh
set -eu
r=$GH_FAKE
echo "$*" >>"$r.log"
if [ "$1 $2" = "${GH_DOWN:-none}" ]; then echo "HTTP 502: Bad Gateway" >&2; exit 1; fi
case "$1 $2" in
  "release view")
    [ -d "$r" ] || { echo "release not found" >&2; exit 1; }
    case "$*" in
      *isDraft*) echo "$(cat "$r/draft") $(cat "$r/pre")" ;;
      *assets*) ls "$r/assets" | grep -vxF "${GH_LOSES:-none}" ;;
    esac ;;
  "release create")
    mkdir -p "$r/assets"
    echo false >"$r/pre"
    case "$*" in *--draft*) echo true >"$r/draft" ;; *) echo false >"$r/draft" ;; esac ;;
  "release upload")
    shift 3
    for f in "$@"; do [ "$f" = --clobber ] || cp "$f" "$r/assets/"; done ;;
  "release list") printf '%s\n' ${GH_TAGS:-v1.0.0} ;;
  "release edit")
    echo false >"$r/draft"
    echo false >"$r/pre"
    case "$*" in *--latest=true*) : >"$r/latest" ;; esac ;;
  *) echo "gh $*?" >&2; exit 9 ;;
esac
GH
chmod 755 "$work/bin/gh"
GH_FAKE=$work/release-1
export GH_FAKE
# The scripts beside keys of their own: the repository's may hold one or not.
mkdir -p "$work/repo/scripts" "$work/repo/keys"
cp "$here/release-complete.sh" "$here/release-publish.sh" "$work/repo/scripts/"
: >"$work/repo/keys/release-keys.pem"
echo notes >"$work/notes.md"
publish() { PATH="$work/bin:$PATH" sh "$work/repo/scripts/release-publish.sh" "v$V" "$d" "$work/notes.md" >"$work/out" 2>&1; }

release_without "code-arena-$V-osx-arm64.tar.gz"
check "a release without one system fails" fails publish
check "and says which" grep -q "::error::code-arena-$V-osx-arm64.tar.gz: missing" "$work/out"
check "it is a draft" grep -q true "$GH_FAKE/draft"
check "with what was built" test -e "$GH_FAKE/assets/code-arena-$V-win-x64.zip"
check "and was never made public" fails grep -q "release edit" "$GH_FAKE.log"
release_without none
check "once that system is built it is published" publish
check "it is no draft" grep -q false "$GH_FAKE/draft"
check "it is the latest" test -e "$GH_FAKE/latest"
: >"$GH_FAKE.log"
release_without install.sh
check "a public one that is whole is left alone" publish
check "nothing is put on it" fails grep -q "release upload" "$GH_FAKE.log"
GH_FAKE=$work/release-2
release_without none
GH_LOSES=code-arena_${V}_arm64.deb
export GH_LOSES
check "a file GitHub does not have keeps it a draft" fails publish
check "and is named" grep -q "on GitHub: code-arena_${V}_arm64.deb: missing" "$work/out"
check "a draft it is" grep -q true "$GH_FAKE/draft"
unset GH_LOSES
GH_TAGS="v1.0.0 v9.10.0"
export GH_TAGS
check "one completed after a newer one was published is public" publish
check "no draft any more" grep -q false "$GH_FAKE/draft"
check "but not the latest" fails test -e "$GH_FAKE/latest"
unset GH_TAGS

# What GitHub does not answer is no answer: neither "there is none" nor "none is newer".
: >"$GH_FAKE.log"
GH_DOWN="release view"
export GH_DOWN
check "a release that cannot be looked at stops it" fails publish
check "and no second one is made" fails grep -q "release create" "$GH_FAKE.log"
GH_FAKE=$work/release-3
GH_DOWN="release list"
check "nor is one made public while the others cannot be listed" fails publish
check "it stays a draft" grep -q true "$GH_FAKE/draft"
unset GH_DOWN
check "the next try makes it public" publish
check "as the latest" test -e "$GH_FAKE/latest"

# The owner gave people what there was, as a pre-release; the files came later, and that try ended after the upload.
rm "$GH_FAKE/latest"
echo true >"$GH_FAKE/pre"
check "a whole pre-release is made the ordinary release" publish
check "and the latest" test -e "$GH_FAKE/latest"

# ---- one more try ----
again() { printf "$2" | sh "$here/release-retry.sh" "$1"; }
none='success\tGitHub Actions 1\nfailure\t\nfailure\tGitHub Actions 2\n'
work_failed='success\tGitHub Actions 1\nfailure\tGitHub Actions 2\nskipped\t\n'
check "a job that got no machine waits 10 minutes" is "$(again 1 "$none")" 600
check "then 30" is "$(again 2 "$none")" 1800
check "then an hour" is "$(again 3 "$none")" 3600
check "and no longer" is "$(again 4 "$none")" "stop: it was tried 4 times"
check "however often it is asked" is "$(again 40 "$none")" "stop: it was tried 40 times"
check "one that GitHub ended while it waited is the same" is "$(again 1 'cancelled\t\n')" 600
check "a job that failed at its work is tried once more" is "$(again 1 "$work_failed")" 60
check "and not twice" is "$(again 2 "$work_failed")" "stop: a job failed twice at its work"
check "nothing failed, nothing is tried" is "$(again 1 'success\tx\nskipped\t\n')" "stop: no job failed"

[ "$failed" -eq 0 ] || { printf '%s checks failed\n' "$failed" >&2; exit 1; }
echo "All checks passed."
