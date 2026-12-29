//! Usage engine: normalisation, persistence and aggregation of collected
//! usage records.
//!
//! Every record that enters the database passes through [`enrich`], which asks
//! the cost engine for an API-equivalent estimate (clearly labelled) unless the
//! tool reported its own cost. Aggregations used by the dashboard, the OpenCode
//! views and the analytics page are implemented here so the interface
//! never derives authoritative numbers.

use crate::db::repo::queries::{self, ModelUsageRow, ProviderUsageRow, SessionRow, TimeSeriesPoint, UsageFilter, UsageTotals};
use crate::db::Database;
use crate::error::Result;
use crate::pricing;
use crate::quota::{add_forecasts, build_overview, ProviderQuotaBlock};
use crate::types::*;
use chrono::TimeZone;
use serde::{Deserialize, Serialize};

/// Fills in the estimated cost of a record when the tool did not report one.
pub fn enrich(db: &Database, record: &mut UsageRecord) -> Result<()> {
    if record.estimated_cost_usd.is_some() && record.reported_cost_usd.is_some() {
        return Ok(());
    }
    let estimate = pricing::estimate_cost(
        db,
        record.provider_id.as_str(),
        &record.model_id,
        &record.tokens,
        record.reported_cost_usd,
        Some(&record.timestamp),
    )?;
    record.estimated_cost_usd = estimate.cost_usd;
    record.cost_source = estimate.source;
    Ok(())
}

/// Aggregated summary used by the Dashboard page.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSummary {
    pub generated_at: String,
    pub today: UsageTotals,
    pub last_7_days: UsageTotals,
    pub last_30_days: UsageTotals,
    pub all_time: UsageTotals,
    pub top_models_7d: Vec<ModelUsageRow>,
    pub providers_7d: Vec<ProviderUsageRow>,
    pub series_14d: Vec<TimeSeriesPoint>,
    pub active_sessions_24h: i64,
    pub tracked_models: i64,
    pub tracked_providers: i64,
    pub last_collection_at: Option<String>,
    pub cost_disclaimer: String,
}

fn iso(d: chrono::DateTime<chrono::Utc>) -> String {
    d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// "Today" starts at the user's local midnight, not at midnight UTC.
fn start_of_today() -> String {
    let start = chrono::Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|midnight| chrono::Local.from_local_datetime(&midnight).earliest())
        .map(|midnight| midnight.with_timezone(&chrono::Utc))
        .unwrap_or(chrono::Utc::now() - chrono::Duration::hours(24));
    iso(start)
}

/// Minutes over which the current pace is measured.
const PACE_MINUTES: i64 = 5;

/// Tokens an integration uses per minute at the moment.
pub fn tokens_per_minute(db: &Database, integration_id: &str) -> Result<i64> {
    let from = iso(chrono::Utc::now() - chrono::Duration::minutes(PACE_MINUTES));
    let (provider_id, tool_id) = crate::providers::usage_scope(integration_id);
    let filter = UsageFilter { from: Some(from), provider_id, tool_id, ..Default::default() };
    Ok(queries::usage_totals(db, &filter)?.total_tokens / PACE_MINUTES)
}

/// Tokens in a few characters, like "42.4M".
pub fn short_tokens(n: i64) -> String {
    let v = n as f64;
    match n.unsigned_abs() {
        0..=999 => n.to_string(),
        1_000..=9_999 => format!("{:.1}K", v / 1e3),
        10_000..=999_999 => format!("{:.0}K", v / 1e3),
        1_000_000..=9_999_999 => format!("{:.2}M", v / 1e6),
        10_000_000..=999_999_999 => format!("{:.1}M", v / 1e6),
        _ => format!("{:.2}B", v / 1e9),
    }
}

/// Tokens an integration used today.
pub fn tokens_today(db: &Database, integration_id: &str) -> Result<i64> {
    let (provider_id, tool_id) = crate::providers::usage_scope(integration_id);
    let filter = UsageFilter { from: Some(start_of_today()), provider_id, tool_id, ..Default::default() };
    Ok(queries::usage_totals(db, &filter)?.total_tokens)
}

pub fn dashboard_summary(db: &Database) -> Result<DashboardSummary> {
    let now = chrono::Utc::now();
    let today = queries::usage_totals(db, &UsageFilter { from: Some(start_of_today()), ..Default::default() })?;
    let last_7 = queries::usage_totals(db, &queries::filter_last_days(7))?;
    let last_30 = queries::usage_totals(db, &queries::filter_last_days(30))?;
    let all_time = queries::usage_totals(db, &UsageFilter::default())?;
    let top_models = queries::usage_by_model(db, &queries::filter_last_days(7))?;
    let providers = queries::usage_by_provider(db, &queries::filter_last_days(7))?;
    let series = queries::usage_series(db, &queries::filter_last_days(14), "day")?;
    let sessions = queries::list_sessions(db, None, 200)?;
    let day_ago = iso(now - chrono::Duration::days(1));
    let active_sessions_24h = sessions
        .iter()
        .filter(|s| s.requests > 0 && s.last_activity_at.as_deref().map(|t| t >= day_ago.as_str()).unwrap_or(false))
        .count() as i64;
    let models = queries::list_models(db)?;
    let provider_rows = queries::usage_by_provider(db, &UsageFilter::default())?;

    Ok(DashboardSummary {
        generated_at: crate::util_time::now_utc(),
        today,
        last_7_days: last_7,
        last_30_days: last_30,
        all_time,
        top_models_7d: top_models.into_iter().take(6).collect(),
        providers_7d: providers,
        series_14d: series,
        active_sessions_24h,
        tracked_models: models.len() as i64,
        tracked_providers: provider_rows.len() as i64,
        last_collection_at: queries::last_collection_at(db)?,
        cost_disclaimer:
            "Cost figures are API-equivalent estimates computed from list prices — they are not your subscription bill. \
             Where a tool reported its own cost (OpenCode, Cursor Admin API, GitHub billing), that value is used instead."
                .to_string(),
    })
}

/// The three mandatory OpenCode views, computed independently.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeOverview {
    pub generated_at: String,
    pub overall: UsageTotals,
    pub last_7_days: UsageTotals,
    pub providers: Vec<ProviderUsageRow>,
    pub models: Vec<ModelUsageRow>,
    pub sessions: Vec<SessionRow>,
    pub series: Vec<TimeSeriesPoint>,
    /// Requests in the selected range that OpenCode made through Claude Code.
    /// They are included above and also listed under Claude Code.
    pub shared_with_claude_code: i64,
    /// Limits of the providers OpenCode used, evaluated against the current
    /// time. A limit belongs to the *provider*, not to an individual model.
    pub provider_quotas: Vec<ProviderQuotaBlock>,
    pub quota_note: String,
    pub model_change_sessions: Vec<SessionModelHistory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelHistory {
    pub session_id: String,
    pub project: Option<String>,
    pub models: Vec<String>,
    pub last_activity_at: Option<String>,
}

pub fn opencode_overview(db: &Database, days: i64, stale_after_secs: i64) -> Result<OpenCodeOverview> {
    let now = chrono::Utc::now();
    let iso = |d: chrono::DateTime<chrono::Utc>| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let base = UsageFilter { tool_id: Some(ToolId::OPENCODE.to_string()), ..Default::default() };
    let overall = queries::usage_totals(db, &base)?;
    let filter_window = UsageFilter {
        tool_id: Some(ToolId::OPENCODE.to_string()),
        from: Some(iso(now - chrono::Duration::days(days.clamp(1, 3650)))),
        ..Default::default()
    };
    let last_7 = queries::usage_totals(db, &filter_window)?;
    let providers = queries::usage_by_provider(db, &filter_window)?;
    let models = queries::usage_by_model(db, &filter_window)?;
    let sessions = queries::list_sessions(db, Some(ToolId::OPENCODE), 100)?;
    let series = queries::usage_series(db, &filter_window, "day")?;

    // Provider-level quota for the providers OpenCode ever used, whatever range
    // is selected: quota is a current state, not history.
    let used_providers: Vec<String> =
        queries::usage_by_provider(db, &base)?.into_iter().map(|p| p.provider_id).collect();
    let all_quotas = queries::latest_quotas(db)?;
    let used_quotas: Vec<QuotaRecord> = all_quotas
        .into_iter()
        .filter(|q| {
            let id = q.provider_id.as_str();
            id == ProviderId::OPENCODE || used_providers.iter().any(|p| p == id)
        })
        .collect();
    let mut provider_quotas = build_overview(used_quotas, now, stale_after_secs).providers;
    add_forecasts(db, provider_quotas.iter_mut().flat_map(|p| &mut p.quotas), now)?;

    let window_from = filter_window.from.clone().unwrap_or_default();
    let shared_with_claude_code: i64 = db.connection().query_row(
        "SELECT COUNT(*) FROM usage_records WHERE tool_id = ?1 AND via_tool_id = ?2 AND ts >= ?3",
        [ToolId::CLAUDE_CODE, ToolId::OPENCODE, window_from.as_str()],
        |r| r.get(0),
    )?;

    let model_change_sessions: Vec<SessionModelHistory> = sessions
        .iter()
        .filter(|s| s.models.len() > 1)
        .map(|s| SessionModelHistory {
            session_id: s.session_id.clone(),
            project: s.project.clone(),
            models: s.models.clone(),
            last_activity_at: s.last_activity_at.clone(),
        })
        .collect();

    Ok(OpenCodeOverview {
        generated_at: crate::util_time::now_utc(),
        overall,
        last_7_days: last_7,
        providers,
        models,
        sessions,
        series,
        shared_with_claude_code,
        provider_quotas,
        quota_note:
            "Limits are set per provider, not per model. Only figures a provider actually reported are shown, \
             so a provider without a percentage here does not tell this computer how much is left."
                .to_string(),
        model_change_sessions,
    })
}

/// Model directory used by the Models page: every model ever seen, with its
/// lifetime totals — models removed from a provider's current configuration
/// remain listed.
pub fn model_directory(db: &Database, filter: &UsageFilter) -> Result<Vec<ModelDirectoryEntry>> {
    let registered = queries::list_models(db)?;
    let usage = queries::usage_by_model(db, filter)?;
    let mut out: Vec<ModelDirectoryEntry> = Vec::new();
    for m in registered {
        let stats = usage.iter().find(|u| u.provider_id == m.provider_id && u.model_id == m.model_id);
        out.push(ModelDirectoryEntry {
            provider_id: m.provider_id.clone(),
            provider_display_name: crate::models::provider_display_name(&m.provider_id),
            model_id: m.model_id.clone(),
            display_name: m.display_name.clone(),
            family: crate::models::family_of(&m.model_id),
            first_seen_at: m.first_seen_at.clone(),
            last_seen_at: m.last_seen_at.clone(),
            requests: stats.map(|s| s.requests).unwrap_or(0),
            total_tokens: stats.map(|s| s.total_tokens).unwrap_or(m.total_tokens),
            input_tokens: stats.map(|s| s.input_tokens).unwrap_or(0),
            output_tokens: stats.map(|s| s.output_tokens).unwrap_or(0),
            cache_read_tokens: stats.map(|s| s.cache_read_tokens).unwrap_or(0),
            cache_write_tokens: stats.map(|s| s.cache_write_tokens).unwrap_or(0),
            estimated_cost_usd: stats.map(|s| s.estimated_cost_usd).unwrap_or(0.0),
            reported_cost_usd: stats.map(|s| s.reported_cost_usd).unwrap_or(0.0),
            tools: stats.map(|s| s.tools.clone()).unwrap_or_default(),
            has_price: pricing::resolve_price(db, &m.provider_id, &m.model_id, None)?.is_some(),
            unpriced_requests: stats.map(|s| s.unpriced_requests).unwrap_or(0),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDirectoryEntry {
    pub provider_id: String,
    pub provider_display_name: String,
    pub model_id: String,
    pub display_name: String,
    pub family: String,
    pub first_seen_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub requests: i64,
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub estimated_cost_usd: f64,
    pub reported_cost_usd: f64,
    pub tools: Vec<String>,
    pub has_price: bool,
    pub unpriced_requests: i64,
}

/// Session detail with per-model breakdown (used by the Sessions page).
pub fn session_detail(db: &Database, session_id: &str) -> Result<SessionDetail> {
    let records = queries::usage_by_model(db, &UsageFilter { session_id: Some(session_id.to_string()), ..Default::default() })?;
    let totals = queries::usage_totals(db, &UsageFilter { session_id: Some(session_id.to_string()), ..Default::default() })?;
    let sessions = queries::list_sessions(db, None, 500)?;
    let session = sessions.into_iter().find(|s| s.session_id == session_id);
    Ok(SessionDetail {
        session_id: session_id.to_string(),
        session,
        totals,
        models: records,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetail {
    pub session_id: String,
    pub session: Option<SessionRow>,
    pub totals: UsageTotals,
    pub models: Vec<ModelUsageRow>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo;
    use crate::db::Database;

    fn rec(key: &str, tool: &str, provider: &str, model: &str, session: &str, ts: &str, input: i64, output: i64) -> UsageRecord {
        UsageRecord {
            dedupe_key: key.into(),
            tool_id: ToolId::new(tool),
            via_tool_id: None,
            provider_id: ProviderId::new(provider),
            model_id: model.into(),
            model_display_name: crate::models::friendly_display_name(provider, model),
            session_id: Some(session.into()),
            request_id: Some(key.into()),
            project: Some("proj".into()),
            timestamp: ts.into(),
            tokens: TokenCounts { input, output, cache_read: 0, cache_write: 0, reasoning: 0 },
            reported_cost_usd: None,
            estimated_cost_usd: None,
            cost_source: QuotaSource::Unavailable,
        }
    }

    #[test]
    fn enrichment_uses_price_table_and_marks_unknown_models() {
        let db = Database::open_in_memory().unwrap();
        pricing::seed_builtin_prices(&db).unwrap();
        let mut known = rec("k1", "claude-code", "anthropic", "claude-opus-4-5", "s1", "2026-12-25T10:00:00Z", 1_000_000, 0);
        enrich(&db, &mut known).unwrap();
        assert!((known.estimated_cost_usd.unwrap() - 5.0).abs() < 1e-9);
        assert_eq!(known.cost_source, QuotaSource::ApiEquivalentCost);

        let mut unknown = rec("k2", "opencode", "somewhere", "brand-new-9000", "s2", "2026-12-25T10:00:00Z", 1000, 10);
        enrich(&db, &mut unknown).unwrap();
        assert!(unknown.estimated_cost_usd.is_none(), "no price -> no invented cost");
        assert_eq!(unknown.cost_source, QuotaSource::Unavailable);
    }

    #[test]
    fn opencode_overview_keeps_providers_and_models_separate() {
        let db = Database::open_in_memory().unwrap();
        pricing::seed_builtin_prices(&db).unwrap();
        let ago = |hours: i64| {
            (chrono::Utc::now() - chrono::Duration::hours(hours)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        let recent = ago(1);
        for (id, provider, model, session) in [
            ("a", "anthropic", "claude-opus-4-5", "s1"),
            ("b", "openrouter", "deepseek/deepseek-v3", "s1"),
            ("c", "openrouter", "qwen3-coder", "s1"),
            ("d", "openai", "gpt-5", "s2"),
        ] {
            repo::ensure_provider(&db, provider, &crate::models::provider_display_name(provider), "api").unwrap();
            repo::insert_usage_record_counted(&db, &rec(id, "opencode", provider, model, session, &recent, 1000, 100)).unwrap();
            repo::upsert_session(
                &db,
                &UsageSession {
                    session_id: session.into(),
                    tool_id: ToolId::new("opencode"),
                    provider_id: ProviderId::new(provider),
                    project: Some("proj".into()),
                    title: None,
                    started_at: Some(recent.clone()),
                    last_activity_at: Some(recent.clone()),
                    models: vec![model.into()],
                },
            )
            .unwrap();
        }
        let old = rec("e", "opencode", "openai", "gpt-5-mini", "s3", &ago(24 * 30), 1000, 100);
        repo::insert_usage_record_counted(&db, &old).unwrap();
        let ov = opencode_overview(&db, 7, 1800).unwrap();
        assert_eq!(ov.overall.requests, 5, "the overall total is all-time");
        assert_eq!(ov.models.len(), 4, "four models in range, none merged");
        assert_eq!(ov.providers.len(), 3);
        assert!(ov.quota_note.contains("per provider"));
        assert_eq!(ov.shared_with_claude_code, 0);
    }

    #[test]
    fn claude_requests_made_through_opencode_show_in_both_places_but_count_once() {
        let db = Database::open_in_memory().unwrap();
        pricing::seed_builtin_prices(&db).unwrap();
        repo::ensure_provider(&db, "anthropic", "Anthropic", "subscription").unwrap();
        repo::ensure_provider(&db, "opencode", "OpenCode", "tool").unwrap();
        let ts = crate::util_time::now_utc();

        let mut via = rec("claude:1", "claude-code", "anthropic", "claude-opus-4-5", "s1", &ts, 1000, 100);
        // First stored without the origin (older versions), then read again with it.
        repo::insert_usage_record_counted(&db, &via).unwrap();
        via.via_tool_id = Some(ToolId::new(ToolId::OPENCODE));
        assert!(!repo::insert_usage_record_counted(&db, &via).unwrap());
        // A later read that lacks the origin must not erase it.
        via.via_tool_id = None;
        repo::insert_usage_record_counted(&db, &via).unwrap();

        let direct = rec("claude:2", "claude-code", "anthropic", "claude-opus-4-5", "s2", &ts, 1000, 100);
        repo::insert_usage_record_counted(&db, &direct).unwrap();
        repo::insert_usage_record_counted(&db, &rec("oc:1", "opencode", "opencode", "big-pickle", "s3", &ts, 10, 1)).unwrap();
        for (tool, session) in [("claude-code", "s1"), ("claude-code", "s2"), ("opencode", "s3")] {
            repo::upsert_session(
                &db,
                &UsageSession {
                    session_id: session.into(),
                    tool_id: ToolId::new(tool),
                    provider_id: ProviderId::new("anthropic"),
                    project: None,
                    title: None,
                    started_at: Some(ts.clone()),
                    last_activity_at: Some(ts.clone()),
                    models: vec!["m".into()],
                },
            )
            .unwrap();
        }
        let quota = crate::quota::provider_reported_quota(
            "anthropic", "Claude", Some("claude-code"), None, "5-hour limit", WindowType::FiveHour, None, 34.0,
            Some((chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339()), Some(ts.clone()), None, chrono::Utc::now(),
        );
        repo::insert_quota_snapshot(&db, &quota).unwrap();

        let ov = opencode_overview(&db, 7, 1800).unwrap();
        assert_eq!(ov.overall.requests, 2, "the direct Claude Code request is not OpenCode usage");
        assert_eq!(ov.shared_with_claude_code, 1);
        assert_eq!(ov.sessions.len(), 2);
        assert!(ov.models.iter().any(|m| m.model_id == "claude-opus-4-5" && m.requests == 1));
        let claude = ov.provider_quotas.iter().find(|b| b.provider_id == "anthropic").unwrap();
        assert_eq!(claude.tightest_remaining_percent, Some(66.0));

        let claude_only = UsageFilter { tool_id: Some(ToolId::CLAUDE_CODE.into()), ..Default::default() };
        assert_eq!(queries::usage_totals(&db, &claude_only).unwrap().requests, 2);
        assert_eq!(queries::usage_totals(&db, &UsageFilter::default()).unwrap().requests, 3, "never double counted");
    }

    #[test]
    fn dashboard_summary_has_disclaimer_and_counts() {
        let db = Database::open_in_memory().unwrap();
        pricing::seed_builtin_prices(&db).unwrap();
        repo::ensure_provider(&db, "anthropic", "Anthropic", "subscription").unwrap();
        let mut r = rec("x1", "claude-code", "anthropic", "claude-opus-4-5", "s1", "2026-12-25T10:00:00Z", 100, 10);
        enrich(&db, &mut r).unwrap();
        repo::insert_usage_record_counted(&db, &r).unwrap();
        let s = dashboard_summary(&db).unwrap();
        assert_eq!(s.all_time.requests, 1);
        assert_eq!(s.tracked_models, 1);
        assert!(s.cost_disclaimer.contains("API-equivalent estimates"));
    }

    #[test]
    fn model_directory_lists_historical_models_without_price() {
        let db = Database::open_in_memory().unwrap();
        pricing::seed_builtin_prices(&db).unwrap();
        repo::ensure_provider(&db, "somewhere", "Somewhere", "api").unwrap();
        repo::insert_usage_record_counted(&db, &rec("z", "opencode", "somewhere", "old-model-1", "s", "2026-01-01T00:00:00Z", 10, 1)).unwrap();
        let dir = model_directory(&db, &UsageFilter::default()).unwrap();
        assert_eq!(dir.len(), 1);
        assert!(!dir[0].has_price, "unknown model is flagged as having no price");
        assert_eq!(dir[0].family, "other");
    }
}
