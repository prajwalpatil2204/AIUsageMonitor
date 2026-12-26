-- AI Usage Monitor — initial schema (migration 0001).
-- All timestamps are RFC3339 UTC strings; the UI converts to local time.

CREATE TABLE IF NOT EXISTS providers (
    id            TEXT PRIMARY KEY,
    display_name  TEXT NOT NULL,
    kind          TEXT NOT NULL DEFAULT 'subscription',
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS accounts (
    id            TEXT PRIMARY KEY,
    provider_id   TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    label         TEXT,
    plan          TEXT,
    external_id   TEXT,
    first_seen_at TEXT,
    last_seen_at  TEXT,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_accounts_provider_external
    ON accounts(provider_id, IFNULL(external_id, ''));

CREATE TABLE IF NOT EXISTS ai_tools (
    id           TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    created_at   TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS models (
    id            TEXT PRIMARY KEY,          -- provider_id || '|' || model_id
    provider_id   TEXT NOT NULL,
    model_id      TEXT NOT NULL,             -- identifier exactly as reported
    display_name  TEXT NOT NULL,
    family        TEXT,
    first_seen_at TEXT,
    last_seen_at  TEXT,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_models_provider_model ON models(provider_id, model_id);
CREATE INDEX IF NOT EXISTS idx_models_last_seen ON models(last_seen_at);

CREATE TABLE IF NOT EXISTS usage_sessions (
    id                TEXT PRIMARY KEY,      -- tool_id || '|' || session_id
    session_id        TEXT NOT NULL,
    tool_id           TEXT NOT NULL,
    provider_id       TEXT NOT NULL,
    project           TEXT,
    title             TEXT,
    started_at        TEXT,
    last_activity_at  TEXT,
    models_json       TEXT NOT NULL DEFAULT '[]',
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_last_activity ON usage_sessions(last_activity_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_tool ON usage_sessions(tool_id, last_activity_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_provider ON usage_sessions(provider_id, last_activity_at DESC);

CREATE TABLE IF NOT EXISTS usage_records (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    dedupe_key          TEXT NOT NULL UNIQUE,
    tool_id             TEXT NOT NULL,
    provider_id         TEXT NOT NULL,
    model_id            TEXT NOT NULL,
    model_key           TEXT NOT NULL REFERENCES models(id) ON DELETE RESTRICT,
    session_id          TEXT,
    request_id          TEXT,
    project             TEXT,
    ts                  TEXT NOT NULL,
    input_tokens        INTEGER NOT NULL DEFAULT 0,
    output_tokens       INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens   INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens  INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens    INTEGER NOT NULL DEFAULT 0,
    reported_cost_usd   REAL,
    estimated_cost_usd  REAL,
    cost_source         TEXT NOT NULL DEFAULT 'unavailable',
    collected_at        TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_usage_ts ON usage_records(ts DESC);
CREATE INDEX IF NOT EXISTS idx_usage_provider_ts ON usage_records(provider_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_usage_model_ts ON usage_records(model_key, ts DESC);
CREATE INDEX IF NOT EXISTS idx_usage_tool_ts ON usage_records(tool_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_usage_session ON usage_records(session_id, ts);

CREATE TABLE IF NOT EXISTS quota_windows (
    id             TEXT PRIMARY KEY,
    provider_id    TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    account_id     TEXT,
    tool_id        TEXT,
    model_key      TEXT,
    label          TEXT NOT NULL,
    window_type    TEXT NOT NULL,
    window_minutes INTEGER,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_quota_windows_provider ON quota_windows(provider_id);

CREATE TABLE IF NOT EXISTS quota_snapshots (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    window_id        TEXT NOT NULL REFERENCES quota_windows(id) ON DELETE CASCADE,
    provider_id      TEXT NOT NULL,
    used_percent     REAL,
    remaining_percent REAL,
    resets_at        TEXT,
    observed_at      TEXT,
    collected_at     TEXT NOT NULL,
    source           TEXT NOT NULL,
    availability     TEXT NOT NULL,
    freshness        TEXT NOT NULL,
    plan             TEXT,
    detail           TEXT
);
CREATE INDEX IF NOT EXISTS idx_quota_snapshots_window ON quota_snapshots(window_id, collected_at DESC);
CREATE INDEX IF NOT EXISTS idx_quota_snapshots_provider ON quota_snapshots(provider_id, collected_at DESC);

CREATE TABLE IF NOT EXISTS reset_history (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    window_id         TEXT NOT NULL,
    provider_id       TEXT NOT NULL,
    previous_resets_at TEXT,
    new_resets_at     TEXT,
    used_before       REAL,
    detected_at       TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_reset_history_window ON reset_history(window_id, detected_at DESC);

CREATE TABLE IF NOT EXISTS pricing_history (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    provider_id          TEXT NOT NULL,
    model_pattern        TEXT NOT NULL,
    effective_from       TEXT NOT NULL,
    input_per_mtok       REAL NOT NULL DEFAULT 0,
    output_per_mtok      REAL NOT NULL DEFAULT 0,
    cache_write_per_mtok REAL NOT NULL DEFAULT 0,
    cache_read_per_mtok  REAL NOT NULL DEFAULT 0,
    currency             TEXT NOT NULL DEFAULT 'USD',
    source               TEXT NOT NULL DEFAULT 'builtin',
    note                 TEXT,
    UNIQUE(provider_id, model_pattern, effective_from)
);

CREATE TABLE IF NOT EXISTS alert_configurations (
    id               TEXT PRIMARY KEY,
    provider_id      TEXT,
    kind             TEXT NOT NULL,
    threshold        REAL,
    enabled          INTEGER NOT NULL DEFAULT 1,
    cooldown_minutes INTEGER NOT NULL DEFAULT 30,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_alert_cfg_unique
    ON alert_configurations(IFNULL(provider_id, '*'), kind, IFNULL(threshold, -1));

CREATE TABLE IF NOT EXISTS notification_history (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    dedupe_key  TEXT NOT NULL UNIQUE,
    provider_id TEXT,
    kind        TEXT NOT NULL,
    threshold   REAL,
    title       TEXT NOT NULL,
    body        TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    delivered   INTEGER NOT NULL DEFAULT 0,
    read_at     TEXT
);
CREATE INDEX IF NOT EXISTS idx_notification_created ON notification_history(created_at DESC);

CREATE TABLE IF NOT EXISTS integration_configurations (
    provider_id     TEXT PRIMARY KEY,
    enabled         INTEGER NOT NULL DEFAULT 1,
    config_json     TEXT NOT NULL DEFAULT '{}',
    secret_ref      TEXT,
    state           TEXT NOT NULL DEFAULT 'not-detected',
    detected        INTEGER NOT NULL DEFAULT 0,
    plan            TEXT,
    account_label   TEXT,
    sources_json    TEXT NOT NULL DEFAULT '[]',
    message         TEXT,
    last_success_at TEXT,
    last_attempt_at TEXT,
    last_error      TEXT,
    updated_at      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_history (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    provider_id   TEXT NOT NULL,
    trigger       TEXT NOT NULL DEFAULT 'scheduled',
    started_at    TEXT NOT NULL,
    finished_at   TEXT,
    ok            INTEGER NOT NULL DEFAULT 0,
    records_added INTEGER NOT NULL DEFAULT 0,
    quotas_added  INTEGER NOT NULL DEFAULT 0,
    duration_ms   INTEGER,
    error         TEXT
);
CREATE INDEX IF NOT EXISTS idx_sync_history_provider ON sync_history(provider_id, started_at DESC);

CREATE TABLE IF NOT EXISTS application_settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS source_cursors (
    path       TEXT PRIMARY KEY,
    offset     INTEGER NOT NULL DEFAULT 0,
    size       INTEGER NOT NULL DEFAULT 0,
    mtime_ms   INTEGER,
    updated_at TEXT NOT NULL
);
