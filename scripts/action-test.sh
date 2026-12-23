#!/bin/sh
# Tests scripts/action-run.sh with a stand-in installer, code-arena and gh in a temporary folder. Nothing is downloaded
# and nothing is asked of a forge.
#
#   sh scripts/action-test.sh            (TEST_SH='busybox sh', say, runs action-run.sh with another shell)
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/code-arena-action-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

failed=0
check() {
  what=$1
  shift
  if "$@"; then
    printf 'ok    %s\n' "$what"
  else
    printf 'FAIL  %s\n' "$what"
    sed 's/^/      | /' "$work/out"
    failed=$((failed + 1))
  fi
}
has_text() { grep -qF -- "$2" "$1"; }
no_text() { ! grep -qF -- "$2" "$1"; }
ended() { [ "$code" -eq "$1" ]; }
not_run() { [ ! -e "$work/ran" ]; }
nothing_left() { [ -z "$(ls -A "$work/temp")" ]; }

mkdir -p "$work/scripts" "$work/on-path" "$work/temp"
cp "$here/action-run.sh" "$work/scripts/"
cat >"$work/scripts/install.sh" <<'END'
echo "version $CODE_ARENA_VERSION, key ${ARENA_API_KEY:-none}, token ${GH_TOKEN:-none}" >"$TEST_WORK/installed"
[ -z "${TEST_NO_INSTALL:-}" ] || { echo "no such release"; exit 1; }
mkdir -p "$CODE_ARENA_INSTALL_DIR"
cp "$TEST_WORK/code-arena" "$CODE_ARENA_INSTALL_DIR/code-arena"
END
cat >"$work/code-arena" <<'END'
#!/bin/sh
{ for a in "$@"; do printf '[%s]' "$a"; done; echo; echo "key ${ARENA_API_KEY:-none}, token ${GH_TOKEN:-none}"; echo "home $CODE_ARENA_HOME"; cat; } >"$TEST_WORK/ran"
printf '::error::not a command'
exit "${TEST_CODE:-0}"
END
cat >"$work/on-path/gh" <<'END'
#!/bin/sh
echo "$*" >>"$TEST_WORK/asked"
[ -z "${TEST_NO_PULL:-}" ] || exit 1
echo "$TEST_FROM"
END
chmod 755 "$work/code-arena" "$work/on-path/gh"

git init -q "$work/clone"
git -C "$work/clone" remote add origin https://forge.example/o/r

# run NAME=VALUE...: action-run.sh with these beside the usual; $code is its exit code, $work/out what it printed.
run() {
  rm -f "$work/ran" "$work/installed" "$work/asked"
  code=0
  (cd "$work/clone" && env -u GITHUB_ACTIONS PATH="$work/on-path:$PATH" TEST_WORK="$work" RUNNER_TEMP="$work/temp" TEST_FROM=o/r \
    RUN_VERSION=2.6.0 RUN_REPOSITORY=o/r ARENA_URL=https://arena.example ARENA_API_KEY=test-key GH_TOKEN=test-token \
    "$@" ${TEST_SH:-sh} "$work/scripts/action-run.sh" >"$work/out" 2>&1 </dev/null) || code=$?
}

run RUN_PR=7
check "a request is reviewed" has_text "$work/ran" "[review][--pr][7][--remote][origin]"
check "and is not written to unless that is asked" no_text "$work/ran" "--post"
check "the release is the one named" has_text "$work/installed" "version 2.6.0"
check "the installer is given no key" has_text "$work/installed" "key none, token none"
check "the program is given the key" has_text "$work/ran" "key test-key, token test-token"
check "its settings are a folder of the run's own" has_text "$work/ran" "home $work/temp/"
check "nothing is left behind" nothing_left

run RUN_PR=7 RUN_POST=true RUN_MODEL='a b' TEST_CODE=6
check "post and model are passed on" has_text "$work/ran" "[review][--pr][7][--remote][origin][--model][a b][--post]"
check "the exit code is the program's" ended 6

run RUN_PROMPT='--mode yolo $(touch hacked) "x"'
check "a prompt runs in plan mode with tools that read" has_text "$work/ran" \
  "[-p][-][--mode][plan][--only-tools][read_file,list_dir,glob,grep][--max-seconds][1200]"
check "and is given no token of the forge, which it has no use for" has_text "$work/ran" "key test-key, token none"
check "its words are no option and no command" has_text "$work/ran" '--mode yolo $(touch hacked) "x"'

run RUN_PR=7 RUN_OF_REQUEST=7 RUN_FROM=stranger/r
check "a request from a fork is passed over" not_run
check "without failing the workflow" ended 0
run RUN_PROMPT=x RUN_OF_REQUEST=7 RUN_FROM=stranger/r
check "a prompt on a fork's request too" not_run
run RUN_PROMPT=x RUN_OF_REQUEST=7 RUN_FROM=
check "a request whose repository is gone counts as a fork's" not_run
run RUN_PR=7 TEST_FROM=stranger/r
check "a fork's request is known also when a comment starts the workflow" not_run
check "and is said" has_text "$work/out" "comes from a fork"
run RUN_PR=7 TEST_NO_PULL=1
check "a request that cannot be read is not reviewed" not_run
check "and fails" ended 1

for u in https://forge.example/o/r.git git@forge.example:O/R.git ssh://git@forge.example/o/r/; do
  git -C "$work/clone" remote set-url origin "$u"
  run RUN_PR=7
  check "the checkout from $u is the repository's" ended 0
done
for u in https://forge.example/other/r https://forge.example/xo/r https://forge.example/o/r2; do
  git -C "$work/clone" remote set-url origin "$u"
  run RUN_PR=7
  check "a checkout of $u is another's, whose request 7 is not looked at" not_run
  check "and fails" ended 1
done
git -C "$work/clone" remote remove origin
run RUN_PR=7
check "a folder with no origin is not reviewed in" not_run
git -C "$work/clone" remote add origin https://forge.example/o/r

for v in latest '' 2 'v2.6.0;x' '1.2.3 --x'; do
  run RUN_PR=7 RUN_VERSION="$v"
  check "the version '$v' is refused" ended 1
  check "before anything is installed" [ ! -e "$work/installed" ]
done
run RUN_PR='7 --post'
check "a number that is none is refused" ended 1
run
check "neither a request nor a prompt is refused" ended 1
run RUN_PR=7 RUN_PROMPT=x
check "both are refused" ended 1
run RUN_PR=7 TEST_NO_INSTALL=1
check "a release that is not there fails, and says why" has_text "$work/out" "no such release"
check "and runs nothing" not_run

run RUN_PR=7 GITHUB_ACTIONS=true
word=$(sed -n 's/^::stop-commands:://p' "$work/out")
check "what it prints is no command to the runner" [ "${#word}" -eq 32 ]
check "until it has ended" [ "$(tail -n 1 "$work/out")" = "::$word::" ]

if [ "$failed" -ne 0 ]; then
  echo "$failed failed"
  exit 1
fi
echo "all passed"
