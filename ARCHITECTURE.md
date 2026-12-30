# Architecture

TokenPulse is a native Windows app written in Rust. Everything that reads
data, computes costs or decides what a limit means lives in **aim-core** and is
unit-tested there. **aim-app** draws the result and connects it to Windows.

```
aim-app (one process)
  main thread        tray icon, overlay, taskbar rings, dashboard window (GPUI)
  aim-queries        runs database queries for the open page
  aim-scheduler      collects on a schedule, applies retention
  aim-watcher        collects a tool shortly after its files change
  aim-taskbar        looks for free room on the taskbar
        |
        v
aim-core
  providers -> engine -> SQLite -> quota / usage queries -> notifications
```

## aim-core

| Module | Responsibility |
| --- | --- |
| `providers/` | One adapter per tool/API. Each adapter turns raw local data (JSONL transcripts, SQLite, REST) into a `CollectionResult`: usage records, sessions, models, quota records, integration state. Adapters never touch the database. |
| `engine.rs` | Orchestrates a collection pass: runs every enabled adapter, persists results, drives notifications, applies retention, builds the quota overview. Owns single-flight semantics. |
| `db/` | SQLite access: `migrations/` (applied once, in order), `repo/` (insert/upsert with dedupe, queries for every page). |
| `quota/` | Record builders (`provider_reported_quota`, …), evaluation (freshness, staleness, reset detection), the overview builder that groups by provider and flags the tightest window. |
| `pricing/` | Local price table (editable) and API-equivalent cost estimation. Unknown models are marked, never guessed. |
| `notifications/` | Pure builders for threshold/reset/disconnect/failure/stale notifications + persistence with dedupe keys; the shell only delivers them. |
| `scheduler/` | `Schedule` (interval clamping), `SingleFlight`, `Debouncer`. |
| `security/` | `SecretStore` trait; DPAPI-backed store on Windows (user scope), in-memory store elsewhere; `redact()` used by logging. |
| `logging.rs` | Rolling log (5 MB × few files) behind a redaction writer. |
| `models/` | Model id → readable display name, family, registry keys, vendor prefixes. Original identifiers are never rewritten. |
| `paths.rs` | Every filesystem location the app uses, derived from `PathEnv` (home dirs overridable for tests). |

### Data flow (one collection pass)

1. The scheduler tick (or a manual refresh, or a watched-file event) triggers
   `Engine::collect_all(trigger)`.
2. `SingleFlight` guarantees overlapping triggers collapse into one run.
3. Each enabled `ProviderAdapter::collect()` runs with a `CollectContext`
   (paths, settings, config, HTTP client, secret store, now, cursors) and returns
   records + detected state + notes. A failing adapter becomes an explicit error
   state, never a fabricated number.
4. The engine persists usage (dedupe key upsert), sessions,
   models and quota snapshots; detects window resets; builds notifications.
5. `CollectSummary` (records/quota added, errors, timings) goes to sync history
   and the UI status bar.

### Incremental collection

JSONL sources are read with byte-offset cursors (`FileCursor`): only appended
bytes are parsed, with a guard against partial trailing lines and a size cap per
pass. SQLite sources use time cursors with a small overlap window; dedupe keys
make re-reads idempotent. Cursors live in the database, so restarts continue
where the last pass stopped.

### Honesty invariants (enforced by tests)

- A quota record without a reported number never carries one (`source = unavailable`).
- A passed reset time is reported as *reset*, not as a stale percentage.
- Usage that cannot be attributed to a model is recorded as such, not assigned.
- Estimates are labelled; provider-reported numbers are labelled; the two are
  never mixed into one unlabeled figure.

## aim-app

| File | Responsibility |
| --- | --- |
| `main.rs` | Start-up: single instance, logging, database, notifications. |
| `state.rs` | Shared state, collection runs, scheduler and file watcher. Knows no windows; it calls `on_change` when there is new data. |
| `backend.rs` | Queries and actions behind the pages. |
| `ui/mod.rs` | The dashboard window: loads the data of the open page and handles every action, also those from the tray, the overlay and the rings. |
| `ui/views.rs` | Turns core data into the structures of `ui/types.rs`. Their texts are ready to show. |
| `ui/pages.rs`, `ui/widgets.rs`, `ui/input.rs`, `ui/theme.rs` | What the pages look like, drawn with GPUI: layout, building blocks, text fields, colors and fonts. |
| `ui/panels.rs` | Shows and removes the tray icon, the overlay, the rings and their info box. |
| `ui/settings.rs` | The rows of the Settings page, and what changing them does. |
| `overlay.rs`, `rings.rs`, `tray.rs` | The small windows that are always there, and the tray icon. |
| `native.rs` | See-through windows drawn with GDI+, which the overlay and the rings are made of. |
| `taskbar.rs` | Finds free room on the taskbar and keeps the rings there. |
| `format.rs`, `charts.rs` | Numbers, times and the curves of the charts. |
| `win.rs` | Other calls to Windows: notifications, autostart, monitors, dialogs. |

Rules that keep it small and responsive:

- There is no browser engine. Only the dashboard uses GPUI and the graphics
  card, and only while it is open. Closing it to the tray frees both.
- The overlay and the rings are pictures that Windows shows by itself. They are
  drawn when their content changes, and cost nothing in between.
- Calls to Windows that can deliver messages run between the tasks of GPUI
  (`panels::later`), never while it is in use. Messages of the small windows
  come back through `post`.
- Database work never runs on the main thread. A result is dropped when the user
  has moved to another page in the meantime.
- The open page is refreshed every 30 seconds and after each collection, but not
  while it is closed or minimised.
- Settings are applied at once and written shortly after the last change.

## Storage layout (per user)

```
%LOCALAPPDATA%\TokenPulse\
  tokenpulse.db   usage, sessions, models, limits, settings, alerts, history
  logs\                 rolling log, redacted
  secrets.dpapi         API keys, encrypted by Windows
  startup.log           start-up problems, written even when logging fails
```

Retention is configurable (`usage_days`, `quota_days`, `history_days`; 0 = keep
forever) and applied after each collection pass. `backup_database` /
`restore_database` commands wrap SQLite's `VACUUM INTO` / restore.

## Security

- Secrets (API keys) are stored **only** DPAPI-encrypted in `secrets.dpapi`;
  the database stores `tokenpulse/<provider>` references.
- Log lines and JSON blobs pass through redaction (bearer tokens, `sk-`,
  `ghp_`, `api_key=`, JSON credential fields) before hitting disk.
- Outbound HTTP is limited to the endpoints each provider documents (OpenRouter,
  OpenAI, GitHub, custom endpoints); local tool data is read with read-only
  handles, falling back to a `VACUUM INTO` snapshot copy so OpenCode is never
  blocked by a lock.
