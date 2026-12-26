-- Migration 0002 — query-path indexes, derived daily rollups and backup log.
-- Kept separate from 0001 so that existing installations created by an earlier
-- build upgrade in place without touching stored usage history.

CREATE INDEX IF NOT EXISTS idx_usage_project_ts ON usage_records(project, ts DESC);
CREATE INDEX IF NOT EXISTS idx_usage_provider_model ON usage_records(provider_id, model_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_quota_snapshots_collected ON quota_snapshots(collected_at DESC);
CREATE INDEX IF NOT EXISTS idx_sync_history_started ON sync_history(started_at DESC);

-- Pre-aggregated daily totals. The engine refreshes the affected days whenever
-- new usage records land, which keeps the Analytics page fast on large histories.
CREATE TABLE IF NOT EXISTS daily_rollups (
    day                TEXT NOT NULL,
    tool_id            TEXT NOT NULL,
    provider_id        TEXT NOT NULL,
    model_id           TEXT NOT NULL,
    requests           INTEGER NOT NULL DEFAULT 0,
    input_tokens       INTEGER NOT NULL DEFAULT 0,
    output_tokens      INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens   INTEGER NOT NULL DEFAULT 0,
    reported_cost_usd  REAL NOT NULL DEFAULT 0,
    estimated_cost_usd REAL NOT NULL DEFAULT 0,
    updated_at         TEXT NOT NULL,
    PRIMARY KEY (day, tool_id, provider_id, model_id)
);
CREATE INDEX IF NOT EXISTS idx_rollups_day ON daily_rollups(day DESC);
CREATE INDEX IF NOT EXISTS idx_rollups_provider_day ON daily_rollups(provider_id, day DESC);
CREATE INDEX IF NOT EXISTS idx_rollups_model_day ON daily_rollups(model_id, day DESC);
CREATE INDEX IF NOT EXISTS idx_rollups_tool_day ON daily_rollups(tool_id, day DESC);

CREATE TABLE IF NOT EXISTS backup_log (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    path       TEXT NOT NULL,
    created_at TEXT NOT NULL,
    size_bytes INTEGER,
    kind       TEXT NOT NULL DEFAULT 'manual'
);
