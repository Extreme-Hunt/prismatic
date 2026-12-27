#!/usr/bin/env bash
# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/linux/flatpak-bundle.sh
# at 8afba81), itself adapted from WordCraft (https://github.com/storytold/wordcraft), used under
# MIT OR Apache-2.0; changed: Prismatic's identity, and the smoke run checks the package type.
#
# Repackage a Linux tar.gz from package.sh as a single-file Flatpak bundle next to it:
#
#   prismatic-<version>-linux-<arch>.flatpak
#
# Usage: packaging/linux/flatpak-bundle.sh <tar.gz>
#
# Environment: CARGO_TARGET_DIR.
#
# The tar.gz must be for this machine's architecture. Needs flatpak, flatpak-builder and
# librsvg2-common (for the icon check); the freedesktop runtime and SDK are installed for this user
# from Flathub. The bundle is then installed for this user and run.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_ID=com.extremehunt.prismatic
FLATHUB=https://dl.flathub.org/repo/flathub.flatpakrepo
[[ $# -eq 1 && "$1" == *.tar.gz && -f "$1" ]] || { echo "usage: flatpak-bundle.sh <tar.gz>" >&2; exit 2; }
OUT="${1%.tar.gz}.flatpak"

WORK="${CARGO_TARGET_DIR:-$HERE/../../target}/flatpak-bundle"
rm -rf "$WORK"
mkdir -p "$WORK/stage"
WORK="$(cd "$WORK" && pwd)"
tar -xzf "$1" -C "$WORK/stage" --strip-components=1
cp "$HERE/flatpak/$APP_ID.yml" "$WORK/$APP_ID.yml"

flatpak remote-add --user --if-not-exists flathub "$FLATHUB"
# --disable-rofiles-fuse: no FUSE in containers and CI runners.
flatpak-builder --user --install-deps-from=flathub --disable-rofiles-fuse --force-clean \
  --default-branch=stable --repo="$WORK/repo" --state-dir="$WORK/state" "$WORK/build" "$WORK/$APP_ID.yml"
# --runtime-repo lets `flatpak install` fetch the freedesktop runtime from Flathub if missing.
flatpak build-bundle --runtime-repo="$FLATHUB" "$WORK/repo" "$OUT" "$APP_ID" stable

flatpak install --user -y --noninteractive --reinstall "$OUT"
flatpak run "$APP_ID" --version | tee "$WORK/version.txt"
grep -q "^Prismatic .* (Flatpak)$" "$WORK/version.txt"
ls -lh "$OUT"
