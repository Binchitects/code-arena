#!/bin/sh
# The last step of .github/workflows/release.yml: the files of DIR put on the release of TAG, which stays a draft until
# all of a release's files are there (scripts/release-complete.sh) and is made public then.
#
#   scripts/release-publish.sh TAG DIR NOTES_FILE
#
# Ends with 1, naming what is missing, while the release is not whole: the run failed then, and is tried again
# (.github/workflows/release-retry.yml) or by hand. A release that is public and whole is left as it is. It needs gh.
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
[ $# -eq 3 ] || { echo "usage: release-publish.sh TAG DIR NOTES_FILE" >&2; exit 2; }
tag=$1
dir=$2
notes=$3
version=${tag#v}

names() { gh release view "$tag" --json assets -q '.assets[] | select(.state == "uploaded") | .name'; }

# "false false" for one that is public as an ordinary release. A pre-release was made public while it was not whole.
if stands=$(gh release view "$tag" --json isDraft,isPrerelease -q '"\(.isDraft) \(.isPrerelease)"' 2>&1); then
  case $stands in
    *"false false")
      # Asked apart: a list that cannot be had ends this here, rather than put everything on a public release again.
      have=$(names)
      if printf '%s\n' "$have" | sh "$here/release-complete.sh" "$version" - >/dev/null 2>&1; then
        echo "$tag is public with all its files: nothing is changed."
        exit 0
      fi
      ;;
  esac
else
  # Only where GitHub says that there is none: it takes a second draft of one tag without a word.
  case $stands in
    *"release not found"*) ;;
    *) echo "$stands" >&2; exit 1 ;;
  esac
  gh release create "$tag" --draft --title "Code Arena $version" --notes-file "$notes" --verify-tag
fi

# What was built goes up in any case: the owner can look at it, and nothing is lost with the run.
gh release upload "$tag" "$dir"/* --clobber

lacks=$(sh "$here/release-complete.sh" "$version" "$dir") || {
  printf '%s\n' "$lacks" | sed 's/^/::error::/'
  echo "$tag is not whole and was not made public."
  exit 1
}
have=$(names)
lacks=$(printf '%s\n' "$have" | sh "$here/release-complete.sh" "$version" -) || {
  printf '%s\n' "$lacks" | sed 's/^/::error::on GitHub: /'
  echo "$tag is not whole on GitHub and was not made public."
  exit 1
}

# One that was completed late must not become the latest over a newer one that is public by then. A list that cannot be
# had ends this here, the release still a draft: the next try makes it public.
public=$(gh release list --limit 1000 --exclude-drafts --exclude-pre-releases --json tagName -q '.[].tagName')
newest=$(printf '%s\n' "$public" "$tag" | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -n 1)
latest=false
[ "$newest" != "$tag" ] || latest=true
gh release edit "$tag" --draft=false --prerelease=false "--latest=$latest"
echo "$tag is public with all its files (latest: $latest)."
