#!/usr/bin/env bash
# Publishes the release of a tag with all its files at once: they go into a
# draft first, which nobody sees. Installed copies read
# releases/latest/download/latest.json, so a release that is public before its
# files would break their update checks.
#
# Usage: publish-release.sh <tag> <notes file> <file>...
#
# Environment: GH_TOKEN, allowed to write the repository's contents.
#
# A draft left by a run that failed is replaced. A public release is never
# changed: people and installed copies may be downloading it.
set -euo pipefail

[[ $# -ge 3 ]] || { echo "usage: publish-release.sh <tag> <notes file> <file>..." >&2; exit 2; }
tag=$1 notes=$2
shift 2

# In a variable first, so that a failing gh ends the script.
releases=$(gh release list --limit 1000 --json tagName,isDraft,isPrerelease \
  --jq '.[] | [.tagName, .isDraft, .isPrerelease] | join(" ")')
newest=$tag
while read -r other draft prerelease; do
  if [[ "$other" == "$tag" ]]; then
    if [[ "$draft" != true ]]; then
      echo "::error::$tag is already published. Release a new version instead." >&2
      exit 1
    fi
    gh release delete "$tag" --yes
  elif [[ "$draft $prerelease" == "false false" ]]; then
    newest=$(printf '%s\n' "$newest" "$other" | sort -V | tail -n1)
  fi
done <<<"$releases"

create=(--draft --verify-tag --title "Prismatic $tag" --notes-file "$notes")
latest=false
if [[ "$tag" == *-* ]]; then
  create+=(--prerelease)
elif [[ "$newest" == "$tag" ]]; then
  # Not for a fix of an older version: it would hide the newer one.
  latest=true
fi
gh release create "$tag" "${create[@]}" "$@"
gh release edit "$tag" --draft=false --latest="$latest"
echo "published $tag (latest: $latest)"
