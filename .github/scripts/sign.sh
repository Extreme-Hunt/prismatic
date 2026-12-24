#!/usr/bin/env bash
# Signs each <file> for the in-app updater and writes <file>.sig, the base64 of
# a minisign signature, as every copy since 1.0.0 expects it.
#
# Usage: sign.sh <file>...
#
# Environment: UPDATER_SIGNING_KEY (the base64 of a minisign secret key) and
# UPDATER_SIGNING_KEY_PASSWORD (empty for none); PUBLIC_KEY, the matching public
# key file (default packaging/updater.pub).
#
# Runs nothing but the system's tools and one pinned minisign, and in the release
# in a job of its own: whatever runs next to the key could take it.
set -euo pipefail

public_key=${PUBLIC_KEY:-$(dirname "${BASH_SOURCE[0]}")/../../packaging/updater.pub}
[[ $# -gt 0 ]] || { echo "usage: sign.sh <file>..." >&2; exit 2; }
if [[ -z "${UPDATER_SIGNING_KEY:-}" ]]; then
  echo "::error::UPDATER_SIGNING_KEY is empty; releases are never published unsigned." >&2
  exit 1
fi

umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# minisign 2.0.1, checked against the SHA-256 of its GitHub release asset.
curl --proto '=https' -fsSL -o "$work/minisign.tar.gz" \
  https://github.com/jedisct1/minisign/releases/download/2.0.1/minisign-2.0.1-linux.tar.gz
echo "a6e6f0eb5affcd13b730fcd04acc0537c9260ef03eee0b510af2c35255c4273d  $work/minisign.tar.gz" | sha256sum -c -
tar -xzf "$work/minisign.tar.gz" -C "$work" --warning=no-unknown-keyword minisign-linux/x86_64/minisign
minisign="$work/minisign-linux/x86_64/minisign"

base64 -d <<<"$UPDATER_SIGNING_KEY" >"$work/key" 2>/dev/null \
  || { echo "::error::UPDATER_SIGNING_KEY is not base64 (expected the content of the .key file)." >&2; exit 1; }
base64 -d "$public_key" >"$work/key.pub"

for file in "$@"; do
  "$minisign" -S -s "$work/key" -x "$work/sig" -m "$file" \
    -c "signature from prismatic secret key" \
    -t "timestamp:$(date +%s)	file:$(basename "$file")" \
    <<<"${UPDATER_SIGNING_KEY_PASSWORD:-}" >"$work/log" 2>&1 \
    || { echo "::error::Signing failed: wrong UPDATER_SIGNING_KEY_PASSWORD?" >&2; exit 1; }
  # A key other than the one the app trusts would break updates for everyone.
  "$minisign" -V -q -p "$work/key.pub" -x "$work/sig" -m "$file" \
    || { echo "::error::The signature of $file does not fit $public_key: wrong UPDATER_SIGNING_KEY?" >&2; exit 1; }
  base64 -w0 "$work/sig" >"$file.sig"
  chmod 644 "$file.sig"
  echo "signed $file"
done
