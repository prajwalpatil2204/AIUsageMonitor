# Building

## Frontend

```bash
npm install
npm run typecheck   # tsc --noEmit
npm test            # vitest (format + component tests)
npm run build       # typecheck + vite build → dist/
npm run dev         # vite dev server on 127.0.0.1:1420 (preview data, no backend)
```

The dev server runs without the desktop shell: `services/ipc.ts` falls back to
`previewData.ts` when no Tauri `invoke` is available, so every page can be
developed in a browser.

## Rust core + CLI

```bash
cargo test -p aim-core
cargo run -p aim-cli -- collect      # one collection pass against real local data
cargo run -p aim-cli -- status
cargo run -p aim-cli -- doctor
```

The CLI is the fastest way to exercise adapters, migrations and queries without
the GUI. On non-Windows hosts the HTTP client is a stub (`UnsupportedPlatform`) —
API-key providers report a blocked/unavailable state instead of performing
network calls, so everything else still runs and tests.

## Desktop shell (Windows)

```powershell
cargo build -p ai-usage-monitor
cargo run -p ai-usage-monitor
```

Tauri needs `tauri.conf.json` (windows, bundle, CSP) and the icons in
`src-tauri/icons/` (regenerate with `python scripts/generate-icons.py`, pure
stdlib).

## Cross-compiling from Linux

The repo builds for `x86_64-pc-windows-msvc` from a Debian host using
`cargo-xwin` + LLVM tools (no MSVC install needed):

```bash
# one-time toolchain setup (user-space)
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
# clang-cl/lld-link/llvm-rc from Debian llvm packages extracted into ~/.tools/sysroot,
# with symlinks in ~/.local/bin; NSIS from the nsis packages with the wrapper script

# build + check
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
cargo xwin check  -p ai-usage-monitor --target x86_64-pc-windows-msvc
cargo xwin build --release -p ai-usage-monitor --target x86_64-pc-windows-msvc
```

Notes learned the hard way:

- `cargo-xwin` downloads the MSVC CRT + Windows SDK into `~/.cache/cargo-xwin`
  on first use (≈1 GB); `cargo xwin cache xwin` pre-warms it.
- NSIS from Debian requires `NSISDIR` to be set (the `~/.local/bin/makensis`
  wrapper handles this).
- `ureq` (TLS) is Windows-only in this repo: the Linux-host build has no TLS
  stack by design, which keeps the dev-host build free of `aws-lc-sys`.
- **Memory**: the `windows` FFI crate pulled in by Tauri needs ~1.5 GB of peak
  rustc memory even with `opt-level = 0` + `codegen-units = 1` (workspace
  profile overrides for `windows*`/`webview2-com*` already applied). Build
  hosts with less than ~2 GB free will stall; also keep `CARGO_TARGET_DIR` off
  network mounts (FUSE/cache pressure starves the compiler). The GitHub
  Actions workflow builds on `windows-latest` where none of this applies.

## Installer

The NSIS script `src-tauri/installer.nsi` produces
`release/AIUsageMonitor_<version>_x64-setup.exe`:

```bash
~/.local/bin/makensis -V4 src-tauri/installer.nsi
```

The installer bundles the built exe, WebView2 bootstrapper logic (uses the OS
runtime), the icons/BMPs for install UI, and registers the app in Add/Remove
Programs with per-user install scope.
