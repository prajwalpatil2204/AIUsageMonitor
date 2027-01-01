#!/usr/bin/env bash
# Builds the Linux packages of TokenPulse from a release binary:
#   dist/tokenpulse_<version>_amd64.deb
#   dist/TokenPulse-<version>-x86_64.AppImage
# usage: scripts/package-linux.sh <path to the tokenpulse binary> <version>
# The packages use the graphics and font libraries of the desktop, as every
# GNOME and KDE system has them; nothing of GTK or Qt is needed.
set -euo pipefail

BIN="${1:?binary path}"
VERSION="${2:?version}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ICON_SRC="$ROOT/crates/aim-app/icons/128x128@2x.png"   # 256 px, square
OUT="$ROOT/dist"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"

# ----- the desktop entry, shared by both packages
write_desktop() {
  mkdir -p "$(dirname "$1")"
  cat > "$1" <<DESK
[Desktop Entry]
Type=Application
Name=TokenPulse
GenericName=AI usage monitor
Comment=Monitor AI coding tool usage and subscription limits
Exec=tokenpulse %U
Icon=tokenpulse
Terminal=false
Categories=Development;Utility;
StartupWMClass=TokenPulse
DESK
}

# ----- .deb
DEB_ROOT="$WORK/deb"
install -Dm755 "$BIN" "$DEB_ROOT/usr/bin/tokenpulse"
write_desktop "$DEB_ROOT/usr/share/applications/tokenpulse.desktop"
install -Dm644 "$ICON_SRC" "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps/tokenpulse.png"
install -Dm644 "$ROOT/LICENSE" "$DEB_ROOT/usr/share/doc/tokenpulse/copyright"
mkdir -p "$DEB_ROOT/DEBIAN"
cat > "$DEB_ROOT/DEBIAN/control" <<CTRL
Package: tokenpulse
Version: $VERSION
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Prajwal Patil <prajwalpatil852@gmail.com>
Depends: libc6, libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-xcb1, libxcb1, libvulkan1, libegl1
Homepage: https://github.com/prajwalpatil2204/TokenPulse
Description: AI usage and subscription limit monitor
 TokenPulse shows how much of your AI coding tools' usage and subscription
 limits you have used. It only reads the data these tools already keep on
 this computer.
CTRL
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$OUT/tokenpulse_${VERSION}_amd64.deb" >/dev/null
echo "built $OUT/tokenpulse_${VERSION}_amd64.deb"

# ----- AppImage
APPDIR="$WORK/TokenPulse.AppDir"
install -Dm755 "$BIN" "$APPDIR/usr/bin/tokenpulse"
write_desktop "$APPDIR/tokenpulse.desktop"
install -Dm644 "$ICON_SRC" "$APPDIR/tokenpulse.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/tokenpulse" "$@"
RUN
chmod 755 "$APPDIR/AppRun"

TOOL="$WORK/appimagetool"
curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
chmod 755 "$TOOL"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" "$OUT/TokenPulse-${VERSION}-x86_64.AppImage" >/dev/null
echo "built $OUT/TokenPulse-${VERSION}-x86_64.AppImage"
