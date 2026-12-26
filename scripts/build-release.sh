#!/usr/bin/env bash
# Full Windows release pipeline: build + NSIS installer.
#
# Runs on a Windows machine (MSVC toolchain) or a Linux host with the
# cargo-xwin cross-toolchain configured (see docs/BUILDING.md).
#
# Usage:
#   ./scripts/build-release.sh [version]
#
# Outputs into ./release/:
#   target/x86_64-pc-windows-msvc/release/ai-usage-monitor.exe
#   release/AIUsageMonitor_<version>_x64-setup.exe

set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:-1.0.0}"
TARGET="x86_64-pc-windows-msvc"
EXE="target/${TARGET}/release/ai-usage-monitor.exe"

echo "== 1/5 frontend =="
npm run build:fast

echo "== 2/5 Rust release build (${TARGET}) =="
if command -v cargo >/dev/null 2>&1 && cargo xwin --version >/dev/null 2>&1; then
    cargo xwin build --release -p ai-usage-monitor --target "${TARGET}"
else
    cargo build --release -p ai-usage-monitor
fi

echo "== 3/5 smoke checks =="
test -f "${EXE}" || { echo "missing ${EXE}" >&2; exit 1; }
ls -la "${EXE}"

echo "== 4/5 installer =="
mkdir -p release
if command -v makensis >/dev/null 2>&1; then
    makensis -V4 -DVERSION="${VERSION}" -DEXE_PATH="${EXE}" src-tauri/installer.nsi
else
    echo "makensis not found — skipping installer (exe still built)" >&2
fi

echo "== 5/5 checksums =="
shasum -a 256 "${EXE}" release/AIUsageMonitor_${VERSION}_x64-setup.exe 2>/dev/null || true
echo "Done."
