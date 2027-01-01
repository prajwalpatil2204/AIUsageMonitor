#!/usr/bin/env bash
# Starts the TokenPulse desktop app on a virtual display and checks that it
# opens its window, registers a tray icon and keeps running.
#
# usage: tools/linux-smoke.sh <tokenpulse binary> <x11|wayland>
#
# x11:     runs under Xvfb; the window is found by its title.
# wayland: runs under a headless weston compositor; the window is found in
#          weston's scene graph.
# Both use a private session bus, so the tray check sees only this app.
set -u

BIN="$(realpath "$1")"
MODE="$2"
HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
export XDG_DATA_HOME="$WORK/data" XDG_CONFIG_HOME="$WORK/config" HOME="$WORK/home"
export XDG_RUNTIME_DIR="$WORK/run"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
LOG="$WORK/app.log"
TRAY="$WORK/tray.json"

fail() { echo "FAIL: $*"; echo "----- app log -----"; cat "$LOG" 2>/dev/null; exit 1; }

cleanup() {
  [ -n "${APP:-}" ] && kill "$APP" 2>/dev/null
  [ -n "${SERVER:-}" ] && kill "$SERVER" 2>/dev/null
  [ -n "${XSERVER:-}" ] && kill "$XSERVER" 2>/dev/null
  [ -n "${WATCHER:-}" ] && kill "$WATCHER" 2>/dev/null
}
trap cleanup EXIT

if [ "$MODE" = x11 ]; then
  Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
  SERVER=$!
  export DISPLAY=:99
  unset WAYLAND_DISPLAY
  sleep 2
elif [ "$MODE" = wayland ]; then
  # The compositor runs in a window of its own virtual X display, because its
  # headless backend has no input seat, and the app needs one.
  Xvfb :98 -screen 0 1280x800x24 >/dev/null 2>&1 &
  XSERVER=$!
  sleep 2
  export WAYLAND_DISPLAY=tp-wayland-0
  DISPLAY=:98 weston --backend=x11-backend.so --renderer=pixman --width=1024 --height=700 \
    --socket="$WAYLAND_DISPLAY" --idle-time=0 --no-config --debug >"$WORK/weston.log" 2>&1 &
  SERVER=$!
  for i in $(seq 1 30); do [ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ] && break; sleep 1; done
  [ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ] || { cat "$WORK/weston.log"; fail "the Wayland compositor did not start"; }
  unset DISPLAY
else
  fail "unknown mode $MODE"
fi

# Everything below runs on one private session bus.
export HERE BIN MODE WORK LOG TRAY
dbus-run-session -- bash -c '
  set -u
  python3 "$HERE/tray-watcher.py" "$TRAY" &
  WATCHER=$!
  sleep 2
  "$BIN" >"$LOG" 2>&1 &
  APP=$!
  echo "$APP" > "$WORK/app.pid"

  window=no; tray=no
  for i in $(seq 1 60); do
    if [ "$MODE" = x11 ] && xdotool search --name "^TokenPulse$" >/dev/null 2>&1; then window=yes; fi
    if [ "$MODE" = wayland ] && weston-debug scene-graph 2>/dev/null | grep -qi "tokenpulse"; then window=yes; fi
    if [ -s "$TRAY" ] && jq -e ".items | length > 0" "$TRAY" >/dev/null 2>&1; then tray=yes; fi
    if [ "$window" = yes ] && [ "$tray" = yes ]; then break; fi
    kill -0 "$APP" 2>/dev/null || break
    sleep 1
  done
  sleep 5
  if ! kill -0 "$APP" 2>/dev/null; then echo "FAIL: the app exited"; exit 1; fi
  if grep -q "could not be opened" "$LOG"; then echo "FAIL: the dashboard could not be opened"; exit 1; fi
  echo "window: $window"
  echo "tray icon registered: $tray"
  if [ "$window" != yes ]; then echo "FAIL: no TokenPulse window appeared"; exit 1; fi
  if [ "$tray" != yes ]; then echo "FAIL: the tray icon did not register"; exit 1; fi
  kill "$APP"
  echo "PASS ($MODE)"
' || { cat "$LOG" 2>/dev/null; exit 1; }
