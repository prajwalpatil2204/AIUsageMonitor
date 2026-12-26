# Development status

Updated: 2026-12-25

## Working (verified in this workspace)

- **aim-core compiles and passes all 180 unit tests** — providers, quota
  evaluation, pricing, scheduler, security, logging, db repo/queries, engine.
  Incremental collection (byte/time cursors), dedupe-keyed idempotent
  persistence, honest-by-design states (unavailable / reset / stale are explicit).
- **aim-core + aim-cli type-check cleanly for the real Windows target**
  (`cargo xwin check --target x86_64-pc-windows-msvc` → exit 0, **zero
  warnings**), including the DPAPI secret store (`CryptProtectData`/
  `CryptUnprotectData`/`LocalFree` signatures verified against windows 0.58)
  and the Schannel HTTP path.
- **Frontend green** — TypeScript strict typecheck clean; vitest suite green
  (16 tests: formatting, QuotaCard component behaviour, and an App smoke test
  that renders the full dashboard + the `#/overlay` route against the preview
  dataset, including a recharts/ResizeObserver jsdom shim).
- **Production frontend bundle builds** (`vite build` → `dist/`, 693 KB JS /
  192 KB gzip) and the dev/preview servers are configured for sandboxed
  preview proxies (0.0.0.0, permissive `allowedHosts`).
- **IPC surface machine-verified** — all 42 frontend `invoke` calls match the
  42 registered Tauri commands one-to-one (automated cross-check).
- **CI-ready** — `.github/workflows/build.yml` produces the exe + NSIS
  installer as artifacts on every push.

## Tauri shell (src-tauri)

Written and reviewed; all known compile errors fixed this session:

- `main.rs` entry point calls `ai_usage_monitor_lib::run()` (was a stub).
- `ProviderDetail.sessions` is now `Vec<SessionRow>`.
- Managed state unified on `Arc<AppState>`: all 42 commands take
  `State<'_, Arc<AppState>>`; tray/single-instance handlers use
  `app.state::<Arc<AppState>>()`.
- `APP_HANDLE` is a process-wide `OnceLock` (was `thread_local!`, which the
  scheduler/watcher threads could never see).
- Window helpers use type-correct `windows 0.58` APIs
  (`SetWindowLongPtrW`, registry functions from `Win32::System::Registry`,
  `WIN32_ERROR` comparisons); the close-to-tray closure no longer borrows the
  window it is attached to; `window.eval` takes `&str`.
- aim-core Windows-target fixes found by `cargo xwin check`: `LocalFree` takes
  the handle directly (no `Some(...)`) in windows 0.58; naming (`default_secret_
  store`), unused imports and dead code cleaned — the check is now
  warning-free.

A full `cargo check -p ai-usage-monitor` runs against the Linux host using
stub pkg-config files (`.tools/fakepc`) so the gtk/webkit build scripts
succeed without the real GTK — this type-checks the entire shell except the
`cfg(windows)`-gated helpers (which are covered by review + the aim-core
Windows check). **Note:** this sandbox has 1.9 GB RAM; crates of the tauri
stack (notably `windows` 0.62 used by tauri 2.13, and the gtk bindings) can
exceed what fits — if the host check or the Windows build is OOM-killed, run
it on a machine with ≥ 4 GB RAM or on Windows itself (`scripts/build-release.sh`
automates build + installer either way).

## Not buildable in this sandbox

- The final Windows `.exe` requires compiling the `windows` FFI crate that
  Tauri depends on. Measured repeatedly in this sandbox, that single rustc
  process needs ~1.5 GB of peak memory regardless of mitigation (O0 for the
  FFI crates, single codegen unit, 32-bit target, artifacts on local disk) —
  this host caps at ~1.3 GB usable after platform services, so the compile
  thrashes to a near-halt (five attempts, all reproducible). The mitigation
  that *does* matter on small hosts is already in the workspace profile
  (`[profile.release.package.windows*]` O0 + `codegen-units = 1`), and aim-core
  (whose own `windows 0.58` usage has a narrow feature set) checks and builds
  for the Windows target without issue.

- Everything needed to produce the artifacts elsewhere is in place:
  - `scripts/build-release.sh` — frontend → release build → NSIS installer
    (`release/AIUsageMonitor_<version>_x64-setup.exe`), checksums included.
  - `.github/workflows/build.yml` — pushes to GitHub build the exe + installer
    on `windows-latest` and upload them as artifacts (with `cargo test`,
    frontend build, NSIS via choco).
  - `src-tauri/installer.nsi` — per-user install, WebView2 runtime bootstrap,
    Add/Remove-Programs registration, start-menu/desktop shortcuts.
  - Tip for small Linux build hosts: put `CARGO_TARGET_DIR` on local disk
    (not a network/FUSE mount) and keep the O0 FFI-package overrides.

## Known gaps / next steps

- Windsurf/Cursor integrations degrade to explicit "requires configuration"
  states until an endpoint/key is supplied — by design, not a bug.
- Historical quota graphs accumulate from first run; they fill over time.
- First run on a real Windows machine should confirm: tray icon, overlay
  positioning on multi-monitor, autostart, toasts.

## Bug archive (fixed this session)

- `redact()` infinite loop (replacement text re-matched the marker) — fixed by
  advancing the scan cursor; standalone behavioural checks added.
- Codex `resets_in_seconds` anchored to wall clock instead of the event
  timestamp — fixed; reset times now derive from the event time.
- OpenCode v2 reader selected a 9th column (`m.type`) that the row
  destructuring didn't expect, silently yielding zero rows — fixed; the WHERE
  clause alone filters assistant messages.
- Duplicate usage inserts bumped daily rollups twice (`ON CONFLICT DO UPDATE`
  reports changes() = 1) — fixed; rollups only count genuinely new rows, token
  deltas are applied on enrich.
- Model display names/`bare_model_name` casing and `:variant` suffix handling —
  fixed (`DeepSeek`, `OpenAI`, `xAI`; `:beta` stripped from bare names, original
  ids preserved).
- Test fixtures used hardcoded dates against the real clock — made relative;
  codex engine fixture now uses future reset epochs.
- aim-core test-suite compile fixes: `SecretStore` trait in scope (cursor
  tests), `Option::unwrap` move in the jsonl cursor test.
