#!/bin/sh
# Tests what decides that a release is made public (scripts/release-complete.sh, scripts/release-publish.sh) and that
# one which failed is tried again (scripts/release-retry.sh, scripts/release-again.sh), and that the package
# repositories follow it once (scripts/packages-due.sh), and what signs the Android app (scripts/android-key.sh,
# scripts/android-sign.sh), with made-up releases and stand-ins for gh and for Android's build tools. Nothing is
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
code-arena-android-$V.apk install.sh install.ps1
$(for t in linux-x64 linux-arm64 alpine-x64 alpine-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64; do echo "code-arena-vscode-$V-$t.vsix"; done)"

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
pre=$V-rc1
made_pre() { printf '%s\n' $FILES SHA256SUMS | grep -vE '\.(deb|rpm)$' | sed "s/$V/$pre/"; }
check "a pre-release does without the packages that are not made of one" \
  sh -c 'printf "%s\n" "$1" | sh "$2/release-complete.sh" "$3" - "$4"' - "$(made_pre)" "$here" "$pre" "$work/no-keys"
made_as() { printf '%s\n' $FILES SHA256SUMS | grep -v "vscode-$V-\|android" | sed "s/$V/$1/"; }
old_says() { made_as "$1" | sh "$here/release-complete.sh" "$1" - "$work/no-keys" 2>/dev/null || true; }
check "a release before 2.13.0 has one package of the extension, and no Android app" is "$(old_says 2.12.9)" ""
check "from 2.13.0 on it has one for each platform too" is "$(old_says 2.13.0 | grep -c '^code-arena-vscode-')" 8
check "and the Android app" is "$(old_says 2.13.0 | grep -v '^code-arena-vscode-')" "code-arena-android-2.13.0.apk: missing"
check "so has a pre-release of it" is "$(old_says 2.13.0-rc1 | grep -c '^code-arena-vscode-2.13.0-rc1-.*\.vsix: missing$')" 8
check "one that is named as going out without the app does" sh -c '
  mkdir -p "$1/without/scripts" && sed "s/^WITHOUT_APP=.*/WITHOUT_APP=\"2.13.4 2.13.0\"/" "$2/release-complete.sh" >"$1/without/scripts/release-complete.sh"
  list() { sh "$1/without/scripts/release-complete.sh" "$2" --list "$1/no-keys"; }
  ! list "$1" 2.13.0 | grep -q android && list "$1" 2.13.1 | grep -qx code-arena-android-2.13.1.apk' - "$work" "$here"
check "the list is told, as release.yml asks for it" is \
  "$(sh "$here/release-complete.sh" "$V" --list "$work/no-keys" | sort)" "$(printf '%s\n' $FILES SHA256SUMS | sort)"
check "a version with a v is refused" fails sh "$here/release-complete.sh" "v$V" "$d" 2>/dev/null

# The systems of the build matrix are those of the list.
matrix=$(sed -n 's/^ *- { rid: \([a-z0-9-]*\),.*/\1/p' "$root/.github/workflows/release.yml" | sort)
listed=$(printf '%s\n' $FILES | grep -v vscode | grep -E -- '-(linux|osx|win)-' | sed "s/^code-arena-$V-//; s/\.tar\.gz\$//; s/\.zip\$//" | sort)
check "the build matrix makes the archives of the list" is "$matrix" "$listed"
targets=$(sed -n '/^for pair in/,/; do$/p' "$here/vsix-all.sh" | tr ' ' '\n' | sed -n 's/^\([a-z0-9-]*\):.*/\1/p' | sort)
check "vsix-all.sh makes the extension's packages of the list" is "$targets" "$(printf '%s\n' $FILES | sed -n "s/^code-arena-vscode-$V-\(.*\)\.vsix\$/\1/p" | sort)"
rids=$(sed -n '/^for pair in/,/; do$/p' "$here/vsix-all.sh" | tr ' ' '\n' | sed -n 's/^[a-z0-9-]*:\([a-z0-9-]*\);*$/\1/p' | sort -u)
check "of archives that the build matrix makes" is "$(printf '%s\n' "$rids" "$matrix" | sort | uniq -d)" "$rids"

# ---- the draft made public ----
# A gh whose release is a folder: assets/, and the files "draft", "pre" and "latest" for what it is. GH_DOWN: what
# GitHub does not answer.
mkdir -p "$work/bin"
cat >"$work/bin/gh" <<'GH'
#!/bin/sh
set -eu
r=$GH_FAKE
echo "$*" >>"$r.log"
if [ "$1 $2" = "${GH_DOWN:-none}" ] || [ "$1 $2 $5" = "${GH_DOWN:-none}" ]; then echo "HTTP 502: Bad Gateway" >&2; exit 1; fi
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

# The Android app could not be signed in this try (scripts/android-sign.sh leaves none), and the draft still has the one
# an earlier try put there.
GH_FAKE=$work/release-app
release_without none
check "a release with its app is published" publish
echo true >"$GH_FAKE/draft"
rm "$GH_FAKE/latest"
: >"$GH_FAKE.log"
release_without "code-arena-android-$V.apk"
check "a try that signed no app fails, though the draft has one from before" fails publish
check "  and names the app" grep -q "::error::code-arena-android-$V.apk: missing" "$work/out"
check "  it stays a draft" grep -q true "$GH_FAKE/draft"
check "  and is not made public" fails grep -q "release edit" "$GH_FAKE.log"
GH_FAKE=$work/release-2
release_without none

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

# A public one whose files cannot be listed now is not taken for one that lacks them.
: >"$GH_FAKE.log"
GH_DOWN="release view assets"
export GH_DOWN
check "a public release whose files cannot be listed stops it" fails publish
check "and nothing is put on it" fails grep -q "release upload" "$GH_FAKE.log"
unset GH_DOWN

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

# A gh that knows one Release run: "stands" holds an answer a line, each given once and the last one from then on ("-":
# no answer), "jobs" its jobs. The clock does not wait, and writes down how long it would have.
mkdir -p "$work/bin2"
cat >"$work/bin2/gh" <<'GH'
#!/bin/sh
set -eu
r=$GH_RUN
echo "$*" >>"$r/log"
case "$1 $2" in
  "api --paginate") if [ -e "$r/jobs-down" ]; then echo "HTTP 502" >&2; exit 1; fi; cat "$r/jobs" ;;
  api\ *)
    now=$(head -n 1 "$r/stands")
    if [ "$(wc -l <"$r/stands")" -gt 1 ]; then sed 1d "$r/stands" >"$r/rest"; mv "$r/rest" "$r/stands"; fi
    if [ "$now" = - ]; then echo "HTTP 502" >&2; exit 1; fi
    printf '%s\n' "$now" ;;
  "run rerun") if [ -e "$r/rerun-down" ]; then rm "$r/rerun-down"; echo "HTTP 502" >&2; exit 1; fi; : >"$r/again" ;;
  *) echo "gh $*?" >&2; exit 9 ;;
esac
GH
printf '#!/bin/sh\necho "$1" >>"$GH_RUN/slept"\n' >"$work/bin2/sleep"
chmod 755 "$work/bin2/gh" "$work/bin2/sleep"
GH_REPO=o/r
export GH_REPO GH_RUN
# A new run whose answers are these, and whose jobs are "$none"'s.
run_with() {
  n=$((n + 1))
  GH_RUN=$work/run-$n
  mkdir "$GH_RUN"
  : >"$GH_RUN/log"
  : >"$GH_RUN/slept"
  printf -- "$1" >"$GH_RUN/stands"
  printf "$none" >"$GH_RUN/jobs"
}
retry() { PATH="$work/bin2:$PATH" sh "$here/release-again.sh" 77 "$1" >"$work/out" 2>&1; }
bad='Release\t1\tcompleted\tfailure\n'
run_with "$bad"
check "a run that failed is run again" retry 1
check "its failed jobs alone" grep -qx "run rerun 77 --failed" "$GH_RUN/log"
check "after its wait" grep -qx 600 "$GH_RUN/slept"
run_with 'Release\t1\tin_progress\t\n'"$bad"
check "one that is ending is waited for" retry 1
check "and run again" test -e "$GH_RUN/again"
for other in 'Release\t2\tqueued\t\n' 'Release\t2\tcompleted\tfailure\n' 'Release\t1\tcompleted\tcancelled\n' \
  'Release\t1\tcompleted\tsuccess\n' 'CI\t1\tcompleted\tfailure\n'; do
  run_with "$other"
  check "nothing is done where it stands so: $other" retry 1
  check "  and nothing is run" fails test -e "$GH_RUN/again"
done
run_with "$bad"'Release\t2\tin_progress\t\n'
check "one the person ran during the wait is left to them" retry 1
check "  and not run twice" fails test -e "$GH_RUN/again"
run_with "$bad"'-\n-\n'"$bad"
check "an answer that does not come after the wait is asked for again" retry 1
check "  and the run is run again" test -e "$GH_RUN/again"
run_with "-\n"
check "a run nobody can tell of is no run that is well" fails retry 1
check "  and how to go on is said" grep -q "::error::.*gh run rerun 77 --failed" "$work/out"
run_with "$bad"
: >"$GH_RUN/jobs-down"
check "nor is one whose jobs cannot be listed" fails retry 1
run_with "$bad"
: >"$GH_RUN/rerun-down"
check "a start that was refused is asked for again" retry 1
check "  and taken" test -e "$GH_RUN/again"
run_with "$bad$bad"'Release\t2\tqueued\t\n'
: >"$GH_RUN/rerun-down"
check "but not one that was taken without a word" retry 1
check "  a second time" fails test -e "$GH_RUN/again"
run_with 'Release\t4\tcompleted\tfailure\n'
check "it ends at some time" retry 4
check "  with a word" grep -q "::warning::The release is not tried again" "$work/out"
check "  and no start" fails test -e "$GH_RUN/again"

# ---- the package repositories follow once ----
due() { PATH="$work/bin2:$PATH" sh "$here/packages-due.sh" "$@" 2>/dev/null; }
run_with "$bad"
check "asked for by name they are published" is "$(due workflow_dispatch)" due=true
check "after a first attempt too" is "$(due workflow_run 77 1)" due=true
check "neither has GitHub asked" fails test -s "$GH_RUN/log"
echo success >"$GH_RUN/jobs"
check "after a later attempt that asked for them by name they are not, a second time" is "$(due workflow_run 77 2)" due=false
: >"$GH_RUN/jobs"
check "where it asked for nothing, as a tag from before does, they are" is "$(due workflow_run 77 2)" due=true
echo failure >"$GH_RUN/jobs"
check "and where its asking failed" is "$(due workflow_run 77 2)" due=true
: >"$GH_RUN/jobs-down"
check "and where GitHub does not say" is "$(due workflow_run 77 2)" due=true
# The step it looks for is the one that asks, and it asks from the attempt on that is looked at.
flows=$root/.github/workflows
step=$(sed -n 's/.*select(\.name == "\(.*\)") .*/\1/p' "$here/packages-due.sh")
asks=$(sed -n "/^      - name: $step\$/,/^      - name:/p" "$flows/release.yml")
check "release.yml has the step it looks for" test -n "$step$asks"
check "which asks for packages.yml" sh -c 'case $1 in *"gh workflow run packages.yml"*) ;; *) exit 1 ;; esac' - "$asks"
check "from the second attempt on" grep -qF 'github.run_attempt > 1 }}' "$flows/release.yml"
check "and packages.yml begins with the question" grep -qF 'sh scripts/packages-due.sh' "$flows/packages.yml"
check "in a line where it puts out none that was asked for by name" \
  grep -qF "group: packages\${{ github.event.workflow_run.run_attempt > 1 && '-told' || '' }}" "$flows/packages.yml"

# ---- the Macs ----
check "from the second attempt on Apple silicon's package is built on an Intel Mac" \
  grep -qF "runs-on: \${{ matrix.rid == 'osx-arm64' && github.run_attempt > 1 && 'macos-15-intel' || matrix.os }}" "$flows/release.yml"
check "and every Mac's programs are looked at" grep -qF 'sh scripts/mac-arch.sh ${{ matrix.rid }} ' "$flows/release.yml"
mkdir "$work/mac"
printf '#!/bin/sh\ncat "$2"\n' >"$work/mac/lipo"
printf '#!/bin/sh\n[ ! -e "$2.unsigned" ]\n' >"$work/mac/codesign"
chmod +x "$work/mac/lipo" "$work/mac/codesign"
echo arm64 >"$work/mac/arm"; echo x86_64 >"$work/mac/intel"; echo arm64 >"$work/mac/bare"; : >"$work/mac/bare.unsigned"
arch() { PATH="$work/mac:$PATH" sh "$here/mac-arch.sh" "$@" >/dev/null 2>&1; }
check "a program for Apple silicon is one" arch osx-arm64 "$work/mac/arm"
check "an Intel one is not" fails arch osx-arm64 "$work/mac/arm" "$work/mac/intel"
check "nor one without a signature" fails arch osx-arm64 "$work/mac/bare"
check "an Intel one is Intel's" arch osx-x64 "$work/mac/intel"
check "and one that is not there is neither" fails arch osx-x64 "$work/mac/none"

# ---- the owner's release key ----
# A stand-in for gh that keeps the secret it is given; the key is made up here and goes with the folder.
mkdir "$work/owner"
cat >"$work/owner/gh" <<'GH'
#!/bin/sh
echo "$*" >>"$GH_OWNER/log"
[ "$1" = secret ] || exit 0
[ ! -e "$GH_OWNER/refuses" ] && cat >"$GH_OWNER/secret"
GH
chmod +x "$work/owner/gh"
export GH_OWNER="$work/owner"
make_key() { PATH="$work/owner:$PATH" sh "$here/make-release-key.sh" "$work/owner/key.pem" "$work/owner/keys.pem" >"$work/owner/said" 2>&1; }
: >"$work/owner/keys.pem"
: >"$GH_OWNER/refuses"
check "a release key GitHub does not take" fails make_key
check "  leaves the program's keys as they were" is "$(cat "$work/owner/keys.pem")" ""
rm -f "$GH_OWNER/refuses" "$work/owner/key.pem"
check "the owner's release key is made" make_key
check "  its private half is the secret of the release's environment" cmp -s "$work/owner/key.pem" "$work/owner/secret"
check "  by its name" grep -q "^secret set CODE_ARENA_RELEASE_SIGNING_KEY .*--env release" "$GH_OWNER/log"
check "  and a file for the owner alone" is "$(stat -c %a "$work/owner/key.pem" 2>/dev/null || stat -f %Lp "$work/owner/key.pem")" 600
check "  neither half is printed" fails grep -q "BEGIN" "$work/owner/said"
mkdir "$work/owner/dist"
echo "a list" >"$work/owner/dist/SHA256SUMS"
sign_with_it() {
  CODE_ARENA_RELEASE_SIGNING_KEY=$(cat "$work/owner/secret") sh "$here/release-keys.sh" sign "$work/owner/keys.pem" "$work/owner/dist" >/dev/null
}
check "  the release signs with the one half" sign_with_it
check "  and the other takes it" sh "$here/release-keys.sh" check "$work/owner/keys.pem" "$work/owner/dist"
cp "$work/owner/keys.pem" "$work/owner/was"
rm "$work/owner/key.pem"
check "a second one is not made over it" fails make_key
check "  and nothing is changed" cmp -s "$work/owner/was" "$work/owner/keys.pem"

# ---- the Android app's key and signature ----
# The key is made up here and goes with the folder. Android's build tools are stand-ins: an APK here is a zip with what
# aapt2 would say of it in "badging", and apksigner leaves the certificate's SHA-256 in "signer". What the real ones
# take is shown by android.yml.
app=$work/app
mkdir -p "$app/bin" "$app/repo/scripts" "$app/repo/keys" "$app/repo/android/app"
cp "$here/android-key.sh" "$here/android-sign.sh" "$app/repo/scripts/"
cp "$root/android/app/build.gradle" "$app/repo/android/app/"
cert=$app/repo/keys/android-cert.pem
: >"$cert"
cp "$work/owner/gh" "$app/bin/gh"
cat >"$app/bin/aapt2" <<'SH'
#!/bin/sh
[ "$1 $2" = "dump badging" ] && unzip -p "$3" badging
SH
cat >"$app/bin/zipalign" <<'SH'
#!/bin/sh
[ "$*" = "-c -P 16 4 $5" ] && ! unzip -Z1 "$5" | grep -qx crooked
SH
cat >"$app/bin/apksigner" <<'SH'
#!/bin/sh
set -eu
echo "$*" >>"$GH_OWNER/apksigner"
do=$1
shift
if [ "$do" = verify ]; then
  [ "$1" = --print-certs ]
  unzip -p "$2" signer | sed 's/^/Signer #1 certificate SHA-256 digest: /'
  exit
fi
for a in "$@"; do last=$a; done
while [ $# -gt 1 ]; do
  case $1 in --key) key=$2 ;; --cert) cert=$2 ;; --out) out=$2 ;; --v4-signing-enabled) [ "$2" = false ] ;; *) exit 9 ;; esac
  shift 2
done
openssl pkey -inform DER -in "$key" -noout
into=$(mktemp -d)
openssl x509 -in "$cert" -outform DER | openssl dgst -sha256 | sed 's/.*= *//' >"$into/signer"
[ -z "${ANOTHER_TOO:-}" ] || echo "$ANOTHER_TOO" >>"$into/signer"
cp "$last" "$out"
(cd "$into" && zip -qrD "$out" signer)
rm -rf "$into"
SH
chmod 755 "$app"/bin/*
export GH_OWNER="$app"
: >"$GH_OWNER/log"
app_key() { PATH="$app/bin:$PATH" sh "$app/repo/scripts/android-key.sh" "$app/key.pem" >"$app/said" 2>&1; }
: >"$GH_OWNER/refuses"
check "an app's key GitHub does not take" fails app_key
check "  leaves no certificate" is "$(cat "$cert")" ""
rm -f "$GH_OWNER/refuses"
# As after a run that was cut off between the key and the certificate: the file is there, the certificate is not.
check "a run after one that was cut off makes no second key over the first" fails app_key
check "  and says that nothing was signed with it, and how to go on" grep -q "no app was signed with that key.*Move the file away" "$app/said"
rm -f "$app/key.pem"
check "the app's key is made" app_key
check "  its private half is the secret of the release's environment, by its name" \
  grep -q "^secret set CODE_ARENA_ANDROID_KEY .*--env release" "$GH_OWNER/log"
check "  and a file for the owner alone" is "$(stat -c %a "$app/key.pem" 2>/dev/null || stat -f %Lp "$app/key.pem")" 600
check "  neither half is printed" fails grep -q "BEGIN" "$app/said"
secret_again() { openssl pkcs8 -topk8 -nocrypt -outform DER -in "$app/key.pem" | openssl base64 -A | cmp -s - "$app/secret"; }
check "  that file alone gives the secret again, as docs/releasing.md says" secret_again
lasts() { openssl x509 -in "$cert" -noout -checkend $((29 * 365 * 86400)) >/dev/null; }
check "  the certificate holds for 30 years" lasts
check "  and is public: no private key stands beside it" fails grep -q PRIVATE "$cert"
cp "$cert" "$app/was"
# As in another checkout, or with the certificate lost here: the key's file says that the key is made.
: >"$cert"
sets=$(grep -c '^secret set' "$GH_OWNER/log")
check "with the certificate gone from here and the key's file there, no other key is made" fails app_key
check "  it says that the key is made, and how its certificate comes back" grep -q "the key is made, and no other is" "$app/said"
check "  which that file gives as it was" sh -c 'sed -n "/BEGIN CERTIFICATE/,/END CERTIFICATE/p" "$1" | cmp -s - "$2"' - "$app/key.pem" "$app/was"
check "  and nothing was set at GitHub again" is "$(grep -c '^secret set' "$GH_OWNER/log")" "$sets"
cp "$app/was" "$cert"
rm "$app/key.pem"
check "a second key is never made over it" fails app_key
check "  and nothing is changed" cmp -s "$app/was" "$cert"

app_id=$(sed -n "s/^ *applicationId = '\(.*\)'/\1/p" "$root/android/app/build.gradle")
check "the app's id is said in one place" is "$(git -C "$root" grep -lF "$app_id" -- . ':!docs' ':!CHANGELOG.md')" android/app/build.gradle
# An APK of version $2 in the file $1, its id with $3 behind it, and with the files named after that.
apk() {
  apk_to=$1 apk_version=$2 apk_suffix=$3
  shift 3
  rm -rf "$app/in" "$apk_to"
  mkdir -p "$app/in/lib/arm64-v8a" "$app/in/assets/page"
  echo engine >"$app/in/lib/arm64-v8a/libca_phone_jni.so"
  echo page >"$app/in/assets/page/phone.html"
  [ -n "${NO_LICENCES:-}" ] || echo licences >"$app/in/assets/licences.txt"
  apk_code=$(printf '%s\n' "${apk_version%%-*}" | awk -F. '{ printf "%d%03d%03d", $1, $2, $3 }')
  printf "package: name='%s%s' versionCode='%s' versionName='%s' platformBuildVersionName='17'\n" \
    "$app_id" "$apk_suffix" "$apk_code" "$apk_version" >"$app/in/badging"
  for f in "$@"; do
    mkdir -p "$app/in/$(dirname "$f")"
    if [ "$f" = debuggable ]; then echo application-debuggable >>"$app/in/badging"; else echo more >"$app/in/$f"; fi
  done
  (cd "$app/in" && zip -qrD "$apk_to" .)
}
signs() {
  CODE_ARENA_ANDROID_KEY=$(cat "$app/${1:-secret}") ANDROID_BUILD_TOOLS="$app/bin" \
    sh "$app/repo/scripts/android-sign.sh" sign "$app/un.apk" 2.13.0 "$app/out.apk" >"$app/said" 2>&1
}
because() { grep -q "::error::android-sign: .*$1" "$app/said" || { sed 's/^/      /' "$app/said"; return 1; }; }
# No app comes of it, also none from before, and these words say why; $2: the secret's file.
refused() { fails signs "${2:-secret}" && [ ! -e "$app/out.apk" ] && because "$1"; }
apk "$app/un.apk" 2.13.0 ""
check "the app is signed with the owner's key" signs
check "  and is there" test -s "$app/out.apk"
check "  with no signature in a file of its own beside it" grep -q -- "--v4-signing-enabled false" "$app/apksigner"
check "  and no word of the key" fails grep -qF "$(cut -c 100-160 "$app/secret")" "$app/said" "$app/apksigner"
: >"$app/none"
echo "not a key" >"$app/spoilt"
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -outform DER 2>/dev/null | openssl base64 -A >"$app/other"
echo old >"$app/out.apk"
check "without the secret there is no app, also none from before" refused "CODE_ARENA_ANDROID_KEY is empty" none
check "nor with a secret that is no key" refused "not a private key openssl reads" spoilt
check "nor with another key than the certificate's" refused "not the key of the certificate" other
ANOTHER_TOO=00ff
export ANOTHER_TOO
check "nor when somebody else's signature is on it too" refused "the APK is signed by "
unset ANOTHER_TOO
apk "$app/un.apk" 2.13.0 .debug
check "a try-out build's id is refused" refused "the app's id is not $app_id"
apk "$app/un.apk" 2.13.0 "" debuggable
check "and so is a debug build under the app's own id" refused "a debug build"
apk "$app/un.apk" 2.12.9 ""
check "and another version's" refused "the app's version is not 2.13.0"
NO_LICENCES=1 apk "$app/un.apk" 2.13.0 ""
check "and one without the licences of what it is made of" refused "the licences of what the app is made of"
apk "$app/un.apk" 2.13.0 "" lib/x86_64/libca_phone_jni.so
check "and one with the emulator's library in it" refused "not the engine for arm64 alone"
apk "$app/un.apk" 2.13.0 "" crooked
check "and one that is not laid out for 16 KB" refused "pages of 16 KB"
apk "$app/un.apk" 2.13.0-rc1 ""
check "and a pre-release's, for the release itself" refused "the app's version is not 2.13.0"
pre_signs() {
  CODE_ARENA_ANDROID_KEY=$(cat "$app/secret") ANDROID_BUILD_TOOLS="$app/bin" \
    sh "$app/repo/scripts/android-sign.sh" sign "$app/un.apk" 2.13.0-rc1 "$app/out.apk" >"$app/said" 2>&1
}
check "a pre-release has its own app, with the number of the release it leads to" pre_signs
rm "$app/un.apk" "$app/out.apk"
check "and none at all, when its build failed" refused "is not there, or empty"
certifies() { sh "$app/repo/scripts/android-sign.sh" cert >"$app/said" 2>&1; }
check "the owner's certificate is one" certifies
: >"$cert"
no_cert() { fails certifies && because "$1"; }
check "with none in the version there is no app" no_cert "the app has no key yet"
openssl req -new -x509 -newkey rsa:2048 -nodes -keyout /dev/null -subj "/C=US/O=Android/CN=Android Debug" -out "$cert" 2>/dev/null
check "and a debug key's is none" no_cert "never given out with one"

# ---- what the workflows hold to ----
flows=$root/.github/workflows
# A job of a workflow, without its comments: from its name to the next one's.
job() { awk -v j="  $2:" '/^  [a-z]/ { inside = ($0 == j) } inside && !/^ *#/' "$flows/$1.yml"; }
# What of the jobs' lines on standard input fits, counted.
count() { grep -c -- "$1" || :; }
# The line of $1 in the job $2 of release.yml.
at() { job release "$2" | grep -n -- "$1" | head -n 1 | cut -d: -f1; }
check "the app's private key is in one workflow, once" is "$(cat "$flows"/*.yml | grep -v '^ *#' | count 'secrets.CODE_ARENA_ANDROID_KEY')" 1
check "  in the job that has the environment \"release\"" is \
  "$(job release release | count 'secrets.CODE_ARENA_ANDROID_KEY\|^    environment: release$')" 2
# A step of the job "release", by its name: from it to the next step.
step() { job release release | awk -v s="      - name: $1" '/^      - / { inside = ($0 == s) } inside'; }
check "  and there in the one step that signs, which no other step can read" is \
  "$(step "The Android app's signature" | count 'secrets.CODE_ARENA_ANDROID_KEY\|android-sign.sh sign ')" 2
check "a release is begun by a tag alone" is "$(sed -n '/^on:$/,/^$/p' "$flows/release.yml" | tr -d ' \n')" 'on:push:tags:["v*"]'
check "  and neither it nor the try-out runs for a pull request" is "$(grep -v '^ *#' "$flows/release.yml" "$flows/android.yml" | count 'pull_request')" 0
check "the job that builds the app has no key, no environment and only reads" is \
  "$(job release android | count 'secrets\.\|environment:\|: write')$(job release android | count 'contents: read')" 01
check "the release waits for the app's job" is "$(job release release | sed -n 's/^    needs: //p')" "[build, vsix, packages, android, msi]"
check "  signs before the checksums are made" [ "$(at 'android-sign.sh sign' release)" -lt "$(at 'name: Checksums' release)" ]
check "  from a folder that is not dist/" is "$(job release release | grep -A 1 'name: android-unsigned' | count 'path: ${{ runner.temp }}/android$')" 1
check "  into dist/, under its name" is "$(job release release | count 'unsigned.apk" "$version" "dist/$apk"$')" 1
# The patterns as the download takes them: without the quotes YAML takes off, and not as names of files here.
apart() {
  set -f
  for pattern in $(printf '%s\n' "$1" | sed -n 's/^ *pattern: //p' | tr -d "\"'"); do
    # shellcheck disable=SC2254 # a pattern, as the download takes it
    case android-unsigned in $pattern) set +f; return 1 ;; esac
  done
  set +f
}
check "  and no other download brings the unsigned one" apart "$(job release release)"
check "    (one that would is seen, in quotes too)" fails apart '          pattern: "*"'
# A download that names nothing takes every artifact of the run.
check "  nor one that names nothing" is \
  "$(job release release | count 'uses: actions/download-artifact')" "$(job release release | count '^          pattern: \|^          name: android-unsigned$')"
check "nothing of a try-out reaches a release" is "$(grep -v '^ *#' "$flows/release.yml" | count 'android-debug\|assembleDebug\|app-debug')" 0
check "  nor has the try-out a secret or leave to write" is "$(grep -v '^ *#' "$flows/android.yml" | count 'secrets\.\|: write\|environment:')" 0
check "the emulator is for the branch android alone, or by hand" is "$(job android emulator | sed -n 's/^    if: //p')" \
  "\${{ !cancelled() && needs.build.outputs.apk == 'success' && (github.ref == 'refs/heads/android' || github.event_name == 'workflow_dispatch') }}"
# The try of the release's signing is the step most likely to fail before a runner has shown it: the try-out APK is kept
# before it, and the emulator goes by that.
check "  the try-out APK is kept before the release's signing is tried" [ \
  "$(job android build | grep -n 'name: android-debug-apk' | cut -d: -f1)" -lt "$(job android build | grep -n 'android-sign.sh sign' | cut -d: -f1)" ]
check "  and the emulator runs when it was kept" is \
  "$(job android build | count '^      apk: ${{ steps.kept.outcome }}$\|^        id: kept$')" 2
# On main the next push may not touch the app: it must not end the run of one that does.
check "a push to main does not end the app's build of the push before it" is \
  "$(sed -n '/^concurrency:$/,/^$/p' "$flows/android.yml" | sed -n 's/^  group: //p')" "android-\${{ github.ref == 'refs/heads/main' && github.sha || github.ref }}"
check "  and gives the script the APK and the program" is "$(job android emulator | \
  count 'android-emulator.sh "$RUNNER_TEMP/code-arena-android-debug.apk" "$PWD/target/debug/code-arena"$')" 1
# What is first run for a tag there is no trying: it is what android.yml runs for each change.
check "the app's page is built for a release as it is tried" is "$(job release android | grep -o 'npx vite build.*')" "$(job android build | grep -o 'npx vite build.*')"
check "  and its engine by the same script" is "$(job release android | count 'phone-tree.sh && sh scripts/android-engine.sh arm64$')$(job android build | count 'scripts/android-engine.sh arm64')" 11
for name in applicationId versionName buildToolsVersion; do
  check "  $name is in build.gradle as android-sign.sh reads it" is \
    "$(sed -n "s/^ *$name = '\([^']*\)'.*/\1/p" "$root/android/app/build.gradle" | grep -c '^[a-z0-9.-]\{3,\}$')" 1
done
# A change to one of the app's own crates, or to a script of its build, is one android.yml builds for on main.
touched=$(sed -n "s/^ *'\(\^(android.*)\)' ||\$/\1/p" "$flows/android.yml")
builds_for() { printf '%s\n' "$1" | grep -qE "$touched"; }
own() {
  seen=" "
  todo="ca-phone-jni"
  while [ -n "$todo" ]; do
    c=${todo%% *}
    todo=${todo#"$c"}
    todo=${todo# }
    case $seen in *" $c "*) continue ;; esac
    seen="$seen$c "
    # Without its tests' own packages, which are not in the app.
    todo="$todo $(sed '/^\[.*dev-dependencies/,/^\[[^d]/d' "$root/crates/$c/Cargo.toml" | sed -n 's/^\(ca-[a-z-]*\)[. ].*/\1/p' | tr '\n' ' ')"
    todo=$(echo $todo)
  done
  echo $seen
}
app_crates=$(own)
check "the app's own crates are found" is "$(printf '%s\n' $app_crates | count '^ca-phone$\|^ca-net$\|^ca-core$')" 3
for f in $(printf 'crates/%s/src/lib.rs\n' $app_crates) android/app/build.gradle web/src/main.ts Cargo.lock \
  scripts/android-engine.sh scripts/android-sign.sh scripts/android-key.sh scripts/android-gradle.sh scripts/phone-tree.sh scripts/android-licences.py; do
  check "a change to $f builds the app" builds_for "$f"
done
for f in crates/ca-cli/src/main.rs crates/ca-agent/src/lib.rs docs/phone.md README.md scripts/install.sh keys/android-cert.pem; do
  check "a change to $f does not" fails builds_for "$f"
done
check "CI's tests on Windows and macOS are the whole workspace's, the app's engine with it" is \
  "$(job ci test | count 'name: osx-\|name: win-')$(job ci test | count 'run: cargo test --workspace ')$(count '^members = \["crates/\*"\]' <"$root/Cargo.toml")" 411

[ "$failed" -eq 0 ] || { printf '%s checks failed\n' "$failed" >&2; exit 1; }
echo "All checks passed."
