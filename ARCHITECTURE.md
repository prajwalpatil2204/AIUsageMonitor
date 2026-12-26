# Architecture

AI Usage Monitor is a Tauri 2 desktop app: a platform-neutral Rust core, a thin
Tauri shell, and a React frontend. Everything that reads data, computes costs or
decides what to show lives in **aim-core** and is unit-tested there; the shell only
wires it to Windows and the webview only renders it.

```
┌──────────────────────────── Windows process ────────────────────────────┐
│  Tauri shell (src-tauri)                                                │
│  ├── main window (1180×760)  ──┐                                        │
│  ├── overlay window (340×320) ─┤  WebView2 → React frontend (src/)      │
│  ├── tray icon                 │                                        │
│  ├── autostart / toasts        │        │ invoke() IPC                  │
│  ├── file watcher (notify)     │        ▼                               │
│  └── scheduler thread ─────────┼── commands.rs (40 commands)            │
│                                │        │                               │
│  ┌─────────────────────────────▼────────────────────────────────────┐   │
│  │ aim-core (pure Rust, no UI)                                      │   │
│  │  Engine → ProviderAdapter registry → CollectionResult            │   │
│  │  quota evaluation · pricing · notifications · retention          │   │
│  │  SQLite (data.db) · settings · DPAPI secret store · logging      │   │
│  └──────────────────────────────────────────────────────────────────┘   │
└─────────────────────────────────────────────────────────────────────────┘
```

## aim-core

| Module | Responsibility |
| --- | --- |
| `providers/` | One adapter per tool/API. Each adapter turns raw local data (JSONL transcripts, SQLite, REST) into a `CollectionResult`: usage records, sessions, models, quota records, integration state. Adapters never touch the database. |
| `engine.rs` | Orchestrates a collection pass: runs every enabled adapter, persists results, drives notifications, applies retention, builds the quota overview. Owns single-flight semantics. |
| `db/` | SQLite access: `migrations/` (0001 schema, 0002 indexes/rollups), `repo/` (insert/upsert with dedupe, daily rollups, queries for every page). |
| `quota/` | Record builders (`provider_reported_quota`, …), evaluation (freshness, staleness, reset detection), the overview builder that groups by provider and flags the tightest window. |
| `pricing/` | Local price table (editable) and API-equivalent cost estimation. Unknown models are marked, never guessed. |
| `notifications/` | Pure builders for threshold/reset/disconnect/failure/stale notifications + persistence with dedupe keys; the shell only delivers them. |
| `scheduler/` | `Schedule` (interval clamping, exponential backoff after failures), `SingleFlight`, `Debouncer`, path→provider mapping for the watcher. |
| `security/` | `SecretStore` trait; DPAPI-backed store on Windows (user scope), in-memory store elsewhere; `redact()`/`redact_json()` used by logging. |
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
4. The engine persists usage (dedupe key upsert + daily rollup bump), sessions,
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

## Tauri shell (src-tauri)

- `lib.rs` — `AppState` (DB handle, env, HTTP client, secret store, single-flight,
  monitor status, log path); background scheduler thread (5 s tick, startup run);
  `notify` file-watcher thread with debouncing and provider mapping; overlay
  window behaviour (layered window opacity, `WS_EX_NOACTIVATE`, edge positioning)
  on Windows; tray menu (open dashboard, toggle overlay, refresh, settings,
  start-with-Windows, exit); single-instance plugin; close-to-tray.
- `commands.rs` — the 40 IPC commands the frontend calls (`get_dashboard_summary`,
  `collect_now`, `save_settings`, `set_provider_secret`, `export_data`, …).
  Each command is a thin adapter over aim-core calls, returning DTOs that match
  `src/services/ipc.ts`.
- `capabilities/default.json` — least-privilege Tauri permissions (window,
  notification, autostart).

## Frontend (src/)

- React 18 + TypeScript strict mode, Vite, Tailwind CSS v4, recharts, lucide icons.
- Hash routing: `#/dashboard`, `#/providers`, `#/models`, `#/opencode`,
  `#/analytics`, `#/sessions`, `#/alerts`, `#/settings`, plus the standalone
  `#/overlay` route used by the overlay window.
- `services/ipc.ts` — typed wrappers around `invoke()` with a preview-data
  fallback (`services/previewData.ts`) so the UI runs in a plain browser for
  development.
- `services/format.ts` — all number/time/percent formatting (unit-tested), shared
  by dashboard and overlay so both show identical values.
- Components are presentational and receive evaluated data; all interpretation
  (tightest window, tones, labels) happens in aim-core or `format.ts`.

## Storage layout (per user)

```
%APPDATA%/ai-usage-monitor/
├── data.db          # SQLite: usage_records, daily_rollups, sessions, models,
│                    # quota_windows/snapshots, integration configs, settings,
│                    # alert configs, notification/reset history, sync history
├── secrets.dpapi    # DPAPI-encrypted secret blobs (user scope)
└── logs/aim.log     # rolling, redacted
```

Retention is configurable (`usage_days`, `quota_days`, `history_days`; 0 = keep
forever) and applied after each collection pass. `backup_database` /
`restore_database` commands wrap SQLite's `VACUUM INTO` / restore.

## Security

- Secrets (API keys) are stored **only** DPAPI-encrypted in `secrets.dpapi`;
  the database stores `ai-usage-monitor/<provider>` references.
- Log lines and JSON blobs pass through redaction (bearer tokens, `sk-`,
  `ghp_`, `api_key=`, JSON credential fields) before hitting disk.
- Outbound HTTP is limited to the endpoints each provider documents (OpenRouter,
  OpenAI, GitHub, custom endpoints); local tool data is read with read-only
  handles, falling back to a `VACUUM INTO` snapshot copy so OpenCode is never
  blocked by a lock.
