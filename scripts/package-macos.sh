#!/usr/bin/env bash
# Builds TokenPulse.app and a .dmg from the release binary, for one Mac architecture.
#
# Usage: scripts/package-macos.sh <path to tokenpulse binary> <version> <arch label> <output dir>
#   arch label: arm64 or x64 (used in the file name)
#
# The app is NOT signed with an Apple Developer ID and is not notarized: there is
# no Apple Developer account. It gets an ad-hoc signature, which Apple silicon
# needs to run it at all. macOS blocks the first start; the user opens it with
# right-click > Open, or allows it in System Settings > Privacy & Security.
set -euo pipefail

BIN="$1"
VERSION="$2"
ARCH="$3"
OUT="$4"
HERE="$(cd "$(dirname "$0")/.." && pwd)"
ICON_SRC="$HERE/crates/aim-app/icons/icon-source-512.png"
NAME="TokenPulse"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

APP="$WORK/$NAME.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$NAME"
chmod 755 "$APP/Contents/MacOS/$NAME"

# App icon: an .icns made from the source PNG with the macOS tools.
ICONSET="$WORK/tokenpulse.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/$NAME.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>app.tokenpulse.TokenPulse</string>
  <key>CFBundleExecutable</key><string>$NAME</string>
  <key>CFBundleIconFile</key><string>$NAME</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Prajwal Patil</string>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP"
codesign --verify --verbose=2 "$APP"

mkdir -p "$OUT"
DMG="$OUT/$NAME-$VERSION-macos-$ARCH.dmg"
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -volname "$NAME $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
echo "$DMG"
