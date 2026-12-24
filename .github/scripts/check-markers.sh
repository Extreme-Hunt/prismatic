#!/usr/bin/env bash
# Checks that the prismatic binary inside each installer in <dir> carries its
# install-type marker (`cargo xtask stamp`), so the updater picks the right
# download: MSI -> MSI, deb -> DEB, rpm -> RPM, AppImage -> APP, and the
# standalone exe stays UNK.
set -euo pipefail

dir=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
checked=0

expect() { # <name> <marker> <path to search>
  checked=$((checked + 1))
  if grep -rqaF "__PRISMATIC_BUNDLE_TYPE_$2" "$3"; then
    echo "ok: $1 has marker $2"
  else
    echo "::error::$1: the packaged binary lacks __PRISMATIC_BUNDLE_TYPE_$2"
    failed=1
  fi
}

for file in "$dir"/*; do
  name=$(basename "$file")
  out="$work/$name"
  mkdir -p "$out"
  case "$name" in
    *.sig | *.json) ;;
    *.msi)
      # The MSI holds a cabinet; unpack both layers.
      7z x -y -o"$out/msi" "$file" > /dev/null
      for inner in "$out"/msi/*; do
        7z x -y -o"$out/files" "$inner" > /dev/null 2>&1 || true
      done
      expect "$name" MSI "$out/files"
      ;;
    *-standalone.exe)
      expect "$name" UNK "$file"
      ;;
    *.deb)
      dpkg-deb -x "$file" "$out"
      expect "$name" DEB "$out/usr/bin/prismatic"
      ;;
    *.rpm)
      # Installed into an empty root (needs root), which also shows that rpm
      # accepts the package.
      rpm --root "$out" -i --nodeps --noscripts "$file"
      expect "$name" RPM "$out/usr/bin/prismatic"
      ;;
    *.AppImage)
      chmod +x "$file"
      (cd "$out" && "$file" --appimage-extract > /dev/null)
      expect "$name" APP "$out/squashfs-root/usr/bin/prismatic"
      ;;
    *) echo "skipped: $name" ;;
  esac
done

if [ "$checked" -eq 0 ]; then
  echo "::error::no installers found in $dir"
  exit 1
fi
exit "$failed"
