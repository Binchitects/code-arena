#!/bin/sh
# What action.yml runs: installs one named release, then reviews a pull request or answers a prompt, with tools that
# only read. docs/ci.md says how it is used; scripts/action-test.sh tests it.
#
#   RUN_VERSION       the release (2.6.0); a word such as latest is refused
#   RUN_PR            the pull request to review, or
#   RUN_PROMPT        the prompt to answer
#   RUN_POST          true: the review is put up
#   RUN_MODEL         the model
#   RUN_REPOSITORY    this repository (OWNER/NAME)
#   RUN_FROM          the repository the request that started the workflow comes from
#   RUN_OF_REQUEST    that request's number: set when a request started the workflow
#   ARENA_URL, ARENA_API_KEY, GH_TOKEN    as the programs take them
#
# A request from a fork is passed over, with exit code 0: a run that holds a key does not read what a stranger wrote.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)

fail() {
  printf 'code-arena action: %s\n' "$*" >&2
  exit 1
}
pass_over() {
  printf 'code-arena action: %s Nothing was run.\n' "$*"
  exit 0
}

pr=${RUN_PR:-}
prompt=${RUN_PROMPT:-}
version=${RUN_VERSION:-}
version=${version#v}
case $version in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) fail "version must name one release, such as 2.6.0." ;;
esac
case $version in
  *[!0-9A-Za-z.+-]*) fail "version must name one release, such as 2.6.0." ;;
esac
case $pr in
  *[!0-9]*) fail "pr must be the number of a pull request." ;;
esac
if [ -n "$pr" ] && [ -n "$prompt" ]; then fail "give pr or prompt, not both."; fi
if [ -z "$pr" ] && [ -z "$prompt" ]; then fail "give pr (a pull request to review) or prompt."; fi

# A request whose repository is gone has no name here, and counts as a fork's.
if [ -n "${RUN_OF_REQUEST:-}" ] && [ "${RUN_FROM:-}" != "${RUN_REPOSITORY:-}" ]; then
  pass_over "This request comes from a fork."
fi
if [ -n "$pr" ]; then
  [ -n "${RUN_REPOSITORY:-}" ] || fail "the repository is not known."
  # Asked of GitHub too: a workflow that a comment or a person starts says nothing of where the request is from.
  from=$(gh api --method GET "repos/$RUN_REPOSITORY/pulls/$pr" --jq '.head.repo.full_name // ""') \
    || fail "pull request $pr could not be read."
  [ "$from" = "$RUN_REPOSITORY" ] || pass_over "Pull request $pr comes from a fork."
  # The program finds the request by the folder's remote: it has to be the repository that was just asked about, or
  # another one's request of the same number would be read.
  origin=$(git config --get remote.origin.url | tr '[:upper:]' '[:lower:]') || origin=
  origin=${origin%/}
  origin=${origin%.git}
  case $origin in
    *[/:]"$(printf '%s' "$RUN_REPOSITORY" | tr '[:upper:]' '[:lower:]')") ;;
    *) fail "this folder is no checkout of $RUN_REPOSITORY with the remote origin: actions/checkout makes one." ;;
  esac
fi

work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/code-arena-action.XXXXXX")
finish() {
  # On its own line, whatever the last one ended with; until then nothing printed is a command to the runner.
  [ -n "${quiet:-}" ] && printf '\n::%s::\n' "$quiet"
  rm -rf "$work"
  return 0
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

# The installer has no use for the keys.
(
  unset ARENA_API_KEY GH_TOKEN
  CODE_ARENA_VERSION=$version CODE_ARENA_INSTALL_DIR=$work/bin sh "$here/install.sh"
) >"$work/install.log" 2>&1 || {
  cat "$work/install.log" >&2
  fail "Code Arena $version could not be installed."
}

# Settings of its own, so that nothing kept on the machine is read or left there.
CODE_ARENA_HOME=$work/home
export CODE_ARENA_HOME
[ -n "${ARENA_URL:-}" ] || unset ARENA_URL
[ -n "${ARENA_API_KEY:-}" ] || unset ARENA_API_KEY

# A line of an answer that begins with :: would be a command to the runner: none is one until this word, which nobody
# can guess, is said again.
if [ -n "${GITHUB_ACTIONS:-}" ]; then
  quiet=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
  if [ "${#quiet}" -ne 32 ]; then
    quiet=
    fail "no random word could be made."
  fi
  printf '::stop-commands::%s\n' "$quiet"
fi

set --
[ -z "${RUN_MODEL:-}" ] || set -- --model "$RUN_MODEL"
code=0
if [ -n "$pr" ]; then
  [ "${RUN_POST:-}" != true ] || set -- "$@" --post
  # The remote is named: left out, a repository that is itself a fork would have the request of the one it came from
  # read, which nobody looked at above.
  "$work/bin/code-arena" review --pr "$pr" --remote origin "$@" </dev/null || code=$?
else
  # Nothing here asks the forge.
  unset GH_TOKEN
  # The prompt goes in by the standard input: it cannot be taken for an option there. The tools it may use are
  # named besides the mode, so that no rule or file of the repository gives it more.
  printf '%s\n' "$prompt" | "$work/bin/code-arena" -p - --mode plan \
    --only-tools read_file,list_dir,glob,grep --max-seconds 1200 "$@" || code=$?
fi
exit "$code"
