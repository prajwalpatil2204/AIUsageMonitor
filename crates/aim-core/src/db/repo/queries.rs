//! Read-side repository: every query the UI needs.
//!
//! All aggregation happens here, in Rust — the React frontend never computes
//! authoritative usage or quota numbers itself.

use crate::db::Database;
use crate::error::Result;
use crate::types::*;
use crate::util_time::{now_utc, parse_ts};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub total_tokens: i64,
    pub reported_cost_usd: f64,
    pub estimated_cost_usd: f64,
    pub first_ts: Option<String>,
    pub last_ts: Option<String>,
}

impl Default for UsageTotals {
    fn default() -> Self {
        UsageTotals {
            requests: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 0,
            reported_cost_usd: 0.0,
            estimated_cost_usd: 0.0,
            first_ts: None,
            last_ts: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsageRow {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub total_tokens: i64,
    pub reported_cost_usd: f64,
    pub estimated_cost_usd: f64,
    pub last_used_at: Option<String>,
    /// Distinct tools this model was used from (e.g. `["opencode","claude-code"]`).
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageRow {
    pub provider_id: String,
    pub display_name: String,
    pub requests: i64,
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub estimated_cost_usd: f64,
    pub reported_cost_usd: f64,
    pub model_count: i64,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeSeriesPoint {
    pub bucket: String,
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub total_tokens: i64,
    pub estimated_cost_usd: f64,
    pub reported_cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSeries {
    pub key: String,
    pub label: String,
    pub provider_id: String,
    pub points: Vec<TimeSeriesPoint>,
    pub total_tokens: i64,
    pub estimated_cost_usd: f64,
}

/// Scope filter shared by the aggregation queries.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsageFilter {
    pub from: Option<String>,
    pub to: Option<String>,
    pub provider_id: Option<String>,
    pub tool_id: Option<String>,
    pub model_id: Option<String>,
    pub session_id: Option<String>,
}

impl UsageFilter {
    fn where_clause(&self) -> (String, Vec<rusqlite::types::Value>) {
        self.where_clause_aliased("")
    }

    /// Same as [`UsageFilter::where_clause`] but prefixes columns with `alias.`
    /// so it can be used in joins.
    fn where_clause_aliased(&self, alias: &str) -> (String, Vec<rusqlite::types::Value>) {
        use rusqlite::types::Value;
        let p = if alias.is_empty() { String::new() } else { format!("{alias}.") };
        let mut parts: Vec<String> = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        if let Some(f) = &self.from {
            parts.push(format!("{p}ts >= ?"));
            args.push(Value::Text(f.clone()));
        }
        if let Some(t) = &self.to {
            parts.push(format!("{p}ts <= ?"));
            args.push(Value::Text(t.clone()));
        }
        if let Some(pr) = &self.provider_id {
            parts.push(format!("{p}provider_id = ?"));
            args.push(Value::Text(pr.clone()));
        }
        if let Some(t) = &self.tool_id {
            parts.push(format!("{p}tool_id = ?"));
            args.push(Value::Text(t.clone()));
        }
        if let Some(m) = &self.model_id {
            parts.push(format!("{p}model_id = ?"));
            args.push(Value::Text(m.clone()));
        }
        if let Some(s) = &self.session_id {
            parts.push(format!("{p}session_id = ?"));
            args.push(Value::Text(s.clone()));
        }
        if parts.is_empty() {
            (String::new(), args)
        } else {
            (format!("WHERE {}", parts.join(" AND ")), args)
        }
    }
}

pub fn usage_totals(db: &Database, filter: &UsageFilter) -> Result<UsageTotals> {
    let (clause, args) = filter.where_clause();
    let sql = format!(
        "SELECT COUNT(*), IFNULL(SUM(input_tokens),0), IFNULL(SUM(output_tokens),0),
                IFNULL(SUM(cache_read_tokens),0), IFNULL(SUM(cache_write_tokens),0), IFNULL(SUM(reasoning_tokens),0),
                IFNULL(SUM(reported_cost_usd),0), IFNULL(SUM(estimated_cost_usd),0), MIN(ts), MAX(ts)
         FROM usage_records {clause}"
    );
    let mut stmt = db.connection().prepare(&sql)?;
    let row = stmt.query_row(rusqlite::params_from_iter(args.iter()), |r| {
        let input: i64 = r.get(1)?;
        let output: i64 = r.get(2)?;
        let cr: i64 = r.get(3)?;
        let cw: i64 = r.get(4)?;
        Ok(UsageTotals {
            requests: r.get(0)?,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            reasoning_tokens: r.get(5)?,
            total_tokens: input + output + cr + cw,
            reported_cost_usd: r.get(6)?,
            estimated_cost_usd: r.get(7)?,
            first_ts: r.get(8)?,
            last_ts: r.get(9)?,
        })
    })?;
    Ok(row)
}

/// Per-model aggregation. Every model stays separate — no "OpenCode" bucket.
pub fn usage_by_model(db: &Database, filter: &UsageFilter) -> Result<Vec<ModelUsageRow>> {
    let (clause, args) = filter.where_clause();
    let sql = format!(
        "SELECT provider_id, model_id, COUNT(*), IFNULL(SUM(input_tokens),0), IFNULL(SUM(output_tokens),0),
                IFNULL(SUM(cache_read_tokens),0), IFNULL(SUM(cache_write_tokens),0), IFNULL(SUM(reasoning_tokens),0),
                IFNULL(SUM(reported_cost_usd),0), IFNULL(SUM(estimated_cost_usd),0), MAX(ts)
         FROM usage_records {clause}
         GROUP BY provider_id, model_id
         ORDER BY (IFNULL(SUM(input_tokens),0) + IFNULL(SUM(output_tokens),0) + IFNULL(SUM(cache_read_tokens),0) + IFNULL(SUM(cache_write_tokens),0)) DESC"
    );
    let mut stmt = db.connection().prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let provider_id: String = r.get(0)?;
        let model_id: String = r.get(1)?;
        let input: i64 = r.get(3)?;
        let output: i64 = r.get(4)?;
        let cr: i64 = r.get(5)?;
        let cw: i64 = r.get(6)?;
        Ok(ModelUsageRow {
            display_name: crate::models::display_name_for(&provider_id, &model_id),
            provider_id,
            model_id,
            requests: r.get(2)?,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            reasoning_tokens: r.get(7)?,
            total_tokens: input + output + cr + cw,
            reported_cost_usd: r.get(8)?,
            estimated_cost_usd: r.get(9)?,
            last_used_at: r.get(10)?,
            tools: Vec::new(),
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        let mut row = row?;
        row.tools = tools_for_model(db, &row.provider_id, &row.model_id)?;
        out.push(row);
    }
    Ok(out)
}

fn tools_for_model(db: &Database, provider_id: &str, model_id: &str) -> Result<Vec<String>> {
    let mut stmt = db
        .connection()
        .prepare("SELECT DISTINCT tool_id FROM usage_records WHERE provider_id = ?1 AND model_id = ?2 ORDER BY tool_id")?;
    let rows = stmt.query_map(params![provider_id, model_id], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn usage_by_provider(db: &Database, filter: &UsageFilter) -> Result<Vec<ProviderUsageRow>> {
    let (clause, args) = filter.where_clause_aliased("u");
    let sql = format!(
        "SELECT u.provider_id, IFNULL(p.display_name, u.provider_id), COUNT(*),
                IFNULL(SUM(u.input_tokens),0), IFNULL(SUM(u.output_tokens),0), IFNULL(SUM(u.cache_read_tokens),0),
                IFNULL(SUM(u.cache_write_tokens),0), IFNULL(SUM(u.estimated_cost_usd),0), IFNULL(SUM(u.reported_cost_usd),0),
                COUNT(DISTINCT u.model_id), MAX(u.ts)
         FROM usage_records u LEFT JOIN providers p ON p.id = u.provider_id
         {clause}
         GROUP BY u.provider_id ORDER BY 4 + 5 + 6 + 7 DESC"
    );
    let mut stmt = db.connection().prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let input: i64 = r.get(3)?;
        let output: i64 = r.get(4)?;
        let cr: i64 = r.get(5)?;
        let cw: i64 = r.get(6)?;
        Ok(ProviderUsageRow {
            provider_id: r.get(0)?,
            display_name: r.get(1)?,
            requests: r.get(2)?,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            total_tokens: input + output + cr + cw,
            estimated_cost_usd: r.get(7)?,
            reported_cost_usd: r.get(8)?,
            model_count: r.get(9)?,
            last_used_at: r.get(10)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Bucketed time series. `bucket` is one of `hour`, `day`, `week`, `month`.
pub fn usage_series(db: &Database, filter: &UsageFilter, bucket: &str) -> Result<Vec<TimeSeriesPoint>> {
    let fmt = match bucket {
        "hour" => "substr(ts, 1, 13)",
        "week" => "strftime('%Y-%W', ts)",
        "month" => "substr(ts, 1, 7)",
        _ => "substr(ts, 1, 10)",
    };
    let (clause, args) = filter.where_clause();
    let sql = format!(
        "SELECT {fmt} AS bucket, COUNT(*), IFNULL(SUM(input_tokens),0), IFNULL(SUM(output_tokens),0),
                IFNULL(SUM(cache_read_tokens),0), IFNULL(SUM(cache_write_tokens),0),
                IFNULL(SUM(estimated_cost_usd),0), IFNULL(SUM(reported_cost_usd),0)
         FROM usage_records {clause} GROUP BY bucket ORDER BY bucket ASC"
    );
    let mut stmt = db.connection().prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let input: i64 = r.get(2)?;
        let output: i64 = r.get(3)?;
        let cr: i64 = r.get(4)?;
        let cw: i64 = r.get(5)?;
        Ok(TimeSeriesPoint {
            bucket: r.get(0)?,
            requests: r.get(1)?,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            total_tokens: input + output + cr + cw,
            estimated_cost_usd: r.get(6)?,
            reported_cost_usd: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Per-model series, used by the stacked charts on the Analytics page.
pub fn usage_series_by_model(db: &Database, filter: &UsageFilter, bucket: &str, limit: usize) -> Result<Vec<ModelSeries>> {
    let models = usage_by_model(db, filter)?;
    let mut out = Vec::new();
    for m in models.into_iter().take(limit.max(1)) {
        let mut f = filter.clone();
        f.provider_id = Some(m.provider_id.clone());
        f.model_id = Some(m.model_id.clone());
        let points = usage_series(db, &f, bucket)?;
        out.push(ModelSeries {
            key: format!("{}|{}", m.provider_id, m.model_id),
            label: m.display_name.clone(),
            provider_id: m.provider_id.clone(),
            total_tokens: m.total_tokens,
            estimated_cost_usd: m.estimated_cost_usd,
            points,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub session_id: String,
    pub tool_id: String,
    pub tool_name: String,
    pub provider_id: String,
    pub project: Option<String>,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub last_activity_at: Option<String>,
    pub models: Vec<String>,
    pub requests: i64,
    pub total_tokens: i64,
    pub estimated_cost_usd: f64,
}

pub fn list_sessions(db: &Database, tool_id: Option<&str>, limit: i64) -> Result<Vec<SessionRow>> {
    let base = "SELECT s.session_id, s.tool_id, IFNULL(t.display_name, s.tool_id), s.provider_id, s.project, s.title,
                       s.started_at, s.last_activity_at, s.models_json,
                       IFNULL(u.requests, 0), IFNULL(u.tokens, 0), IFNULL(u.cost, 0)
                FROM usage_sessions s
                LEFT JOIN ai_tools t ON t.id = s.tool_id
                LEFT JOIN (SELECT session_id, COUNT(*) requests,
                                  SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens) tokens,
                                  SUM(IFNULL(estimated_cost_usd,0)) cost
                           FROM usage_records GROUP BY session_id) u ON u.session_id = s.session_id";
    let sql = match tool_id {
        Some(_) => format!("{base} WHERE s.tool_id = ?1 ORDER BY IFNULL(s.last_activity_at, s.started_at) DESC LIMIT ?2"),
        None => format!("{base} ORDER BY IFNULL(s.last_activity_at, s.started_at) DESC LIMIT ?1"),
    };
    let mut stmt = db.connection().prepare(&sql)?;
    let map = |r: &rusqlite::Row<'_>| -> rusqlite::Result<SessionRow> {
        let models_json: String = r.get(8)?;
        Ok(SessionRow {
            session_id: r.get(0)?,
            tool_id: r.get(1)?,
            tool_name: r.get(2)?,
            provider_id: r.get(3)?,
            project: r.get(4)?,
            title: r.get(5)?,
            started_at: r.get(6)?,
            last_activity_at: r.get(7)?,
            models: serde_json::from_str(&models_json).unwrap_or_default(),
            requests: r.get(9)?,
            total_tokens: r.get(10)?,
            estimated_cost_usd: r.get(11)?,
        })
    };
    let rows = match tool_id {
        Some(t) => stmt.query_map(params![t, limit], map)?,
        None => stmt.query_map(params![limit], map)?,
    };
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Most recent quota snapshot per window, joined with its window definition.
pub fn latest_quotas(db: &Database) -> Result<Vec<QuotaRecord>> {
    let mut stmt = db.connection().prepare(
        "SELECT w.provider_id, IFNULL(p.display_name, w.provider_id), w.account_id, w.tool_id, w.model_key, w.label,
                w.window_type, w.window_minutes, s.used_percent, s.remaining_percent, s.resets_at, s.observed_at,
                s.collected_at, s.source, s.availability, s.freshness, s.plan, s.detail
         FROM quota_windows w
         JOIN quota_snapshots s ON s.id = (
             SELECT id FROM quota_snapshots WHERE window_id = w.id ORDER BY collected_at DESC, id DESC LIMIT 1)
         LEFT JOIN providers p ON p.id = w.provider_id
         ORDER BY w.provider_id, w.label",
    )?;
    let rows = stmt.query_map([], |r| {
        let provider_id: String = r.get(0)?;
        let model_key: Option<String> = r.get(4)?;
        let window_type: String = r.get(6)?;
        let source: String = r.get(13)?;
        let availability: String = r.get(14)?;
        let freshness: String = r.get(15)?;
        Ok(QuotaRecord {
            provider_id: ProviderId::new(provider_id),
            provider_name: r.get(1)?,
            account_id: r.get(2)?,
            plan: r.get(16)?,
            tool_id: r.get::<_, Option<String>>(3)?.map(ToolId::new),
            model_id: model_key.map(|k| k.splitn(2, '|').nth(1).unwrap_or(&k).to_string()),
            label: r.get(5)?,
            window_type: WindowType::parse(&window_type),
            window_minutes: r.get(7)?,
            used_percent: r.get(8)?,
            remaining_percent: r.get(9)?,
            resets_at: r.get(10)?,
            collected_at: r.get(12)?,
            observed_at: r.get(11)?,
            source: QuotaSource::parse(&source),
            availability: Availability::parse(&availability),
            freshness: match freshness.as_str() {
                "fresh" => DataFreshness::Fresh,
                "stale" => DataFreshness::Stale,
                _ => DataFreshness::Unknown,
            },
            detail: r.get(17)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    // When a provider has at least one real provider-reported snapshot, drop
    // any "unavailable" placeholder rows for that provider: otherwise a stale
    // placeholder (for example from an earlier collection before the provider
    // started reporting) would sit next to the real numbers. Providers without
    // any reported snapshot keep their placeholder. SQL order is preserved.
    let reported: HashSet<String> = out
        .iter()
        .filter(|r| r.source == QuotaSource::ProviderReported)
        .map(|r| r.provider_id.as_str().to_string())
        .collect();
    out.retain(|r| {
        !(r.source == QuotaSource::Unavailable && reported.contains(r.provider_id.as_str()))
    });
    Ok(out)
}

/// Historical quota snapshots for one provider (drives the quota history chart).
pub fn quota_history(db: &Database, provider_id: Option<&str>, window_label: Option<&str>, limit: i64) -> Result<Vec<QuotaRecord>> {
    let mut sql = String::from(
        "SELECT w.provider_id, IFNULL(p.display_name, w.provider_id), w.account_id, w.tool_id, w.model_key, w.label,
                w.window_type, w.window_minutes, s.used_percent, s.remaining_percent, s.resets_at, s.observed_at,
                s.collected_at, s.source, s.availability, s.freshness, s.plan, s.detail
         FROM quota_snapshots s
         JOIN quota_windows w ON w.id = s.window_id
         LEFT JOIN providers p ON p.id = w.provider_id WHERE 1=1",
    );
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(p) = provider_id {
        sql.push_str(" AND w.provider_id = ?");
        args.push(rusqlite::types::Value::Text(p.to_string()));
    }
    if let Some(l) = window_label {
        sql.push_str(" AND w.label = ?");
        args.push(rusqlite::types::Value::Text(l.to_string()));
    }
    sql.push_str(" ORDER BY s.collected_at DESC LIMIT ?");
    args.push(rusqlite::types::Value::Integer(limit));
    let mut stmt = db.connection().prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let model_key: Option<String> = r.get(4)?;
        let window_type: String = r.get(6)?;
        let source: String = r.get(13)?;
        let availability: String = r.get(14)?;
        let freshness: String = r.get(15)?;
        Ok(QuotaRecord {
            provider_id: ProviderId::new(r.get::<_, String>(0)?),
            provider_name: r.get(1)?,
            account_id: r.get(2)?,
            plan: r.get(16)?,
            tool_id: r.get::<_, Option<String>>(3)?.map(ToolId::new),
            model_id: model_key.map(|k| k.splitn(2, '|').nth(1).unwrap_or(&k).to_string()),
            label: r.get(5)?,
            window_type: WindowType::parse(&window_type),
            window_minutes: r.get(7)?,
            used_percent: r.get(8)?,
            remaining_percent: r.get(9)?,
            resets_at: r.get(10)?,
            collected_at: r.get(12)?,
            observed_at: r.get(11)?,
            source: QuotaSource::parse(&source),
            availability: Availability::parse(&availability),
            freshness: match freshness.as_str() {
                "fresh" => DataFreshness::Fresh,
                "stale" => DataFreshness::Stale,
                _ => DataFreshness::Unknown,
            },
            detail: r.get(17)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationRow {
    pub provider_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub state: String,
    pub detected: bool,
    pub plan: Option<String>,
    pub account_label: Option<String>,
    pub sources: Vec<String>,
    pub message: Option<String>,
    pub last_success_at: Option<String>,
    pub last_attempt_at: Option<String>,
    pub last_error: Option<String>,
    pub config_json: String,
    pub secret_ref: Option<String>,
}

pub fn list_integrations(db: &Database) -> Result<Vec<IntegrationRow>> {
    let mut stmt = db.connection().prepare(
        "SELECT c.provider_id, IFNULL(p.display_name, c.provider_id), c.enabled, c.state, c.detected, c.plan,
                c.account_label, c.sources_json, c.message, c.last_success_at, c.last_attempt_at, c.last_error,
                c.config_json, c.secret_ref
         FROM integration_configurations c LEFT JOIN providers p ON p.id = c.provider_id
         ORDER BY c.provider_id",
    )?;
    let rows = stmt.query_map([], |r| {
        let sources: String = r.get(7)?;
        Ok(IntegrationRow {
            provider_id: r.get(0)?,
            display_name: r.get(1)?,
            enabled: r.get::<_, i64>(2)? != 0,
            state: r.get(3)?,
            detected: r.get::<_, i64>(4)? != 0,
            plan: r.get(5)?,
            account_label: r.get(6)?,
            sources: serde_json::from_str(&sources).unwrap_or_default(),
            message: r.get(8)?,
            last_success_at: r.get(9)?,
            last_attempt_at: r.get(10)?,
            last_error: r.get(11)?,
            config_json: r.get(12)?,
            secret_ref: r.get(13)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncHistoryRow {
    pub id: i64,
    pub provider_id: String,
    pub trigger: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub ok: bool,
    pub records_added: i64,
    pub quotas_added: i64,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
}

pub fn recent_syncs(db: &Database, limit: i64) -> Result<Vec<SyncHistoryRow>> {
    let mut stmt = db.connection().prepare(
        "SELECT id, provider_id, trigger, started_at, finished_at, ok, records_added, quotas_added, duration_ms, error
         FROM sync_history ORDER BY started_at DESC, id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |r| {
        Ok(SyncHistoryRow {
            id: r.get(0)?,
            provider_id: r.get(1)?,
            trigger: r.get(2)?,
            started_at: r.get(3)?,
            finished_at: r.get(4)?,
            ok: r.get::<_, i64>(5)? != 0,
            records_added: r.get(6)?,
            quotas_added: r.get(7)?,
            duration_ms: r.get(8)?,
            error: r.get(9)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationRow {
    pub id: i64,
    pub dedupe_key: String,
    pub provider_id: Option<String>,
    pub kind: String,
    pub threshold: Option<f64>,
    pub title: String,
    pub body: String,
    pub created_at: String,
    pub delivered: bool,
    pub read_at: Option<String>,
}

pub fn recent_notifications(db: &Database, limit: i64) -> Result<Vec<NotificationRow>> {
    let mut stmt = db.connection().prepare(
        "SELECT id, dedupe_key, provider_id, kind, threshold, title, body, created_at, delivered, read_at
         FROM notification_history ORDER BY created_at DESC, id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |r| {
        Ok(NotificationRow {
            id: r.get(0)?,
            dedupe_key: r.get(1)?,
            provider_id: r.get(2)?,
            kind: r.get(3)?,
            threshold: r.get(4)?,
            title: r.get(5)?,
            body: r.get(6)?,
            created_at: r.get(7)?,
            delivered: r.get::<_, i64>(8)? != 0,
            read_at: r.get(9)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertConfigRow {
    pub id: String,
    pub provider_id: Option<String>,
    pub kind: String,
    pub threshold: Option<f64>,
    pub enabled: bool,
    pub cooldown_minutes: i64,
}

pub fn list_alert_configs(db: &Database) -> Result<Vec<AlertConfigRow>> {
    let mut stmt = db.connection().prepare(
        "SELECT id, provider_id, kind, threshold, enabled, cooldown_minutes FROM alert_configurations ORDER BY kind, threshold",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(AlertConfigRow {
            id: r.get(0)?,
            provider_id: r.get(1)?,
            kind: r.get(2)?,
            threshold: r.get(3)?,
            enabled: r.get::<_, i64>(4)? != 0,
            cooldown_minutes: r.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn upsert_alert_config(db: &Database, cfg: &AlertConfigRow) -> Result<()> {
    let now = now_utc();
    db.connection().execute(
        "INSERT INTO alert_configurations(id, provider_id, kind, threshold, enabled, cooldown_minutes, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?7)
         ON CONFLICT(id) DO UPDATE SET enabled = excluded.enabled, cooldown_minutes = excluded.cooldown_minutes,
             threshold = excluded.threshold, updated_at = excluded.updated_at",
        params![cfg.id, cfg.provider_id, cfg.kind, cfg.threshold, cfg.enabled as i64, cfg.cooldown_minutes, now],
    )?;
    Ok(())
}

pub fn delete_alert_config(db: &Database, id: &str) -> Result<()> {
    db.connection().execute("DELETE FROM alert_configurations WHERE id = ?1", [id])?;
    Ok(())
}

/// Reset history for one provider, newest first.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetHistoryRow {
    pub provider_id: String,
    pub label: String,
    pub previous_resets_at: Option<String>,
    pub new_resets_at: Option<String>,
    pub used_before: Option<f64>,
    pub detected_at: String,
}

pub fn reset_history(db: &Database, provider_id: Option<&str>, limit: i64) -> Result<Vec<ResetHistoryRow>> {
    let sql = "SELECT r.provider_id, IFNULL(w.label, ''), r.previous_resets_at, r.new_resets_at, r.used_before, r.detected_at
               FROM reset_history r LEFT JOIN quota_windows w ON w.id = r.window_id";
    let mut out = Vec::new();
    match provider_id {
        Some(p) => {
            let mut stmt = db.connection().prepare(&format!("{sql} WHERE r.provider_id = ?1 ORDER BY r.detected_at DESC LIMIT ?2"))?;
            let rows = stmt.query_map(params![p, limit], map_reset_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        None => {
            let mut stmt = db.connection().prepare(&format!("{sql} ORDER BY r.detected_at DESC LIMIT ?1"))?;
            let rows = stmt.query_map(params![limit], map_reset_row)?;
            for r in rows {
                out.push(r?);
            }
        }
    }
    Ok(out)
}

fn map_reset_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ResetHistoryRow> {
    Ok(ResetHistoryRow {
        provider_id: r.get(0)?,
        label: r.get(1)?,
        previous_resets_at: r.get(2)?,
        new_resets_at: r.get(3)?,
        used_before: r.get(4)?,
        detected_at: r.get(5)?,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredModel {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub first_seen_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub requests: i64,
    pub total_tokens: i64,
}

/// Every model ever seen in real usage data — historical models remain listed
/// even after they disappear from a provider's current configuration.
pub fn list_models(db: &Database) -> Result<Vec<RegisteredModel>> {
    let mut stmt = db.connection().prepare(
        "SELECT m.provider_id, m.model_id, m.display_name, m.first_seen_at, m.last_seen_at,
                IFNULL(u.requests, 0), IFNULL(u.tokens, 0)
         FROM models m
         LEFT JOIN (SELECT provider_id, model_id, COUNT(*) requests,
                           SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens) tokens
                    FROM usage_records GROUP BY provider_id, model_id) u
           ON u.provider_id = m.provider_id AND u.model_id = m.model_id
         ORDER BY IFNULL(u.tokens, 0) DESC, m.model_id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(RegisteredModel {
            provider_id: r.get(0)?,
            model_id: r.get(1)?,
            display_name: r.get(2)?,
            first_seen_at: r.get(3)?,
            last_seen_at: r.get(4)?,
            requests: r.get(5)?,
            total_tokens: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Applies the retention policy. Only removes history when the user configured
/// a non-zero retention window.
pub fn apply_retention(db: &Database, retention: &crate::settings::RetentionSettings) -> Result<(usize, usize, usize)> {
    let mut usage_deleted = 0;
    let mut quota_deleted = 0;
    let mut history_deleted = 0;
    if retention.usage_days > 0 {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(retention.usage_days)).to_rfc3339();
        usage_deleted = db.connection().execute("DELETE FROM usage_records WHERE ts < ?1", [cutoff])?;
    }
    if retention.quota_days > 0 {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(retention.quota_days)).to_rfc3339();
        quota_deleted = db.connection().execute("DELETE FROM quota_snapshots WHERE collected_at < ?1", [cutoff])?;
    }
    if retention.history_days > 0 {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(retention.history_days)).to_rfc3339();
        history_deleted = db.connection().execute("DELETE FROM sync_history WHERE started_at < ?1", [cutoff.clone()])?;
        history_deleted += db.connection().execute("DELETE FROM notification_history WHERE created_at < ?1", [cutoff])?;
    }
    Ok((usage_deleted, quota_deleted, history_deleted))
}

/// Parses `from`/`to` into a filter covering the last `days` days.
pub fn filter_last_days(days: i64) -> UsageFilter {
    let now = chrono::Utc::now();
    let from = (now - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    UsageFilter { from: Some(from), ..Default::default() }
}

/// Guard used by callers that accept a user-supplied range.
pub fn sanitize_filter(mut f: UsageFilter) -> UsageFilter {
    if let Some(from) = &f.from {
        if parse_ts(from).is_none() {
            f.from = None;
        }
    }
    if let Some(to) = &f.to {
        if parse_ts(to).is_none() {
            f.to = None;
        }
    }
    f
}

/// Latest successful collection timestamp across providers.
pub fn last_collection_at(db: &Database) -> Result<Option<String>> {
    let v: Option<String> = db
        .connection()
        .query_row("SELECT MAX(last_success_at) FROM integration_configurations", [], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo;
    use crate::db::Database;
    use std::cell::RefCell;

    thread_local! {
        static SEED_BUCKET_DAY_3: RefCell<Option<String>> = const { RefCell::new(None) };
        static SEED_BUCKET_DAY_2: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    fn seed(db: &Database) {
        repo::ensure_provider(db, "anthropic", "Anthropic", "subscription").unwrap();
        repo::ensure_provider(db, "openrouter", "OpenRouter", "api").unwrap();
        let mk = |key: &str, provider: &str, model: &str, tool: &str, ts: &str, tokens: i64, cost: f64| UsageRecord {
            dedupe_key: key.into(),
            tool_id: ToolId::new(tool),
            provider_id: ProviderId::new(provider),
            model_id: model.into(),
            model_display_name: model.into(),
            session_id: Some("sess-1".into()),
            request_id: Some(key.into()),
            project: Some("demo".into()),
            timestamp: ts.into(),
            tokens: TokenCounts { input: tokens, output: tokens / 2, cache_read: 0, cache_write: 0, reasoning: 0 },
            reported_cost_usd: None,
            estimated_cost_usd: Some(cost),
            cost_source: QuotaSource::ApiEquivalentCost,
        };
        // Dates are relative to today so retention/filters stay valid whenever
        // the suite runs: one row three days back, three rows two days back.
        let day = |days_ago: u32, h: u32| {
            (chrono::Utc::now().date_naive() - chrono::Days::new(days_ago as u64))
                .and_hms_opt(h, 0, 0)
                .unwrap()
                .and_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        let day_str = |days_ago: u32| (chrono::Utc::now().date_naive() - chrono::Days::new(days_ago as u64)).to_string();
        repo::insert_usage_record_counted(db, &mk("k1", "anthropic", "claude-opus-4-5", "claude-code", &day(3, 10), 1000, 0.10)).unwrap();
        repo::insert_usage_record_counted(db, &mk("k2", "anthropic", "claude-sonnet-4-5", "claude-code", &day(2, 10), 500, 0.02)).unwrap();
        repo::insert_usage_record_counted(db, &mk("k3", "openrouter", "deepseek/deepseek-v3", "opencode", &day(2, 11), 2000, 0.01)).unwrap();
        repo::insert_usage_record_counted(db, &mk("k4", "openrouter", "qwen/qwen3-coder", "opencode", &day(2, 12), 300, 0.005)).unwrap();
        // Expose the expected bucket labels to tests that assert on the series.
        SEED_BUCKET_DAY_3.with(|c| *c.borrow_mut() = Some(day_str(3)));
        SEED_BUCKET_DAY_2.with(|c| *c.borrow_mut() = Some(day_str(2)));
    }

    #[test]
    fn aggregates_by_model_without_merging_providers() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let rows = usage_by_model(&db, &UsageFilter::default()).unwrap();
        assert_eq!(rows.len(), 4);
        let deepseek = rows.iter().find(|r| r.model_id == "deepseek/deepseek-v3").unwrap();
        assert_eq!(deepseek.provider_id, "openrouter");
        assert_eq!(deepseek.tools, vec!["opencode".to_string()]);
        // biggest token consumer first
        assert_eq!(rows[0].model_id, "deepseek/deepseek-v3");
    }

    #[test]
    fn filters_by_provider_and_tool() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let only_oc = usage_by_model(&db, &UsageFilter { tool_id: Some("opencode".into()), ..Default::default() }).unwrap();
        assert_eq!(only_oc.len(), 2);
        let only_anthropic = usage_by_model(&db, &UsageFilter { provider_id: Some("anthropic".into()), ..Default::default() }).unwrap();
        assert_eq!(only_anthropic.len(), 2);
    }

    #[test]
    fn totals_and_series() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let totals = usage_totals(&db, &UsageFilter::default()).unwrap();
        assert_eq!(totals.requests, 4);
        assert_eq!(totals.input_tokens, 3800);
        assert!((totals.estimated_cost_usd - 0.135).abs() < 1e-9);
        let series = usage_series(&db, &UsageFilter::default(), "day").unwrap();
        assert_eq!(series.len(), 2);
        let day3 = SEED_BUCKET_DAY_3.with(|c| c.borrow().clone().unwrap());
        let day2 = SEED_BUCKET_DAY_2.with(|c| c.borrow().clone().unwrap());
        assert_eq!(series[0].bucket, day3);
        assert_eq!(series[0].requests, 1);
        assert_eq!(series[1].bucket, day2);
        assert_eq!(series[1].requests, 3);
    }

    #[test]
    fn provider_rows_count_models_separately() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let rows = usage_by_provider(&db, &UsageFilter::default()).unwrap();
        assert_eq!(rows.len(), 2);
        let or = rows.iter().find(|r| r.provider_id == "openrouter").unwrap();
        assert_eq!(or.model_count, 2);
    }

    #[test]
    fn retention_zero_deletes_nothing() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let deleted = apply_retention(&db, &crate::settings::RetentionSettings::default()).unwrap();
        assert_eq!(deleted.0, 0, "usage retention defaults to keep forever");
        let count: i64 = db.connection().query_row("SELECT COUNT(*) FROM usage_records", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 4);
    }

    #[test]
    fn retention_when_configured_removes_old_rows() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let cfg = crate::settings::RetentionSettings { usage_days: 1, quota_days: 0, history_days: 0 };
        let (usage_deleted, _, _) = apply_retention(&db, &cfg).unwrap();
        assert_eq!(usage_deleted, 4, "seeded rows are from 2026-12-24/25, older than 1 day relative to now");
    }

    #[test]
    fn model_registry_keeps_removed_models() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let models = list_models(&db).unwrap();
        assert_eq!(models.len(), 4);
        assert!(models.iter().any(|m| m.model_id == "claude-opus-4-5"));
    }

    #[test]
    fn latest_quotas_drops_unavailable_placeholder_when_provider_reports_quota() {
        use crate::quota::{provider_reported_quota, unavailable_quota};
        use chrono::{TimeZone, Utc};

        let db = Database::open_in_memory().unwrap();
        repo::ensure_provider(&db, "codex", "Codex", "subscription").unwrap();
        repo::ensure_provider(&db, "claude", "Claude", "subscription").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();

        // Provider with real data: a provider-reported window plus a stale
        // "unavailable" placeholder window stored by an earlier collection.
        let reported = provider_reported_quota(
            "codex",
            "Codex",
            Some("codex-cli"),
            Some("ChatGPT Plus"),
            "5-hour limit",
            WindowType::FiveHour,
            Some(300),
            42.0,
            None,
            None,
            None,
            now,
        );
        repo::insert_quota_snapshot(&db, &reported).unwrap();
        let placeholder = unavailable_quota(
            "codex",
            "Codex",
            Some("codex-cli"),
            "Session usage",
            WindowType::Session,
            "Codex has not written a rate-limit snapshot yet",
            now,
        );
        repo::insert_quota_snapshot(&db, &placeholder).unwrap();
        // Provider with no reported snapshot at all keeps its placeholder.
        let other_placeholder = unavailable_quota(
            "claude",
            "Claude",
            Some("claude-code"),
            "Session usage",
            WindowType::Session,
            "No quota source",
            now,
        );
        repo::insert_quota_snapshot(&db, &other_placeholder).unwrap();

        let rows = latest_quotas(&db).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            !rows.iter().any(|r| r.provider_id.as_str() == "codex" && r.source == QuotaSource::Unavailable),
            "the placeholder row for a provider with reported quota is dropped"
        );
        assert!(rows.iter().any(|r| r.provider_id.as_str() == "codex" && r.source == QuotaSource::ProviderReported));
        assert!(rows.iter().any(|r| r.provider_id.as_str() == "claude" && r.source == QuotaSource::Unavailable));
        // The SQL order (provider_id, label) is preserved.
        assert_eq!(rows[0].provider_id.as_str(), "claude");
        assert_eq!(rows[1].provider_id.as_str(), "codex");
    }
}
