#!/usr/bin/env bash
# Prints the release notes for a tag: its section of CHANGELOG.md (a heading
# such as "## [2.0.0]", "## 2.0.0 - date" or "## v2.0.0"), or a short default.
set -euo pipefail

tag=$1
version=${tag#v}
section=""
if [ -f CHANGELOG.md ]; then
  section=$(awk -v want="$version" '
    /^## / {
      if (found) exit
      heading = $2
      gsub(/[][]/, "", heading)
      sub(/^v/, "", heading)
      if (heading == want) { found = 1; next }
    }
    found { print }
  ' CHANGELOG.md)
fi

if [ -n "$(printf '%s' "$section" | tr -d '[:space:]')" ]; then
  printf '%s\n' "$section"
else
  cat <<NOTES
Prismatic $tag. Download the installer for your system below.

Installed copies update themselves: in 1.0.0, use "Check for updates".
NOTES
fi
