#!/usr/bin/env bash
# Builds the app and, when makensis is installed, its installer. Run it on
# Windows, for example in Git Bash.
#
# Outputs:
#   target/release/ai-usage-monitor.exe
#   release/AIUsageMonitor_<version>_x64-setup.exe

set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"

cargo test --workspace
cargo build --release -p ai-usage-monitor

if command -v makensis >/dev/null 2>&1; then
    mkdir -p release
    makensis -V4 -DVERSION="${VERSION}" crates/aim-app/installer.nsi
    sha256sum "release/AIUsageMonitor_${VERSION}_x64-setup.exe"
else
    echo "makensis not found: no installer built" >&2
fi
