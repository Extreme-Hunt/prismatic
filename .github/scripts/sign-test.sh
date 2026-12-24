#!/usr/bin/env bash
# Checks sign.sh with the throwaway key in xtask/tests/signing: the updater's own
# verifier accepts its signatures, and a wrong password or key is refused.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
sign=.github/scripts/sign.sh
test_key=xtask/tests/signing/test
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
file="$work/app 1.msi"
head -c 100000 /dev/urandom >"$file"

UPDATER_SIGNING_KEY=$(cat "$test_key.key")
export UPDATER_SIGNING_KEY
export UPDATER_SIGNING_KEY_PASSWORD="correct horse" PUBLIC_KEY="$test_key.pub"
"$sign" "$file"
cargo xtask verify "$file" "$file.sig" --public-key "$test_key.pub"

refused() { # <what> <expected message>
  rm -f "$file.sig"
  if "$sign" "$file" >"$work/out" 2>&1 || [[ -e "$file.sig" ]] || ! grep -q "$2" "$work/out"; then
    cat "$work/out"
    echo "::error::sign.sh did not refuse $1 as expected"
    exit 1
  fi
  echo "refused: $1"
}
UPDATER_SIGNING_KEY_PASSWORD=wrong refused "a wrong password" "Signing failed"
PUBLIC_KEY=packaging/updater.pub refused "another key than the app's" "does not fit"
UPDATER_SIGNING_KEY="" refused "a missing key" "is empty"
