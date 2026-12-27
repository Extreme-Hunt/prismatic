#!/usr/bin/env bash
# Checks publish-release.sh against a stand-in for gh, which prints $RELEASES
# as the list and records every other call.
set -euo pipefail

publish=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/publish-release.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat >"$work/gh" <<'GH'
#!/usr/bin/env bash
if [[ "$1 $2" == "release list" ]]; then
  [[ "$RELEASES" != error ]] || exit 1
  printf '%s' "$RELEASES"
else
  echo "$*" >>"$CALLS"
  [[ "$2" != "${FAIL:-}" ]]
fi
GH
chmod +x "$work/gh"
export PATH="$work:$PATH" CALLS="$work/calls" RELEASES FAIL

expect() { # <what> <tag> <expected calls, or nothing for a refusal>
  : >"$CALLS"
  "$publish" "$2" notes.md a.msi latest.json >"$work/out" 2>&1 || true
  if [[ "$(cat "$CALLS")" != "$3" ]]; then
    cat "$work/out"
    printf '::error::publish-release.sh, %s: expected\n%s\nbut it called\n%s\n' "$1" "$3" "$(cat "$CALLS")"
    exit 1
  fi
  echo "ok: $1"
}
create() { echo "release create $1 --draft --verify-tag --title Prismatic $1 --notes-file notes.md ${2:-}a.msi latest.json"; }
edit() { echo "release edit $1 --draft=false --latest=$2"; }

RELEASES="" expect "the first release" v2.0.0 "$(create v2.0.0; edit v2.0.0 true)"
RELEASES=$'v2.0.9 false false\nv3.0.0-rc.1 false true\nv4.0.0 true false' \
  expect "a newer release" v2.0.10 "$(create v2.0.10; edit v2.0.10 true)"
RELEASES="v2.1.0 false false" expect "a fix of an older version" v2.0.1 "$(create v2.0.1; edit v2.0.1 false)"
RELEASES="" expect "a pre-release" v2.1.0-rc.1 "$(create v2.1.0-rc.1 "--prerelease "; edit v2.1.0-rc.1 false)"
RELEASES="v2.0.0 true false" expect "a draft of a failed run" v2.0.0 \
  "$(echo "release delete v2.0.0 --yes"; create v2.0.0; edit v2.0.0 true)"
RELEASES="v2.0.0 false false" expect "a public release" v2.0.0 ""
RELEASES=error expect "no answer from GitHub" v2.0.0 ""
RELEASES="" FAIL=create expect "a failed upload" v2.0.0 "$(create v2.0.0)"
