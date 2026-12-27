#!/usr/bin/env bash
# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/linux/package.sh at da8fcf6),
# itself adapted from WordCraft (https://github.com/storytold/wordcraft), used under
# MIT OR Apache-2.0; changed: the version from crates/prismatic, a package-type file in every
# package but the AppImage (for the in-app updater), and no .zsync.
#
# Build and package Prismatic for Linux (<arch> is x86_64 or aarch64, the host's):
#
#   $DIST/prismatic-<version>-linux-<arch>.AppImage   any distro with glibc >= the build host's
#   $DIST/prismatic-<version>-linux-<arch>.deb        Debian, Ubuntu, Mint, Pop!_OS, ...
#   $DIST/prismatic-<version>-linux-<arch>.rpm        Fedora, openSUSE, RHEL, ...
#   $DIST/prismatic-<version>-linux-<arch>.tar.gz     plain FHS-style tree (bin/, share/)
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

case "$(uname -m)" in
  x86_64)
    ARCH=x86_64
    export NFPM_ARCH=amd64
    APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
    RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
    ;;
  aarch64 | arm64)
    ARCH=aarch64
    export NFPM_ARCH=arm64
    APPIMAGETOOL_SHA256=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
    RUNTIME_SHA256=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
    ;;
  *) echo "error: unsupported architecture $(uname -m)" >&2; exit 2 ;;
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
BASENAME="prismatic-$VERSION-linux-$ARCH"

command -v nfpm >/dev/null || { echo "error: nfpm not found (https://nfpm.goreleaser.com/install/)" >&2; exit 1; }

echo "==> Prismatic $VERSION for Linux $ARCH"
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

# Tells the updater which package this copy came from (crates/prismatic/src/install.rs).
package_type() {
  local dir="$1" type="$2"
  install -d "$dir/usr/share/prismatic"
  echo "$type" >"$dir/usr/share/prismatic/package-type"
  chmod 644 "$dir/usr/share/prismatic/package-type"
  fixed_times "$dir"
}

# ---- .deb / .rpm --------------------------------------------------------------------------------
for fmt in deb rpm; do
  STAGE="$WORK/$fmt"
  stage "$STAGE"
  package_type "$STAGE" "$fmt"
  sed "s|\${STAGE}|$STAGE|g" "$HERE/nfpm.yaml" >"$WORK/nfpm-$fmt.yaml"
  nfpm package -f "$WORK/nfpm-$fmt.yaml" -p "$fmt" -t "$DIST/$BASENAME.$fmt"
done
if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$STAGE/usr/share/applications/$APP_ID.desktop"
fi
if command -v appstreamcli >/dev/null; then
  appstreamcli validate --no-net --explain "$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
fi

# ---- .tar.gz ------------------------------------------------------------------------------------
stage "$WORK/tar"
package_type "$WORK/tar" tar.gz
mv "$WORK/tar/usr" "$WORK/tar/$BASENAME"
# Owned by root, sorted, with the commit's date and no date in the gzip header, so the same files
# give the same archive.
tar -C "$WORK/tar" --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
  -cf - "$BASENAME" | gzip -n >"$DIST/$BASENAME.tar.gz"

# ---- AppImage -----------------------------------------------------------------------------------
# The SHA-256 digests above are those of the GitHub release assets. appimagetool would
# otherwise embed type2-runtime's `continuous` build, unchecked.
APPIMAGETOOL_VERSION=1.9.1
RUNTIME_VERSION=20251108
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
TOOL="$CARGO_TARGET_DIR/appimagetool-$APPIMAGETOOL_VERSION-$ARCH.AppImage"
fetch_pinned "https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-$ARCH.AppImage" \
  "$APPIMAGETOOL_SHA256" "$TOOL"
RUNTIME="$CARGO_TARGET_DIR/appimage-runtime-$RUNTIME_VERSION-$ARCH"
fetch_pinned "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_VERSION/runtime-$ARCH" \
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
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream --runtime-file "$RUNTIME" \
  "$APPDIR" "$DIST/$BASENAME.AppImage"

# Smoke run.
APPIMAGE_EXTRACT_AND_RUN=1 "$DIST/$BASENAME.AppImage" --version | tee "$WORK/version.txt"
grep -qxF "Prismatic $VERSION (AppImage)" "$WORK/version.txt"
echo "==> done"
ls -lh "$DIST"
