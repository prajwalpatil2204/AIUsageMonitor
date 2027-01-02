#!/usr/bin/env bash
# Installs TokenPulse from its .dmg the way a user would, starts it and checks
# that it opens its window and its menu bar icon. Run on a macOS runner.
#
# usage: tools/macos-smoke.sh <TokenPulse-*.dmg> <output dir>
#
# No Accessibility or Screen Recording permission is needed: the app logs when
# its dashboard window opens and when its menu bar icon is created.
# The app runs with a private HOME, so it never touches a real profile.
set -u

DMG="$(realpath "$1")"
OUT="$2"
mkdir -p "$OUT"
WORK="$(mktemp -d)"
export HOME="$WORK/home"
mkdir -p "$HOME"
RESULT="$OUT/macos-smoke.txt"
: >"$RESULT"

say() { echo "$*" | tee -a "$RESULT"; }
fail() { say "FAIL: $*"; finish 1; }
finish() {
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null
  cp "$WORK/app.log" "$OUT/app-stdout.log" 2>/dev/null
  cp "$DATA/startup.log" "$OUT/startup.log" 2>/dev/null
  cp "$DATA/logs/tokenpulse.log" "$OUT/tokenpulse.log" 2>/dev/null
  rm -rf "$WORK"
  exit "$1"
}

# 1. Install from the disk image.
MNT="$WORK/mnt"
mkdir -p "$MNT"
hdiutil attach -nobrowse -readonly -noverify -mountpoint "$MNT" "$DMG" >/dev/null || fail "the disk image does not open"
ditto "$MNT/TokenPulse.app" "$WORK/TokenPulse.app" || fail "the app could not be copied out of the disk image"
hdiutil detach "$MNT" -quiet >/dev/null 2>&1
APP="$WORK/TokenPulse.app"
# A downloaded app carries a quarantine flag; the user clears it to open the
# unsigned app. This reproduces that step.
xattr -dr com.apple.quarantine "$APP" 2>/dev/null
codesign --verify --deep --strict "$APP" 2>>"$RESULT" || fail "the app signature is broken"
say "installed: $(defaults read "$APP/Contents/Info" CFBundleShortVersionString 2>/dev/null) from the disk image"

# 2. Start it.
BIN="$APP/Contents/MacOS/TokenPulse"
DATA="$HOME/Library/Application Support/TokenPulse"
"$BIN" >"$WORK/app.log" 2>&1 &
APP_PID=$!

# What the app logs once its window and its menu bar icon are up. macOS hides
# other apps' windows from a script without Screen Recording permission, so the
# app's own log is the check; the screenshot is kept as evidence.
LOG_FILE="$DATA/logs/tokenpulse.log"
window=no; menubar=no; started=no
for i in $(seq 1 60); do
  kill -0 "$APP_PID" 2>/dev/null || break
  grep -q "starting" "$DATA/startup.log" 2>/dev/null && started=yes
  grep -q "dashboard window opened" "$LOG_FILE" 2>/dev/null && window=yes
  grep -q "menu bar icon shown" "$LOG_FILE" 2>/dev/null && menubar=yes
  [ "$window" = yes ] && [ "$menubar" = yes ] && break
  sleep 2
done
sleep 5

say "started (startup log): $started"
say "dashboard window opened (app log): $window"
say "menu bar icon shown (app log): $menubar"
screencapture -x "$OUT/screen.png" 2>/dev/null || say "(no screenshot)"

if ! kill -0 "$APP_PID" 2>/dev/null; then
  fail "the app exited"
fi
if grep -q "Unexpected error" "$DATA/startup.log" 2>/dev/null; then
  say "startup log reports an error:"; grep "Unexpected error" "$DATA/startup.log" | tee -a "$RESULT"
  fail "the app reported an error at start"
fi
[ "$started" = yes ] || fail "the app did not write its startup log"
[ "$window" = yes ] || fail "no TokenPulse window appeared"
[ "$menubar" = yes ] || fail "the menu bar icon did not appear"

# 3. Quit cleanly.
kill -TERM "$APP_PID" 2>/dev/null
for i in $(seq 1 15); do kill -0 "$APP_PID" 2>/dev/null || break; sleep 1; done
say "PASS (macOS $(sw_vers -productVersion), $(uname -m))"
finish 0
