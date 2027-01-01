#!/usr/bin/env bash
# Checks what TokenPulse does on a desktop with no tray icon host (GNOME without
# the AppIndicator extension): the window closes, the app keeps running, and it
# tells the user so with a notification.
#
# usage: tools/linux-smoke-notray.sh <tokenpulse binary>
set -u

BIN="$(realpath "$1")"
HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
export XDG_DATA_HOME="$WORK/data" XDG_CONFIG_HOME="$WORK/config" HOME="$WORK/home"
export XDG_RUNTIME_DIR="$WORK/run"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
LOG="$WORK/app.log"
NOTES="$WORK/notifications.jsonl"
touch "$NOTES"

Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
XSERVER=$!
export DISPLAY=:99
unset WAYLAND_DISPLAY
sleep 2
trap 'kill $XSERVER 2>/dev/null' EXIT
export HERE BIN LOG NOTES WORK

# No tray watcher on purpose: only the notification server runs.
dbus-run-session -- bash -c '
  set -u
  python3 "$HERE/notification-watcher.py" "$NOTES" &
  NOTIFIER=$!
  sleep 2
  "$BIN" >"$LOG" 2>&1 &
  APP=$!

  shown=no
  for i in $(seq 1 60); do
    if xdotool search --name "^TokenPulse$" >/dev/null 2>&1; then shown=yes; break; fi
    kill -0 "$APP" 2>/dev/null || break
    sleep 1
  done
  [ "$shown" = yes ] || { cat "$LOG"; echo "FAIL: no TokenPulse window appeared"; exit 1; }
  sleep 3

  # The user closes the window.
  xdotool search --name "^TokenPulse$" | head -1 | xargs -I{} xdotool windowquit {}
  sleep 10

  echo "--- app log ---"; cat "$LOG"
  echo "--- notifications ---"; cat "$NOTES"
  if ! kill -0 "$APP" 2>/dev/null; then echo "FAIL: the app quit when its window closed"; exit 1; fi
  if ! grep -q "still running" "$NOTES"; then echo "FAIL: no notification told the user the app is still running"; exit 1; fi
  kill "$APP" "$NOTIFIER"
  echo "PASS (no tray host)"
' || exit 1
