#!/usr/bin/env bash
# Builds the Linux packages of TokenPulse from a release binary, for the
# architecture of the machine it runs on (x86_64 or aarch64):
#   dist/tokenpulse_<version>_<deb-arch>.deb
#   dist/tokenpulse-<version>-1.<rpm-arch>.rpm
#   dist/TokenPulse-<version>-<machine>.AppImage
# usage: scripts/package-linux.sh <path to the tokenpulse binary> <version>
#
# Build the binary on the oldest Ubuntu that is still supported, so that it runs
# on newer systems as well. The packages rely on the graphics and font libraries
# of the desktop, which every GNOME and KDE system has.
set -euo pipefail

BIN="${1:?binary path}"
VERSION="${2:?version}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ICON_SRC="$ROOT/crates/aim-app/icons/128x128@2x.png"   # 256 px, square
OUT="$ROOT/dist"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"
MACHINE="$(uname -m)"                                    # x86_64 or aarch64

# ----- the files every package has, in a staging folder
STAGE="$WORK/stage"
install -Dm755 "$BIN" "$STAGE/usr/bin/tokenpulse"
install -Dm644 "$ICON_SRC" "$STAGE/usr/share/icons/hicolor/256x256/apps/tokenpulse.png"
install -Dm644 "$ROOT/LICENSE" "$STAGE/usr/share/licenses/tokenpulse/LICENSE"
mkdir -p "$STAGE/usr/share/applications"
cat > "$STAGE/usr/share/applications/tokenpulse.desktop" <<'DESK'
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

# ----- .deb
DEB_ARCH="$(dpkg --print-architecture)"
DEB_ROOT="$WORK/deb"
cp -a "$STAGE/." "$DEB_ROOT/"
mkdir -p "$DEB_ROOT/DEBIAN"
cat > "$DEB_ROOT/DEBIAN/control" <<CTRL
Package: tokenpulse
Version: $VERSION
Section: utils
Priority: optional
Architecture: $DEB_ARCH
Maintainer: Prajwal Patil <prajwalpatil852@gmail.com>
Depends: libc6, libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-xcb1, libxcb1, libvulkan1, libegl1
Homepage: https://github.com/prajwalpatil2204/TokenPulse
Description: AI usage and subscription limit monitor
 TokenPulse shows how much of your AI coding tools' usage and subscription
 limits you have used. It only reads the data these tools already keep on
 this computer.
CTRL
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$OUT/tokenpulse_${VERSION}_${DEB_ARCH}.deb" >/dev/null
echo "built $OUT/tokenpulse_${VERSION}_${DEB_ARCH}.deb"

# ----- .rpm (Fedora, openSUSE, and others that use RPM)
if command -v rpmbuild >/dev/null; then
  RPM_ARCH="$(rpm --eval '%{_arch}')"
  TOP="$WORK/rpmbuild"
  mkdir -p "$TOP"/{BUILD,RPMS,SOURCES,SPECS,SRPMS,BUILDROOT}
  cat > "$TOP/SPECS/tokenpulse.spec" <<SPEC
%global debug_package %{nil}
Name: tokenpulse
Version: $VERSION
Release: 1
Summary: AI usage and subscription limit monitor
License: MIT
URL: https://github.com/prajwalpatil2204/TokenPulse
%description
TokenPulse shows how much of your AI coding tools' usage and subscription
limits you have used. It only reads the data these tools already keep on
this computer.
%install
cp -a $STAGE/. %{buildroot}/
%files
/usr/bin/tokenpulse
/usr/share/applications/tokenpulse.desktop
/usr/share/icons/hicolor/256x256/apps/tokenpulse.png
%license /usr/share/licenses/tokenpulse/LICENSE
SPEC
  rpmbuild --quiet --define "_topdir $TOP" --buildroot "$TOP/BUILDROOT/tokenpulse" \
    -bb "$TOP/SPECS/tokenpulse.spec"
  cp "$TOP"/RPMS/*/*.rpm "$OUT/"
  echo "built $(ls "$OUT"/tokenpulse-*.rpm)"
else
  echo "rpmbuild not installed: no .rpm built" >&2
fi

# ----- AppImage
APPDIR="$WORK/TokenPulse.AppDir"
cp -a "$STAGE/." "$APPDIR/"
mv "$APPDIR/usr/share/applications/tokenpulse.desktop" "$APPDIR/tokenpulse.desktop"
install -Dm644 "$ICON_SRC" "$APPDIR/tokenpulse.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/tokenpulse" "$@"
RUN
chmod 755 "$APPDIR/AppRun"

TOOL="$WORK/appimagetool"
curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$MACHINE.AppImage"
chmod 755 "$TOOL"
ARCH="$MACHINE" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" \
  "$OUT/TokenPulse-${VERSION}-${MACHINE}.AppImage" >/dev/null
echo "built $OUT/TokenPulse-${VERSION}-${MACHINE}.AppImage"
