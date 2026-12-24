#!/usr/bin/env bash
# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/linux/package.sh at da8fcf6),
# itself adapted from WordCraft (https://github.com/storytold/wordcraft), used under
# MIT OR Apache-2.0; changed: x86_64 only, the version from crates/prismatic, a package-type
# file in the deb and rpm (for the in-app updater), and no tar.gz or .zsync.
#
# Build and package Prismatic for Linux:
#
#   $DIST/prismatic-<version>-linux-x86_64.AppImage   any distro with glibc >= the build host's
#   $DIST/prismatic-<version>-linux-x86_64.deb        Debian, Ubuntu, Mint, Pop!_OS, ...
#   $DIST/prismatic-<version>-linux-x86_64.rpm        Fedora, openSUSE, RHEL, ...
#
# Usage: packaging/linux/package.sh [--skip-build]
#
# Environment: DIST (default dist/release), CARGO_TARGET_DIR.
#
# Needs: cargo; nfpm (https://nfpm.goreleaser.com); file and strip; appimagetool is downloaded into
# $CARGO_TARGET_DIR and checked against its SHA-256. Build on an old distro (CI: Ubuntu 22.04,
# glibc 2.35) so the binary runs on newer ones. Dates in the packages are SOURCE_DATE_EPOCH
# (default: the date of the checked-out commit).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HERE="$ROOT/packaging/linux"
APP_ID=com.extremehunt.prismatic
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
export VERSION
DIST="${DIST:-$ROOT/dist/release}"
mkdir -p "$DIST"
DIST="$(cd "$DIST" && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
mkdir -p "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR="$(cd "$CARGO_TARGET_DIR" && pwd)"
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
export SOURCE_DATE_EPOCH
BASENAME="prismatic-$VERSION-linux-x86_64"

command -v nfpm >/dev/null || { echo "error: nfpm not found (https://nfpm.goreleaser.com/install/)" >&2; exit 1; }

echo "==> Prismatic $VERSION for Linux x86_64"
if [[ "$SKIP_BUILD" = 0 ]]; then
  cargo build --release --locked -p prismatic
fi
WORK="$CARGO_TARGET_DIR/linux-package"
rm -rf "$WORK"

# ---- stage an FHS tree per package type ---------------------------------------------------------
fixed_times() { find "$1" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +; }

stage() {
  local dir="$1" size
  install -Dm755 "$CARGO_TARGET_DIR/release/prismatic" "$dir/usr/bin/prismatic"
  strip "$dir/usr/bin/prismatic"
  install -Dm644 "$HERE/$APP_ID.desktop" "$dir/usr/share/applications/$APP_ID.desktop"
  mkdir -p "$dir/usr/share/metainfo"
  sed -e "s/@VERSION@/$VERSION/g" -e "s/@DATE@/$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y-%m-%d)/g" \
    "$HERE/$APP_ID.metainfo.xml.in" >"$dir/usr/share/metainfo/$APP_ID.metainfo.xml"
  for size in 32x32=32x32 128x128=128x128 256x256=128x128@2x 512x512=icon; do
    install -Dm644 "packaging/icons/${size#*=}.png" \
      "$dir/usr/share/icons/hicolor/${size%%=*}/apps/$APP_ID.png"
  done
  install -Dm644 crates/prismatic/assets/logo.svg "$dir/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
  install -Dm644 LICENSE "$dir/usr/share/doc/prismatic/LICENSE"
  install -Dm644 crates/prismatic/assets/licenses/rust-crates.txt "$dir/usr/share/doc/prismatic/THIRD-PARTY.txt"
  # The packages take the files' modes and times over, so make them the same on every build.
  chmod -R u+rwX,go+rX,go-w "$dir"
  fixed_times "$dir"
}

# ---- .deb / .rpm --------------------------------------------------------------------------------
for fmt in deb rpm; do
  STAGE="$WORK/$fmt"
  stage "$STAGE"
  # Tells the updater which package this copy came from (crates/prismatic/src/install.rs).
  install -d "$STAGE/usr/share/prismatic"
  echo "$fmt" >"$STAGE/usr/share/prismatic/package-type"
  chmod 644 "$STAGE/usr/share/prismatic/package-type"
  fixed_times "$STAGE"
  sed "s|\${STAGE}|$STAGE|g" "$HERE/nfpm.yaml" >"$WORK/nfpm-$fmt.yaml"
  nfpm package -f "$WORK/nfpm-$fmt.yaml" -p "$fmt" -t "$DIST/$BASENAME.$fmt"
done
if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$STAGE/usr/share/applications/$APP_ID.desktop"
fi
if command -v appstreamcli >/dev/null; then
  appstreamcli validate --no-net --explain "$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
fi

# ---- AppImage -----------------------------------------------------------------------------------
# From the GitHub release assets' SHA-256 digests, as pinned in ReasonCraft. appimagetool would
# otherwise embed type2-runtime's `continuous` build, unchecked.
APPIMAGETOOL_VERSION=1.9.1
APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
RUNTIME_VERSION=20251108
RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
# Downloads $1 to $3 once and checks it against SHA-256 $2, the cached copy again on every run.
fetch_pinned() {
  local url="$1" expected_sha="$2" target="$3"
  if [[ ! -x "$target" ]]; then
    curl --proto '=https' -fsSL -o "$target.download" "$url"
    printf '%s  %s\n' "$expected_sha" "$target.download" | sha256sum -c -
    chmod 755 "$target.download"
    mv "$target.download" "$target"
  fi
  printf '%s  %s\n' "$expected_sha" "$target" | sha256sum -c -
}
TOOL="$CARGO_TARGET_DIR/appimagetool-$APPIMAGETOOL_VERSION-x86_64.AppImage"
fetch_pinned "https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-x86_64.AppImage" \
  "$APPIMAGETOOL_SHA256" "$TOOL"
RUNTIME="$CARGO_TARGET_DIR/appimage-runtime-$RUNTIME_VERSION-x86_64"
fetch_pinned "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_VERSION/runtime-x86_64" \
  "$RUNTIME_SHA256" "$RUNTIME"

APPDIR="$WORK/Prismatic.AppDir"
stage "$APPDIR"
ln -s usr/bin/prismatic "$APPDIR/AppRun"
cp "$HERE/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
cp packaging/icons/128x128@2x.png "$APPDIR/$APP_ID.png"
ln -s "$APP_ID.png" "$APPDIR/.DirIcon"
fixed_times "$APPDIR"
# Extract-and-run: works without FUSE (containers, CI). The output embeds the pinned static
# runtime, so users don't need libfuse2 either.
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream --runtime-file "$RUNTIME" \
  "$APPDIR" "$DIST/$BASENAME.AppImage"

# Smoke run.
APPIMAGE_EXTRACT_AND_RUN=1 "$DIST/$BASENAME.AppImage" --version | tee "$WORK/version.txt"
grep -qxF "Prismatic $VERSION (AppImage)" "$WORK/version.txt"
echo "==> done"
ls -lh "$DIST"
