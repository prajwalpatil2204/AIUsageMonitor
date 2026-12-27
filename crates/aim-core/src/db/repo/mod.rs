//! Write-side repository: everything that persists collected data.
//!
//! Rules enforced here:
//! * `INSERT ... ON CONFLICT DO NOTHING` on stable dedupe keys â‡’ re-reading a
//!   source file never creates duplicate usage records.
//! * Model identifiers are stored exactly as reported, keyed by
//!   `provider_id|model_id`; new models are registered automatically the first
//!   time they appear in real usage data.
//! * Quota snapshots are append-only history; windows are upserted.
//! * History is never deleted when a provider is disconnected.

pub mod queries;

use crate::db::Database;
use crate::error::Result;
use crate::types::*;
use crate::util_time::{now_utc, parse_ts};
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeMap;

/// Canonical model registry key.
pub fn model_key(provider_id: &str, model_id: &str) -> String {
    format!("{provider_id}|{model_id}")
}

/// Canonical quota window key.
pub fn window_key(
    provider_id: &str,
    tool_id: Option<&str>,
    model_id: Option<&str>,
    window_type: WindowType,
    label: &str,
) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        provider_id,
        tool_id.unwrap_or("-"),
        model_id.unwrap_or("-"),
        window_type.as_str(),
        label
    )
}

pub fn session_key(tool_id: &str, session_id: &str) -> String {
    format!("{tool_id}|{session_id}")
}

/// A detected quota reset, used by the notification engine.
#[derive(Debug, Clone)]
pub struct ResetEvent {
    pub window_id: String,
    pub provider_id: String,
    pub label: String,
    pub previous_resets_at: Option<String>,
    pub new_resets_at: Option<String>,
    pub used_before: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct PersistOutcome {
    pub usage_added: usize,
    pub usage_seen: usize,
    pub quotas_added: usize,
    pub sessions_added: usize,
    pub models_added: usize,
    pub resets: Vec<ResetEvent>,
}

// ---------------------------------------------------------------------------
// Reference data
// ---------------------------------------------------------------------------

pub fn ensure_provider(db: &Database, id: &str, display_name: &str, kind: &str) -> Result<()> {
    let now = now_utc();
    db.connection().execute(
        "INSERT INTO providers(id, display_name, kind, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(id) DO UPDATE SET display_name = excluded.display_name, updated_at = excluded.updated_at",
        params![id, display_name, kind, now],
    )?;
    Ok(())
}

/// Inserts a provider row only when it does not exist yet. Never overwrites the
/// display name seeded by an integration adapter.
pub fn ensure_provider_insert_only(db: &Database, id: &str, display_name: &str, kind: &str) -> Result<()> {
    let now = now_utc();
    db.connection().execute(
        "INSERT INTO providers(id, display_name, kind, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(id) DO NOTHING",
        params![id, display_name, kind, now],
    )?;
    Ok(())
}

pub fn ensure_tool(db: &Database, id: &str, display_name: &str) -> Result<()> {
    db.connection().execute(
        "INSERT INTO ai_tools(id, display_name, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET display_name = excluded.display_name",
        params![id, display_name, now_utc()],
    )?;
    Ok(())
}

/// Registers a model discovered in real usage data. Returns true when the model
/// was seen for the first time.
pub fn ensure_model(
    db: &Database,
    provider_id: &str,
    model_id: &str,
    display_name: &str,
    seen_at: Option<&str>,
) -> Result<bool> {
    let key = model_key(provider_id, model_id);
    let now = now_utc();
    let seen = seen_at.unwrap_or(&now).to_string();
    let existing: Option<String> = db
        .connection()
        .query_row("SELECT id FROM models WHERE id = ?1", [&key], |r| r.get(0))
        .optional()?;
    match existing {
        Some(_) => {
            db.connection().execute(
                "UPDATE models SET last_seen_at = MAX(IFNULL(last_seen_at, ?2), ?2), updated_at = ?2 WHERE id = ?1",
                params![key, seen],
            )?;
            Ok(false)
        }
        None => {
            db.connection().execute(
                "INSERT INTO models(id, provider_id, model_id, display_name, first_seen_at, last_seen_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?6)",
                params![key, provider_id, model_id, display_name, seen, now],
            )?;
            Ok(true)
        }
    }
}

pub fn upsert_account(
    db: &Database,
    provider_id: &str,
    label: Option<&str>,
    plan: Option<&str>,
    external_id: Option<&str>,
) -> Result<()> {
    let now = now_utc();
    let id = format!("{provider_id}|{}", external_id.unwrap_or("default"));
    db.connection().execute(
        "INSERT INTO accounts(id, provider_id, label, plan, external_id, first_seen_at, last_seen_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, ?6)
         ON CONFLICT(id) DO UPDATE SET
            label = COALESCE(excluded.label, accounts.label),
            plan  = COALESCE(excluded.plan, accounts.plan),
            last_seen_at = excluded.last_seen_at,
            updated_at = excluded.updated_at",
        params![id, provider_id, label, plan, external_id, now],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Usage
// ---------------------------------------------------------------------------

/// Inserts one usage record. Duplicate dedupe keys are merged (a later read of
/// the same request may carry more complete numbers) instead of duplicated.
pub fn insert_usage_record(db: &Database, rec: &UsageRecord) -> Result<()> {
    upsert_usage_record(db, rec).map(|_| ())
}

/// Inserts a usage record and reports whether it was genuinely new.
///
/// Implementation detail: the dedupe key is looked up first so the caller gets
/// a precise "new vs. already known" answer, which drives the `records_added`
/// counter in `sync_history` and guarantees no duplicate rows.
pub fn insert_usage_record_counted(db: &Database, rec: &UsageRecord) -> Result<bool> {
    upsert_usage_record(db, rec)
}

/// Shared upsert. Returns `true` when the record was newly inserted.
///
/// The daily rollup is only bumped for genuinely new rows â€” `INSERT â€¦ ON
/// CONFLICT DO UPDATE` reports `changes() == 1` even when it merely updated,
/// which would otherwise count the same request twice. When an update enriches
/// an existing row (MAX/COALESCE semantics), only the token/cost *deltas* are
/// applied to the rollup, never an extra request.
fn upsert_usage_record(db: &Database, rec: &UsageRecord) -> Result<bool> {
    let key = model_key(rec.provider_id.as_str(), &rec.model_id);
    ensure_model(db, rec.provider_id.as_str(), &rec.model_id, &rec.model_display_name, Some(&rec.timestamp))?;

    let old: Option<(i64, i64, i64, i64, i64, Option<f64>, Option<f64>)> = db
        .connection()
        .query_row(
            "SELECT input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    reasoning_tokens, reported_cost_usd, estimated_cost_usd
             FROM usage_records WHERE dedupe_key = ?1",
            [&rec.dedupe_key],
            |r| {
                Ok((
                    r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
                ))
            },
        )
        .optional()?;

    if old.is_none() {
        db.connection().execute(
            "INSERT INTO usage_records(
                dedupe_key, tool_id, provider_id, model_id, model_key, session_id, request_id, project, ts,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
                reported_cost_usd, estimated_cost_usd, cost_source, collected_at, via_tool_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
             ON CONFLICT(dedupe_key) DO NOTHING",
            params![
                rec.dedupe_key,
                rec.tool_id.as_str(),
                rec.provider_id.as_str(),
                rec.model_id,
                key,
                rec.session_id,
                rec.request_id,
                rec.project,
                rec.timestamp,
                rec.tokens.input,
                rec.tokens.output,
                rec.tokens.cache_read,
                rec.tokens.cache_write,
                rec.tokens.reasoning,
                rec.reported_cost_usd,
                rec.estimated_cost_usd,
                rec.cost_source.as_str(),
                now_utc(),
                rec.via_tool_id.as_ref().map(|t| t.as_str()),
            ],
        )?;
        refresh_rollup_for(db, rec)?;
        return Ok(true);
    }

    // Known key: enrich the row, then push the delta into the rollup.
    let (o_in, o_out, o_cr, o_cw, o_re, o_rep, o_est) = old.unwrap();
    db.connection().execute(
        "UPDATE usage_records SET
            input_tokens = MAX(input_tokens, ?1),
            output_tokens = MAX(output_tokens, ?2),
            cache_read_tokens = MAX(cache_read_tokens, ?3),
            cache_write_tokens = MAX(cache_write_tokens, ?4),
            reasoning_tokens = MAX(reasoning_tokens, ?5),
            reported_cost_usd = COALESCE(?6, reported_cost_usd),
            estimated_cost_usd = COALESCE(?7, estimated_cost_usd),
            collected_at = ?8,
            via_tool_id = COALESCE(?10, via_tool_id)
         WHERE dedupe_key = ?9",
        params![
            rec.tokens.input,
            rec.tokens.output,
            rec.tokens.cache_read,
            rec.tokens.cache_write,
            rec.tokens.reasoning,
            rec.reported_cost_usd,
            rec.estimated_cost_usd,
            now_utc(),
            rec.dedupe_key,
            rec.via_tool_id.as_ref().map(|t| t.as_str()),
        ],
    )?;
    let new: (i64, i64, i64, i64, i64, Option<f64>, Option<f64>) = db
        .connection()
        .query_row(
            "SELECT input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    reasoning_tokens, reported_cost_usd, estimated_cost_usd
             FROM usage_records WHERE dedupe_key = ?1",
            [&rec.dedupe_key],
            |r| {
                Ok((
                    r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
                ))
            },
        )?;
    bump_rollup(
        db,
        rec,
        0,
        new.0 - o_in,
        new.1 - o_out,
        new.2 - o_cr,
        new.3 - o_cw,
        new.4 - o_re,
        new.5.unwrap_or(0.0) - o_rep.unwrap_or(0.0),
        new.6.unwrap_or(0.0) - o_est.unwrap_or(0.0),
    )?;
    Ok(false)
}

fn bump_rollup(
    db: &Database,
    rec: &UsageRecord,
    requests: i64,
    d_input: i64,
    d_output: i64,
    d_cache_read: i64,
    d_cache_write: i64,
    d_reasoning: i64,
    d_reported: f64,
    d_estimated: f64,
) -> Result<()> {
    let day = match crate::util_time::day_key(&rec.timestamp) {
        Some(d) => d,
        None => return Ok(()),
    };
    if requests == 0
        && d_input == 0
        && d_output == 0
        && d_cache_read == 0
        && d_cache_write == 0
        && d_reasoning == 0
        && d_reported == 0.0
        && d_estimated == 0.0
    {
        return Ok(());
    }
    db.connection().execute(
        "INSERT INTO daily_rollups(day, tool_id, provider_id, model_id, requests,
             input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
             reported_cost_usd, estimated_cost_usd, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(day, tool_id, provider_id, model_id) DO UPDATE SET
            requests = requests + excluded.requests,
            input_tokens = input_tokens + excluded.input_tokens,
            output_tokens = output_tokens + excluded.output_tokens,
            cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
            cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
            reasoning_tokens = reasoning_tokens + excluded.reasoning_tokens,
            reported_cost_usd = reported_cost_usd + excluded.reported_cost_usd,
            estimated_cost_usd = estimated_cost_usd + excluded.estimated_cost_usd,
            updated_at = excluded.updated_at",
        params![
            day,
            rec.tool_id.as_str(),
            rec.provider_id.as_str(),
            rec.model_id,
            requests,
            d_input,
            d_output,
            d_cache_read,
            d_cache_write,
            d_reasoning,
            d_reported,
            d_estimated,
            now_utc(),
        ],
    )?;
    Ok(())
}

fn refresh_rollup_for(db: &Database, rec: &UsageRecord) -> Result<()> {
    bump_rollup(
        db,
        rec,
        1,
        rec.tokens.input,
        rec.tokens.output,
        rec.tokens.cache_read,
        rec.tokens.cache_write,
        rec.tokens.reasoning,
        rec.reported_cost_usd.unwrap_or(0.0),
        rec.estimated_cost_usd.unwrap_or(0.0),
    )
}

/// Rebuilds `daily_rollups` from scratch (used after imports or restores).
pub fn rebuild_daily_rollups(db: &Database) -> Result<usize> {
    let tx = db.connection().unchecked_transaction()?;
    tx.execute("DELETE FROM daily_rollups", [])?;
    let n = tx.execute(
        "INSERT INTO daily_rollups(day, tool_id, provider_id, model_id, requests,
             input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
             reported_cost_usd, estimated_cost_usd, updated_at)
         SELECT substr(ts, 1, 10) AS day, tool_id, provider_id, model_id, COUNT(*),
                SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens), SUM(cache_write_tokens),
                SUM(reasoning_tokens), SUM(IFNULL(reported_cost_usd, 0)), SUM(IFNULL(estimated_cost_usd, 0)), ?1
         FROM usage_records GROUP BY day, tool_id, provider_id, model_id",
        [now_utc()],
    )?;
    tx.commit()?;
    Ok(n)
}

pub fn upsert_session(db: &Database, s: &UsageSession) -> Result<bool> {
    let key = session_key(s.tool_id.as_str(), &s.session_id);
    let now = now_utc();
    let existing: Option<String> = db
        .connection()
        .query_row("SELECT models_json FROM usage_sessions WHERE id = ?1", [&key], |r| r.get(0))
        .optional()?;
    let merged_models = match &existing {
        Some(existing_json) => merge_session_models(existing_json, &s.models),
        None => s.models.clone(),
    };
    let models_json = serde_json::to_string(&merged_models)?;
    db.connection().execute(
        "INSERT INTO usage_sessions(id, session_id, tool_id, provider_id, project, title, started_at, last_activity_at, models_json, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)
         ON CONFLICT(id) DO UPDATE SET
            project = COALESCE(excluded.project, usage_sessions.project),
            title = COALESCE(excluded.title, usage_sessions.title),
            started_at = COALESCE(MIN(IFNULL(usage_sessions.started_at, excluded.started_at), excluded.started_at), usage_sessions.started_at),
            last_activity_at = MAX(IFNULL(usage_sessions.last_activity_at, excluded.last_activity_at), excluded.last_activity_at),
            models_json = excluded.models_json,
            updated_at = excluded.updated_at",
        params![key, s.session_id, s.tool_id.as_str(), s.provider_id.as_str(), s.project, s.title, s.started_at, s.last_activity_at, models_json, now],
    )?;
    Ok(existing.is_none())
}

/// Merges new model ids into a session's model list (order preserved, no dupes).
pub fn merge_session_models(existing_json: &str, new_models: &[String]) -> Vec<String> {
    let mut current: Vec<String> = serde_json::from_str(existing_json).unwrap_or_default();
    for m in new_models {
        if !current.iter().any(|c| c == m) {
            current.push(m.clone());
        }
    }
    current
}

// ---------------------------------------------------------------------------
// Quota
// ---------------------------------------------------------------------------

/// Persists one quota observation, creating/updating its window and recording a
/// reset event when the window rolled over.
pub fn insert_quota_snapshot(db: &Database, q: &QuotaRecord) -> Result<(bool, Option<ResetEvent>)> {
    let now = now_utc();
    let wkey = window_key(
        q.provider_id.as_str(),
        q.tool_id.as_ref().map(|t| t.as_str()),
        q.model_id.as_deref(),
        q.window_type,
        &q.label,
    );

    let freshness = match q.freshness {
        DataFreshness::Fresh => "fresh",
        DataFreshness::Stale => "stale",
        DataFreshness::Unknown => "unknown",
    };

    // Latest stored observation of this window. The tuple carries every
    // compared column plus `id`, so an unchanged reading can refresh the
    // existing row instead of appending a duplicate snapshot.
    type LatestSnapshot = (
        i64,
        Option<f64>,
        Option<f64>,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
    );
    let latest: Option<LatestSnapshot> = db
        .connection()
        .query_row(
            "SELECT id, used_percent, remaining_percent, resets_at, observed_at, source, availability, plan, detail
             FROM quota_snapshots WHERE window_id = ?1 ORDER BY collected_at DESC, id DESC LIMIT 1",
            [&wkey],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()?;
    let previous: Option<(Option<String>, Option<f64>)> =
        latest.as_ref().map(|s| (s.3.clone(), s.1));

    db.connection().execute(
        "INSERT INTO quota_windows(id, provider_id, account_id, tool_id, model_key, label, window_type, window_minutes, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)
         ON CONFLICT(id) DO UPDATE SET
            account_id = COALESCE(excluded.account_id, quota_windows.account_id),
            window_minutes = COALESCE(excluded.window_minutes, quota_windows.window_minutes),
            label = excluded.label,
            updated_at = excluded.updated_at",
        params![
            wkey,
            q.provider_id.as_str(),
            q.account_id,
            q.tool_id.as_ref().map(|t| t.as_str().to_string()),
            q.model_id.as_ref().map(|m| model_key(q.provider_id.as_str(), m)),
            q.label,
            q.window_type.as_str(),
            q.window_minutes,
            now
        ],
    )?;

    if let Some((id, used, remaining, resets_at, observed_at, source, availability, plan, detail)) = latest {
        let identical = used == q.used_percent
            && remaining == q.remaining_percent
            && resets_at.as_deref() == q.resets_at.as_deref()
            && observed_at.as_deref() == q.observed_at.as_deref()
            && source == q.source.as_str()
            && availability == q.availability.as_str()
            && plan.as_deref() == q.plan.as_deref()
            && detail.as_deref() == q.detail.as_deref();
        if identical {
            db.connection().execute(
                "UPDATE quota_snapshots SET collected_at = ?2, freshness = ?3 WHERE id = ?1",
                params![id, q.collected_at, freshness],
            )?;
            return Ok((false, None));
        }
    }

    let reset_event = detect_reset(&wkey, q, &previous);

    db.connection().execute(
        "INSERT INTO quota_snapshots(window_id, provider_id, used_percent, remaining_percent, resets_at,
             observed_at, collected_at, source, availability, freshness, plan, detail)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![
            wkey,
            q.provider_id.as_str(),
            q.used_percent,
            q.remaining_percent,
            q.resets_at,
            q.observed_at,
            q.collected_at,
            q.source.as_str(),
            q.availability.as_str(),
            freshness,
            q.plan,
            q.detail
        ],
    )?;

    if let Some(ev) = &reset_event {
        db.connection().execute(
            "INSERT INTO reset_history(window_id, provider_id, previous_resets_at, new_resets_at, used_before, detected_at)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![wkey, q.provider_id.as_str(), ev.previous_resets_at, ev.new_resets_at, ev.used_before, now],
        )?;
    }

    Ok((true, reset_event))
}

/// Reset detection rules (kept pure for unit testing):
/// * the previous reset time has passed and the provider now names a later one, or
/// * usage dropped by a meaningful margin (a rolled-over window restarts near 0).
///
/// A reset time that merely shifts while the window is still running (providers
/// report it with a few seconds of jitter) is not a reset.
pub fn detect_reset(
    window_id: &str,
    q: &QuotaRecord,
    previous: &Option<(Option<String>, Option<f64>)>,
) -> Option<ResetEvent> {
    let (prev_resets_at, prev_used) = previous.as_ref()?;
    let read_at = parse_ts(q.observed_at.as_deref().unwrap_or(&q.collected_at));
    let rolled_over = match (prev_resets_at.as_deref().and_then(parse_ts), q.resets_at.as_deref().and_then(parse_ts), read_at) {
        (Some(before), Some(after), Some(read_at)) => after > before && read_at >= before,
        _ => false,
    };
    let usage_dropped = match (prev_used, q.used_percent) {
        (Some(before), Some(after)) => *before >= 1.0 && after + 1.0 < *before,
        _ => false,
    };
    if !rolled_over && !usage_dropped {
        return None;
    }
    Some(ResetEvent {
        window_id: window_id.to_string(),
        provider_id: q.provider_id.as_str().to_string(),
        label: q.label.clone(),
        previous_resets_at: prev_resets_at.clone(),
        new_resets_at: q.resets_at.clone(),
        used_before: *prev_used,
    })
}

// ---------------------------------------------------------------------------
// Integration state, sync history, notifications, alerts
// ---------------------------------------------------------------------------

pub struct IntegrationUpdate<'a> {
    pub provider_id: &'a str,
    pub enabled: bool,
    pub state: IntegrationState,
    pub detected: bool,
    pub plan: Option<&'a str>,
    pub account_label: Option<&'a str>,
    pub sources: &'a [String],
    pub message: Option<&'a str>,
    pub error: Option<&'a str>,
    pub success: bool,
}

pub fn update_integration_state(db: &Database, u: &IntegrationUpdate<'_>) -> Result<()> {
    let now = now_utc();
    let sources = serde_json::to_string(u.sources)?;
    db.connection().execute(
        "INSERT INTO integration_configurations(provider_id, enabled, config_json, state, detected, plan, account_label,
             sources_json, message, last_success_at, last_attempt_at, last_error, updated_at)
         VALUES (?1, ?2, '{}', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?10)
         ON CONFLICT(provider_id) DO UPDATE SET
            enabled = excluded.enabled,
            state = excluded.state,
            detected = excluded.detected,
            plan = COALESCE(excluded.plan, integration_configurations.plan),
            account_label = COALESCE(excluded.account_label, integration_configurations.account_label),
            sources_json = excluded.sources_json,
            message = excluded.message,
            last_success_at = COALESCE(excluded.last_success_at, integration_configurations.last_success_at),
            last_attempt_at = excluded.last_attempt_at,
            last_error = excluded.last_error,
            updated_at = excluded.updated_at",
        params![
            u.provider_id,
            u.enabled as i64,
            u.state.as_str(),
            u.detected as i64,
            u.plan,
            u.account_label,
            sources,
            u.message,
            if u.success { Some(now.clone()) } else { None },
            now,
            u.error,
        ],
    )?;
    Ok(())
}

pub fn set_integration_secret_ref(db: &Database, provider_id: &str, secret_ref: Option<&str>) -> Result<()> {
    db.connection().execute(
        "INSERT INTO integration_configurations(provider_id, enabled, config_json, secret_ref, updated_at)
         VALUES (?1, 1, '{}', ?2, ?3)
         ON CONFLICT(provider_id) DO UPDATE SET secret_ref = excluded.secret_ref, updated_at = excluded.updated_at",
        params![provider_id, secret_ref, now_utc()],
    )?;
    Ok(())
}

pub fn set_integration_config(db: &Database, provider_id: &str, config_json: &str) -> Result<()> {
    db.connection().execute(
        "INSERT INTO integration_configurations(provider_id, enabled, config_json, updated_at)
         VALUES (?1, 1, ?2, ?3)
         ON CONFLICT(provider_id) DO UPDATE SET config_json = excluded.config_json, updated_at = excluded.updated_at",
        params![provider_id, config_json, now_utc()],
    )?;
    Ok(())
}

pub fn start_sync(db: &Database, provider_id: &str, trigger: &str) -> Result<i64> {
    db.connection().execute(
        "INSERT INTO sync_history(provider_id, trigger, started_at) VALUES (?1, ?2, ?3)",
        params![provider_id, trigger, now_utc()],
    )?;
    Ok(db.connection().last_insert_rowid())
}

pub fn finish_sync(
    db: &Database,
    sync_id: i64,
    ok: bool,
    records_added: usize,
    quotas_added: usize,
    duration_ms: i64,
    error: Option<&str>,
) -> Result<()> {
    db.connection().execute(
        "UPDATE sync_history SET finished_at = ?2, ok = ?3, records_added = ?4, quotas_added = ?5, duration_ms = ?6, error = ?7 WHERE id = ?1",
        params![sync_id, now_utc(), ok as i64, records_added as i64, quotas_added as i64, duration_ms, error],
    )?;
    Ok(())
}

/// Records a notification. Returns `false` when the same event was already
/// recorded (dedupe), which is how threshold alerts avoid duplicates.
pub fn record_notification(
    db: &Database,
    dedupe_key: &str,
    provider_id: Option<&str>,
    kind: AlertKind,
    threshold: Option<f64>,
    title: &str,
    body: &str,
) -> Result<bool> {
    let changed = db.connection().execute(
        "INSERT INTO notification_history(dedupe_key, provider_id, kind, threshold, title, body, created_at, delivered)
         VALUES (?1,?2,?3,?4,?5,?6,?7,0)
         ON CONFLICT(dedupe_key) DO NOTHING",
        params![dedupe_key, provider_id, kind.as_str(), threshold, title, body, now_utc()],
    )?;
    Ok(changed > 0)
}

pub fn mark_notification_delivered(db: &Database, dedupe_key: &str) -> Result<()> {
    db.connection().execute(
        "UPDATE notification_history SET delivered = 1 WHERE dedupe_key = ?1",
        [dedupe_key],
    )?;
    Ok(())
}

/// Seeds the default alert rules once.
pub fn ensure_default_alerts(db: &Database, thresholds: &[f64]) -> Result<()> {
    let count: i64 = db
        .connection()
        .query_row("SELECT COUNT(*) FROM alert_configurations", [], |r| r.get(0))?;
    if count > 0 {
        return Ok(());
    }
    let now = now_utc();
    let mut map: BTreeMap<String, (AlertKind, Option<f64>)> = BTreeMap::new();
    for t in thresholds {
        map.insert(format!("threshold-{t}"), (AlertKind::Threshold, Some(*t)));
    }
    map.insert("quota-reset".into(), (AlertKind::QuotaReset, None));
    map.insert("provider-disconnected".into(), (AlertKind::ProviderDisconnected, None));
    map.insert("collection-failure".into(), (AlertKind::CollectionFailure, None));
    map.insert("stale-data".into(), (AlertKind::StaleData, None));
    for (id, (kind, threshold)) in map {
        let enabled = !matches!(kind, AlertKind::StaleData);
        db.connection().execute(
            "INSERT OR IGNORE INTO alert_configurations(id, provider_id, kind, threshold, enabled, cooldown_minutes, created_at, updated_at)
             VALUES (?1, NULL, ?2, ?3, ?4, 30, ?5, ?5)",
            params![id, kind.as_str(), threshold, enabled as i64, now],
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Source cursors (incremental file reading)
// ---------------------------------------------------------------------------

pub fn load_cursors(db: &Database) -> Result<BTreeMap<String, FileCursor>> {
    let mut stmt = db.connection().prepare("SELECT path, offset, size, mtime_ms FROM source_cursors")?;
    let rows = stmt.query_map([], |r| {
        Ok(FileCursor { path: r.get(0)?, offset: r.get::<_, i64>(1)? as u64, size: r.get::<_, i64>(2)? as u64, mtime_ms: r.get(3)? })
    })?;
    let mut out = BTreeMap::new();
    for row in rows {
        let c = row?;
        out.insert(c.path.clone(), c);
    }
    Ok(out)
}

pub fn save_cursor(db: &Database, c: &FileCursor) -> Result<()> {
    db.connection().execute(
        "INSERT INTO source_cursors(path, offset, size, mtime_ms, updated_at) VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT(path) DO UPDATE SET offset = excluded.offset, size = excluded.size, mtime_ms = excluded.mtime_ms, updated_at = excluded.updated_at",
        params![c.path, c.offset as i64, c.size as i64, c.mtime_ms, now_utc()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn rec(key: &str, model: &str, provider: &str, ts: &str) -> UsageRecord {
        UsageRecord {
            dedupe_key: key.to_string(),
            tool_id: ToolId::new("opencode"),
            provider_id: ProviderId::new(provider),
            model_id: model.to_string(),
            model_display_name: model.to_string(),
            session_id: Some("s1".into()),
            request_id: Some(key.to_string()),
            project: Some("proj".into()),
            timestamp: ts.to_string(),
            tokens: TokenCounts { input: 100, output: 20, cache_read: 5, cache_write: 1, reasoning: 0 },
            reported_cost_usd: None,
            estimated_cost_usd: Some(0.01),
            via_tool_id: None,
            cost_source: QuotaSource::ApiEquivalentCost,
        }
    }

    #[test]
    fn duplicate_usage_records_are_not_inserted_twice() {
        let db = Database::open_in_memory().unwrap();
        ensure_provider(&db, "anthropic", "Anthropic", "subscription").unwrap();
        let r = rec("k1", "claude-opus-4", "anthropic", "2026-12-25T10:00:00Z");
        assert!(insert_usage_record_counted(&db, &r).unwrap());
        assert!(!insert_usage_record_counted(&db, &r).unwrap());
        let count: i64 = db.connection().query_row("SELECT COUNT(*) FROM usage_records", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        // rollup counted exactly one request
        let requests: i64 = db
            .connection()
            .query_row("SELECT requests FROM daily_rollups WHERE day = '2026-12-25'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(requests, 1);
    }

    #[test]
    fn same_model_id_from_different_providers_stays_separate() {
        let db = Database::open_in_memory().unwrap();
        ensure_provider(&db, "openrouter", "OpenRouter", "api").unwrap();
        ensure_provider(&db, "openai", "OpenAI", "api").unwrap();
        insert_usage_record_counted(&db, &rec("a", "gpt-5", "openrouter", "2026-12-25T10:00:00Z")).unwrap();
        insert_usage_record_counted(&db, &rec("b", "gpt-5", "openai", "2026-12-25T10:01:00Z")).unwrap();
        let models: i64 = db.connection().query_row("SELECT COUNT(*) FROM models", [], |r| r.get(0)).unwrap();
        assert_eq!(models, 2, "provider-qualified model registry keeps both");
    }

    #[test]
    fn session_model_list_merges_without_duplicates() {
        let merged = merge_session_models("[\"claude-opus-4\"]", &["claude-opus-4".into(), "gpt-5".into()]);
        assert_eq!(merged, vec!["claude-opus-4".to_string(), "gpt-5".to_string()]);
        let merged = merge_session_models("not json", &["x".into()]);
        assert_eq!(merged, vec!["x".to_string()]);
    }

    #[test]
    fn session_models_merge_across_upserts() {
        let db = Database::open_in_memory().unwrap();
        let first = UsageSession {
            session_id: "s1".into(),
            tool_id: ToolId::new("claude-code"),
            provider_id: ProviderId::new("anthropic"),
            project: None,
            title: None,
            started_at: Some("2026-12-25T10:00:00Z".into()),
            last_activity_at: Some("2026-12-25T10:00:00Z".into()),
            models: vec!["claude-opus-4-5".into()],
        };
        assert!(upsert_session(&db, &first).unwrap());
        let second = UsageSession {
            models: vec!["claude-sonnet-4-5".into()],
            ..first.clone()
        };
        assert!(!upsert_session(&db, &second).unwrap());
        let json: String = db
            .connection()
            .query_row(
                "SELECT models_json FROM usage_sessions WHERE id = ?1",
                [session_key("claude-code", "s1")],
                |r| r.get(0),
            )
            .unwrap();
        let models: Vec<String> = serde_json::from_str(&json).unwrap();
        assert_eq!(models, vec!["claude-opus-4-5".to_string(), "claude-sonnet-4-5".to_string()]);
    }

    #[test]
    fn quota_reset_detection_rules() {
        let mut q = QuotaRecord {
            provider_id: ProviderId::new("openai-codex"),
            provider_name: "Codex".into(),
            account_id: None,
            plan: Some("plus".into()),
            tool_id: Some(ToolId::new("codex-cli")),
            model_id: None,
            label: "5-hour limit".into(),
            window_type: WindowType::FiveHour,
            window_minutes: Some(300),
            used_percent: Some(3.0),
            remaining_percent: Some(97.0),
            resets_at: Some("2026-12-25T15:00:00Z".into()),
            collected_at: "2026-12-25T12:00:00Z".into(),
            observed_at: Some("2026-12-25T12:00:00Z".into()),
            source: QuotaSource::ProviderReported,
            availability: Availability::Available,
            freshness: DataFreshness::Fresh,
            detail: None,
        };
        // no previous snapshot -> no reset event
        assert!(detect_reset("w", &q, &None).is_none());
        // usage dropped from 80% to 3% -> reset
        let prev = Some((Some("2026-12-25T15:00:00Z".to_string()), Some(80.0)));
        assert!(detect_reset("w", &q, &prev).is_some());
        // same window, slightly higher usage -> no reset
        let prev = Some((Some("2026-12-25T15:00:00Z".to_string()), Some(2.0)));
        assert!(detect_reset("w", &q, &prev).is_none());
        // the reported reset time shifts while the window is running -> no reset
        q.resets_at = Some("2026-12-25T14:59:35Z".into());
        let prev = Some((Some("2026-12-25T15:00:00Z".to_string()), Some(2.0)));
        assert!(detect_reset("w", &q, &prev).is_none());
        q.resets_at = Some("2026-12-25T15:00:20Z".into());
        assert!(detect_reset("w", &q, &prev).is_none());
        // the old reset time has passed and a later one is reported -> reset
        q.resets_at = Some("2026-12-25T20:00:00Z".into());
        q.observed_at = Some("2026-12-25T15:10:00Z".into());
        assert!(detect_reset("w", &q, &prev).is_some());
    }

    #[test]
    fn quota_snapshot_persists_and_records_reset_history() {
        let db = Database::open_in_memory().unwrap();
        ensure_provider(&db, "openai-codex", "OpenAI Codex", "subscription").unwrap();
        let mut q = QuotaRecord {
            provider_id: ProviderId::new("openai-codex"),
            provider_name: "OpenAI Codex".into(),
            account_id: None,
            plan: Some("plus".into()),
            tool_id: Some(ToolId::new("codex-cli")),
            model_id: None,
            label: "Weekly limit".into(),
            window_type: WindowType::Weekly,
            window_minutes: Some(10080),
            used_percent: Some(80.0),
            remaining_percent: Some(20.0),
            resets_at: Some("2026-12-28T00:00:00Z".into()),
            collected_at: "2026-12-25T10:00:00Z".into(),
            observed_at: Some("2026-12-25T10:00:00Z".into()),
            source: QuotaSource::ProviderReported,
            availability: Availability::Available,
            freshness: DataFreshness::Fresh,
            detail: None,
        };
        let (_, ev1) = insert_quota_snapshot(&db, &q).unwrap();
        assert!(ev1.is_none());
        q.used_percent = Some(1.0);
        q.remaining_percent = Some(99.0);
        q.resets_at = Some("2027-01-04T00:00:00Z".into());
        q.collected_at = "2026-12-28T00:05:00Z".into();
        let (_, ev2) = insert_quota_snapshot(&db, &q).unwrap();
        assert!(ev2.is_some());
        let resets: i64 = db.connection().query_row("SELECT COUNT(*) FROM reset_history", [], |r| r.get(0)).unwrap();
        assert_eq!(resets, 1);
        let snaps: i64 = db.connection().query_row("SELECT COUNT(*) FROM quota_snapshots", [], |r| r.get(0)).unwrap();
        assert_eq!(snaps, 2, "quota history is append-only");
    }

    #[test]
    fn ensure_provider_insert_only_never_renames_existing_provider() {
        let db = Database::open_in_memory().unwrap();
        ensure_provider(&db, "anthropic", "Claude Code", "subscription").unwrap();
        ensure_provider_insert_only(&db, "anthropic", "Anthropic", "api").unwrap();
        let name: String = db
            .connection()
            .query_row("SELECT display_name FROM providers WHERE id = 'anthropic'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(name, "Claude Code", "existing provider name is kept");
        ensure_provider_insert_only(&db, "openai", "OpenAI", "api").unwrap();
        let count: i64 = db.connection().query_row("SELECT COUNT(*) FROM providers", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 2, "missing provider row is still inserted");
    }

    #[test]
    fn identical_quota_snapshot_updates_in_place() {
        let db = Database::open_in_memory().unwrap();
        ensure_provider(&db, "openai-codex", "OpenAI Codex", "subscription").unwrap();
        let mut q = QuotaRecord {
            provider_id: ProviderId::new("openai-codex"),
            provider_name: "OpenAI Codex".into(),
            account_id: None,
            plan: Some("plus".into()),
            tool_id: Some(ToolId::new("codex-cli")),
            model_id: None,
            label: "5-hour limit".into(),
            window_type: WindowType::FiveHour,
            window_minutes: Some(300),
            used_percent: Some(42.0),
            remaining_percent: Some(58.0),
            resets_at: Some("2026-12-25T15:00:00Z".into()),
            collected_at: "2026-12-25T10:00:00Z".into(),
            observed_at: Some("2026-12-25T10:00:00Z".into()),
            source: QuotaSource::ProviderReported,
            availability: Availability::Available,
            freshness: DataFreshness::Fresh,
            detail: None,
        };
        assert!(insert_quota_snapshot(&db, &q).unwrap().0);
        // Same observation collected later: refresh in place, no new row.
        q.collected_at = "2026-12-25T10:05:00Z".into();
        q.freshness = DataFreshness::Stale;
        let (inserted, reset) = insert_quota_snapshot(&db, &q).unwrap();
        assert!(!inserted, "identical observation is not appended");
        assert!(reset.is_none());
        let snaps: i64 = db.connection().query_row("SELECT COUNT(*) FROM quota_snapshots", [], |r| r.get(0)).unwrap();
        assert_eq!(snaps, 1);
        let (collected_at, freshness): (String, String) = db
            .connection()
            .query_row("SELECT collected_at, freshness FROM quota_snapshots", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(collected_at, "2026-12-25T10:05:00Z");
        assert_eq!(freshness, "stale");
        // A changed detail is a new observation and gets its own row.
        q.detail = Some("awaiting a new reading".into());
        assert!(insert_quota_snapshot(&db, &q).unwrap().0);
        let snaps: i64 = db.connection().query_row("SELECT COUNT(*) FROM quota_snapshots", [], |r| r.get(0)).unwrap();
        assert_eq!(snaps, 2);
    }

    #[test]
    fn notification_dedupe_prevents_duplicates() {
        let db = Database::open_in_memory().unwrap();
        assert!(record_notification(&db, "anthropic|threshold|75|2026-12-25", Some("anthropic"), AlertKind::Threshold, Some(75.0), "t", "b").unwrap());
        assert!(!record_notification(&db, "anthropic|threshold|75|2026-12-25", Some("anthropic"), AlertKind::Threshold, Some(75.0), "t", "b").unwrap());
    }

    #[test]
    fn cursors_round_trip() {
        let db = Database::open_in_memory().unwrap();
        let c = FileCursor { path: "/tmp/a.jsonl".into(), offset: 42, size: 100, mtime_ms: Some(5) };
        save_cursor(&db, &c).unwrap();
        let loaded = load_cursors(&db).unwrap();
        assert_eq!(loaded.get("/tmp/a.jsonl").unwrap().offset, 42);
    }
}
