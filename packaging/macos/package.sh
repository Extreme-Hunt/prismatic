#!/usr/bin/env bash
# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/macos/package.sh
# at 8afba81), itself adapted from WordCraft (https://github.com/storytold/wordcraft), used under
# MIT OR Apache-2.0; changed: universal only, always signed ad hoc, the version from
# crates/prismatic, and the smoke run also starts the window and the Intel half.
#
# Build and package Prismatic for macOS 11 or later, Apple silicon and Intel in one app:
#
#   $DIST/prismatic-<version>-macos-universal.dmg   Prismatic.app, to drag to Applications
#
# Usage: packaging/macos/package.sh [--skip-build]
#
# Environment: DIST (default dist/release), CARGO_TARGET_DIR.
#
# The app is signed ad hoc: Apple silicon runs no unsigned code. There is no Developer ID and no
# notarization, so macOS asks each user to allow it once (README, "Download and install").
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

SKIP_BUILD=0
case "${1:-}" in
  "") ;;
  --skip-build) SKIP_BUILD=1 ;;
  *) echo "unknown argument: $1" >&2; exit 2 ;;
esac

# The version lives in one place: crates/prismatic/Cargo.toml.
VERSION="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' crates/prismatic/Cargo.toml | head -n1)"
[[ -n "$VERSION" ]] || { echo "error: no version in crates/prismatic/Cargo.toml" >&2; exit 1; }
DIST="${DIST:-$ROOT/dist/release}"
mkdir -p "$DIST"
DIST="$(cd "$DIST" && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
# As LSMinimumSystemVersion in Info.plist.in.
export MACOSX_DEPLOYMENT_TARGET=11.0
TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
WORK="$CARGO_TARGET_DIR/macos-package"
APP="$WORK/dmg/Prismatic.app"
DMG="$DIST/prismatic-$VERSION-macos-universal.dmg"

echo "==> Prismatic $VERSION for macOS (universal)"
if [[ "$SKIP_BUILD" = 0 ]]; then
  rustup target add "${TARGETS[@]}"
  cargo build --release --locked -p prismatic --target "${TARGETS[0]}" --target "${TARGETS[1]}"
fi

# ---- Prismatic.app ------------------------------------------------------------------------------
rm -rf "$WORK"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/Prismatic" \
  "$CARGO_TARGET_DIR/${TARGETS[0]}/release/prismatic" "$CARGO_TARGET_DIR/${TARGETS[1]}/release/prismatic"
lipo -info "$APP/Contents/MacOS/Prismatic"
cp packaging/icons/icon.icns "$APP/Contents/Resources/Prismatic.icns"
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"
cp crates/prismatic/assets/licenses/rust-crates.txt "$APP/Contents/Resources/THIRD-PARTY.txt"
sed "s/@VERSION@/${VERSION%%-*}/g" packaging/macos/Info.plist.in >"$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"
# codesign --strict refuses extended attributes, which a copied file can carry.
xattr -cr "$APP"
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"

# ---- DMG ----------------------------------------------------------------------------------------
# Verbs that attach a device now and then fail on CI runners with "Resource busy".
hdiutil_retry() {
  local try
  for try in 1 2 3 4 5; do
    hdiutil "$@" && return 0
    echo "hdiutil $1 failed (try $try of 5)" >&2
    sleep $((try * 5))
  done
  return 1
}
ln -s /Applications "$WORK/dmg/Applications"
hdiutil_retry create -srcfolder "$WORK/dmg" -volname Prismatic -fs HFS+ -format UDZO \
  -imagekey zlib-level=9 -ov "$DMG"

# ---- smoke run: a copy from the finished DMG, as users install it --------------------------------
MOUNT="$WORK/mount"
mkdir -p "$MOUNT" "$WORK/installed"
hdiutil_retry attach -readonly -nobrowse -noautoopen -mountpoint "$MOUNT" "$DMG" >/dev/null
ditto "$MOUNT/Prismatic.app" "$WORK/installed/Prismatic.app"
hdiutil_retry detach "$MOUNT" >/dev/null
codesign --verify --strict --deep "$WORK/installed/Prismatic.app"
EXE="$WORK/installed/Prismatic.app/Contents/MacOS/Prismatic"
for arch in arm64 x86_64; do
  # Without Rosetta an Apple silicon Mac can't run the Intel half, and no Intel Mac runs arm64.
  if ! arch "-$arch" /usr/bin/true 2>/dev/null; then
    echo "warning: this Mac can't run $arch programs; that half is not tried" >&2
    continue
  fi
  arch "-$arch" "$EXE" --version | tee "$WORK/version.txt"
  grep -qxF "Prismatic $VERSION (macOS app)" "$WORK/version.txt"
done
# The window: still there after 10 seconds.
"$EXE" >"$WORK/app.log" 2>&1 &
pid=$!
sleep 10
if ! kill "$pid" 2>/dev/null; then
  cat "$WORK/app.log" >&2
  echo "error: Prismatic closed within 10 seconds" >&2
  exit 1
fi
echo "==> done"
ls -lh "$DMG"
