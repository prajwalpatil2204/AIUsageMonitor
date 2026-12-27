# Changelog

All notable changes to AI Usage Monitor are documented here.

## [1.0.7] — 2026-12-27

### Fixed

- OpenCode usage is tracked again: messages from current OpenCode versions
  were ignored. Token counts are corrected, and requests OpenCode makes through
  Claude Code are counted once, under Claude Code.
- Codex sessions stored as compressed files (`.jsonl.zst`) are now read,
  including the plan and usage limits Codex records.
- Integrations show as active when used in the last 24 hours, along with the
  total number of tracked requests.
- The Claude Code status-line bridge snippet now writes the file the app
  actually reads.
- The overlay's title bar no longer gets cut off in compact mode, and saved
  overlay settings switch once to compact.
- The Show/Hide overlay button now matches the real state, and Diagnostics
  shows the correct version.

## [1.0.0] — 2026-12-25

### Added

- Rust core (`aim-core`): provider adapters for Claude Code, Codex CLI,
  OpenCode (v2/v1 DB + legacy storage), OpenRouter, OpenAI API, Cursor,
  Windsurf, GitHub Copilot and custom OpenAI-compatible endpoints.
- Incremental JSONL reading with byte cursors (partial-line safe, size-capped)
  and SQLite time cursors with dedupe-keyed idempotent persistence.
- Quota evaluation: provider-reported vs estimated vs unavailable states,
  freshness/staleness, reset detection with history, "tightest window"
  selection per provider.
- Daily rollups maintained transactionally (insert-only counting, delta
  application on row enrichment), rebuild command for imports/restores.
- Pricing table with API-equivalent cost estimation; unknown models flagged.
- Notifications: threshold/reset/disconnect/failure/stale rules with cooldowns
  and persisted history.
- Scheduler with interval clamping + exponential backoff, single-flight
  collection, file-watcher debouncing with provider→path mapping.
- DPAPI secret store (Windows) + redaction writer for rolling logs.
- Tauri 2 shell: main window, always-on-top non-activating overlay, tray,
  autostart, toasts, single-instance, close-to-tray, 40 typed IPC commands.
- React frontend: Dashboard, Providers, Models, OpenCode, Analytics, Sessions,
  Alerts, Settings pages + overlay route; theme support; preview-data mode for
  browser-only development; vitest suites for formatting and components.
- `aim-cli` for headless collection/status/doctor/exports during development.
- NSIS installer assets and pure-stdlib icon generator (PNG/ICO/BMP).

### Fixed

- `redact()` could loop forever when the marker immediately preceded the
  replacement (now advances the scan cursor; unit-tested).
- Codex reset windows derived from wall-clock time; now anchored to the
  event's own timestamp.
- OpenCode v2 reader returned zero messages due to a SELECT/destructuring
  column-count mismatch; rows are no longer silently dropped.
- Duplicate usage rows no longer double-count in daily rollups; enrichment
  updates apply exact token deltas instead.
- Model display names: brand casing (`DeepSeek`, `OpenAI`, `xAI`) and
  `:variant` suffixes; original identifiers are never rewritten.
- Test fixtures no longer depend on the wall-calendar date.
