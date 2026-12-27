#!/usr/bin/env bash
# Adapted from ReasonCraft's release workflow (its wayland job), used under MIT OR Apache-2.0;
# changed: a script of its own, OpenGL instead of Vulkan.
#
# Start the app of a Linux tar.gz on a Wayland desktop without an X server: sway without a screen,
# with Mesa drawing in software. The window must be in sway's tree as a Wayland one, and the app
# must still run after 15 seconds.
#
# Usage: packaging/linux/run-on-wayland.sh <tar.gz> <folder for the screenshot and logs>
#
# Needs sway, grim, jq and Mesa's EGL and software drivers.
set -euo pipefail

out="$2"
mkdir -p "$out"
work="$(mktemp -d)"
sway_pid="" app_pid=""
cleanup() {
  [[ -z "$app_pid" ]] || kill "$app_pid" 2>/dev/null || true
  [[ -z "$sway_pid" ]] || kill "$sway_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
mkdir -m 700 "$work/run"
tar -xzf "$1" -C "$work" --strip-components=1
printf 'xwayland disable\noutput HEADLESS-1 resolution 1280x800\n' >"$work/sway.conf"

unset DISPLAY
export XDG_RUNTIME_DIR="$work/run" XDG_CONFIG_HOME="$work/config" LIBGL_ALWAYS_SOFTWARE=1
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
sway --config "$work/sway.conf" >"$out/sway.log" 2>&1 &
sway_pid=$!
for _ in $(seq 50); do
  [[ -S "$XDG_RUNTIME_DIR/wayland-1" ]] && break
  sleep 0.2
done
SWAYSOCK="$(find "$XDG_RUNTIME_DIR" -name 'sway-ipc.*.sock')"
export SWAYSOCK WAYLAND_DISPLAY=wayland-1

"$work/bin/prismatic" >"$out/app.log" 2>&1 &
app_pid=$!
sleep 15
status=0
if ! kill -0 "$app_pid" 2>/dev/null; then
  echo "::error::Prismatic closed within 15 seconds on Wayland"
  status=1
fi
swaymsg -t get_tree >"$out/tree.json"
if ! jq -e '[.. | objects | select(.app_id? == "com.extremehunt.prismatic" and .shell? == "xdg_shell")] | length == 1' "$out/tree.json"; then
  echo "::error::sway lists no Prismatic Wayland window"
  status=1
fi
grim "$out/screenshot.png" || status=1
cat "$out/app.log"
exit "$status"
