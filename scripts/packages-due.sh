#!/bin/sh
# Whether a run of .github/workflows/packages.yml has work to do. It is started in two ways: by GitHub as a Release run
# ends well, and by name, by a person or by that run's own last job (release.yml, "after"). GitHub may or may not tell of
# the end of an attempt that a workflow started, so a later attempt asks by name; where GitHub tells of it too, this
# run would do the same once more, and does nothing.
#
#   scripts/packages-due.sh EVENT [RUN ATTEMPT]
#
# EVENT: workflow_dispatch or workflow_run; RUN and ATTEMPT: the Release run that ended. Prints "due=true" or
# "due=false", a line for $GITHUB_OUTPUT. It needs gh and GH_REPO.
set -eu

[ $# -eq 1 ] || [ $# -eq 3 ] || { echo "usage: packages-due.sh EVENT [RUN ATTEMPT]" >&2; exit 2; }
due() { echo "due=$1"; exit 0; }
[ "$1" = workflow_run ] && [ $# -eq 3 ] || due true
# The first attempt asks for nothing by name.
[ "$3" != 1 ] || due true
# What the step of release.yml that asks by name came to. A tag from before that step has none, and one that failed
# asked for nothing: the work is this run's. So it is where GitHub does not say: twice is better than never.
asked=$(gh api --paginate "repos/$GH_REPO/actions/runs/$2/attempts/$3/jobs?per_page=100" \
  -q '.jobs[].steps[]? | select(.name == "The package repositories") | .conclusion') || {
  echo "packages-due: GitHub does not say whether they were asked for: they are published now." >&2
  due true
}
case $asked in
  *success*)
    echo "packages-due: attempt $3 of the Release run asked for them by name: that run publishes them." >&2
    due false
    ;;
esac
due true
