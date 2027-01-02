#!/usr/bin/env bash
# Installs TokenPulse from its .dmg the way a user would, starts it and checks
# that it opens its window and its menu bar icon. Run on a macOS runner.
#
# usage: tools/macos-smoke.sh <TokenPulse-*.dmg> <output dir>
#
# No Accessibility permission is needed. The window list of macOS gives each
# window's owner, layer and size: the dashboard is a normal window (layer 0),
# and the menu bar icon is a small window on the menu bar layer (25 or above).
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

# The window list, from the window server: owner, layer, size.
cat >"$WORK/windows.js" <<'JS'
ObjC.import('CoreGraphics');
const raw = $.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, $.kCGNullWindowID);
const out = [];
for (let i = 0; i < raw.count; i++) {
  const w = ObjC.deepUnwrap(raw.objectAtIndex(i));
  const owner = String(w.kCGWindowOwnerName || '');
  if (/tokenpulse/i.test(owner)) {
    out.push({ owner: owner, layer: w.kCGWindowLayer, w: Math.round(w.kCGWindowBounds.Width), h: Math.round(w.kCGWindowBounds.Height) });
  }
}
JSON.stringify(out);
JS

# Runs the window query; keeps its error output for the results file.
windows() { osascript -l JavaScript "$WORK/windows.js" 2>>"$OUT/jxa-errors.txt" || echo '[]'; }

window=no; menubar=no; started=no
for i in $(seq 1 90); do
  kill -0 "$APP_PID" 2>/dev/null || break
  grep -q "starting" "$DATA/startup.log" 2>/dev/null && started=yes
  W=$(windows)
  echo "$W" > "$OUT/windows.json"
  echo "$W" | python3 -c "import json,sys; sys.exit(0 if any(x['layer']==0 and x['w']>=300 and x['h']>=200 for x in json.load(sys.stdin)) else 1)" && window=yes
  echo "$W" | python3 -c "import json,sys; sys.exit(0 if any(x['layer']>=25 and x['h']<=40 for x in json.load(sys.stdin)) else 1)" && menubar=yes
  [ "$window" = yes ] && [ "$menubar" = yes ] && break
  sleep 2
done
sleep 5

say "started (log says so): $started"
say "dashboard window shown: $window"
say "menu bar icon shown: $menubar"
say "window list: $(windows)"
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
