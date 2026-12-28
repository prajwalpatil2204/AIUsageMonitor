//! Queries and actions behind the pages. Every number the interface shows is
//! computed in aim-core and returned by these functions; they block, so the
//! interface calls them from its worker thread.

use crate::state::AppState;
use aim_core::db::repo::queries::{
    self, AlertConfigRow, NotificationRow, SessionRow, SyncHistoryRow, UsageFilter,
};
use aim_core::db::Database;
use aim_core::pricing::{self, Price, PriceRow};
use aim_core::providers::{self, ProviderConfig};
use aim_core::quota::{self, EvaluatedQuota, LocalConsumption, QuotaOverview};
use aim_core::security::secret_ref_for;
use aim_core::settings::AppSettings;
use aim_core::types::*;
use aim_core::usage::{self, DashboardSummary, ModelDirectoryEntry, OpenCodeOverview, SessionDetail};
use aim_core::Result;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

type CmdResult<T> = std::result::Result<T, String>;

fn map_err<T>(r: Result<T>) -> CmdResult<T> {
    r.map_err(|e| e.to_string())
}

fn lock(state: &AppState) -> CmdResult<MutexGuard<'_, Database>> {
    map_err(state.lock_db())
}

// ---------------------------------------------------------------------------
// Shapes that only the interface needs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ProviderInfo {
    pub provider_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub detected: bool,
    pub state: IntegrationState,
    pub plan: Option<String>,
    pub account_label: Option<String>,
    pub sources: Vec<String>,
    pub message: Option<String>,
    pub last_success_at: Option<String>,
    pub last_attempt_at: Option<String>,
    pub last_error: Option<String>,
    pub capabilities: ProviderCapabilities,
    pub description: String,
    pub requires_secret: bool,
    pub has_secret: bool,
    pub config: BTreeMap<String, String>,
    pub docs_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProviderDetail {
    pub info: ProviderInfo,
    pub models: Vec<queries::ModelUsageRow>,
    pub series: Vec<queries::TimeSeriesPoint>,
    pub quotas: Vec<EvaluatedQuota>,
    pub local_consumption: Vec<LocalConsumption>,
    pub quota_history: Vec<QuotaRecord>,
}

#[derive(Debug, Clone)]
pub struct AnalyticsResponse {
    pub totals: queries::UsageTotals,
    pub previous_totals: queries::UsageTotals,
    pub series: Vec<queries::TimeSeriesPoint>,
    pub by_model: Vec<queries::ModelUsageRow>,
    pub by_provider: Vec<queries::ProviderUsageRow>,
    pub by_project: Vec<queries::ProjectUsageRow>,
}

#[derive(Debug, Clone)]
pub struct Probe {
    pub label: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone)]
pub struct TableCount {
    pub table: String,
    pub count: i64,
}

#[derive(Debug, Clone)]
pub struct Diagnostics {
    pub app_version: String,
    pub schema_version: i64,
    pub database_path: String,
    pub database_size_bytes: i64,
    pub integrity_check: String,
    pub app_data_dir: String,
    pub log_path: Option<String>,
    pub secret_store: String,
    pub probes: Vec<Probe>,
    pub table_counts: Vec<TableCount>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn docs_url_for(provider_id: &str) -> Option<&'static str> {
    match provider_id {
        ProviderId::CLAUDE => Some("https://docs.anthropic.com/en/docs/claude-code"),
        ProviderId::OPENAI_CODEX => Some("https://developers.openai.com/codex/cli/"),
        ProviderId::OPENCODE => Some("https://opencode.ai/docs/"),
        ProviderId::OPENROUTER => Some("https://openrouter.ai/docs"),
        ProviderId::OPENAI_API => Some("https://platform.openai.com/docs/api-reference/usage"),
        ProviderId::CURSOR => Some("https://cursor.com/docs/account/teams/admin-api"),
        ProviderId::WINDSURF => Some("https://docs.windsurf.com/"),
        ProviderId::COPILOT => Some("https://docs.github.com/en/rest/billing/usage"),
        ProviderId::CUSTOM => Some("https://platform.openai.com/docs/api-reference/chat"),
        other => providers::local::TOOLS.iter().find(|tool| tool.id == other).map(|tool| tool.docs_url),
    }
}

fn provider_info(
    state: &AppState,
    settings: &AppSettings,
    row: &queries::IntegrationRow,
) -> ProviderInfo {
    let adapter = providers::find_adapter(&row.provider_id);
    let capabilities = adapter
        .as_ref()
        .map(|a| a.capabilities())
        .unwrap_or_default();
    let config: ProviderConfig = serde_json::from_str(&row.config_json).unwrap_or_default();
    let secret_ref = secret_ref_for(&row.provider_id);
    let has_secret = state
        .secrets
        .get(&secret_ref)
        .ok()
        .flatten()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    ProviderInfo {
        provider_id: row.provider_id.clone(),
        display_name: row.display_name.clone(),
        enabled: settings.provider_enabled(&row.provider_id),
        detected: row.detected,
        state: IntegrationState::parse(&row.state),
        plan: row.plan.clone(),
        account_label: row.account_label.clone(),
        sources: row.sources.clone(),
        message: row.message.clone(),
        last_success_at: row.last_success_at.clone(),
        last_attempt_at: row.last_attempt_at.clone(),
        last_error: row.last_error.clone(),
        capabilities,
        description: adapter
            .as_ref()
            .map(|a| a.description().to_string())
            .unwrap_or_default(),
        requires_secret: adapter.as_ref().map(|a| a.requires_credentials()).unwrap_or(false),
        has_secret,
        config: config.values,
        docs_url: docs_url_for(&row.provider_id).map(|s| s.to_string()),
    }
}

fn days_ago(days: i64) -> String {
    let now = chrono::Utc::now();
    (now - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

pub fn get_dashboard_summary(state: &AppState) -> CmdResult<DashboardSummary> {
    let db = lock(state)?;
    map_err(usage::dashboard_summary(&db))
}

pub fn get_providers(state: &AppState) -> CmdResult<Vec<ProviderInfo>> {
    let db = lock(state)?;
    let settings = AppSettings::load(&db);
    let rows = map_err(queries::list_integrations(&db))?;
    Ok(rows.iter().map(|r| provider_info(state, &settings, r)).collect())
}

pub fn get_provider_detail(
    state: &AppState,
    provider_id: String,
    days: i64,
) -> CmdResult<ProviderDetail> {
    let db = lock(state)?;
    let settings = AppSettings::load(&db);
    let rows = map_err(queries::list_integrations(&db))?;
    let row = rows
        .into_iter()
        .find(|r| r.provider_id == provider_id)
        .ok_or_else(|| format!("unknown provider: {provider_id}"))?;
    let info = provider_info(state, &settings, &row);

    // Local-history integrations may record usage under a provider id that
    // differs from the integration id (e.g. Codex stores usage as "openai"
    // with tool_id "codex-cli"), so they are scoped by tool_id instead.
    let (provider_filter, tool_filter) = providers::usage_scope(&provider_id);
    let filter = UsageFilter {
        from: Some(days_ago(days)),
        provider_id: provider_filter,
        tool_id: tool_filter,
        ..Default::default()
    };
    let models = map_err(queries::usage_by_model(&db, &filter))?;
    let series = map_err(queries::usage_series(&db, &filter, "day"))?;

    let stored = map_err(queries::latest_quotas(&db))?;
    let now = chrono::Utc::now();
    let mut quotas: Vec<EvaluatedQuota> = stored
        .into_iter()
        .filter(|q| q.provider_id.as_str() == provider_id)
        .map(|q| quota::evaluate_record(q, now, settings.stale_after_secs))
        .collect();
    map_err(quota::add_forecasts(&db, &mut quotas, now))?;
    let local_consumption = map_err(quota::local_consumption(&db, &provider_id, now))?;
    let quota_history = map_err(queries::quota_history(&db, Some(&provider_id), None, 200))?;

    Ok(ProviderDetail {
        info,
        models,
        series,
        quotas,
        local_consumption,
        quota_history,
    })
}

pub fn get_models(state: &AppState, filter: UsageFilter) -> CmdResult<Vec<ModelDirectoryEntry>> {
    let db = lock(state)?;
    map_err(usage::model_directory(&db, &filter))
}

pub fn get_analytics(
    state: &AppState,
    days: i64,
    bucket: &str,
    mut filter: UsageFilter,
) -> CmdResult<AnalyticsResponse> {
    let db = lock(state)?;
    let now = chrono::Utc::now();
    let to = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let from = (now - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let prev_to = from.clone();
    let prev_from = (now - chrono::Duration::days(days * 2)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    // Integration filters arrive as integration ids ("openai-codex"), which may
    // not match the provider id stored on usage records; map them the same way
    // as get_provider_detail.
    if let Some(pid) = filter.provider_id.clone() {
        let (provider_filter, tool_filter) = providers::usage_scope(&pid);
        filter.provider_id = provider_filter;
        if tool_filter.is_some() {
            filter.tool_id = tool_filter;
        }
    }

    let mut current = filter.clone();
    current.from = Some(from);
    current.to = Some(to);
    let mut previous = filter.clone();
    previous.from = Some(prev_from);
    previous.to = Some(prev_to);

    let totals = map_err(queries::usage_totals(&db, &current))?;
    let previous_totals = map_err(queries::usage_totals(&db, &previous))?;
    let series = map_err(queries::usage_series(&db, &current, bucket))?;
    let by_model = map_err(queries::usage_by_model(&db, &current))?;
    let by_provider = map_err(queries::usage_by_provider(&db, &current))?;
    let by_project = map_err(queries::usage_by_project(&db, &current))?;

    Ok(AnalyticsResponse {
        totals,
        previous_totals,
        series,
        by_model,
        by_provider,
        by_project,
    })
}

pub fn get_sessions(state: &AppState, tool_id: Option<&str>, limit: i64) -> CmdResult<Vec<SessionRow>> {
    let db = lock(state)?;
    let mut sessions = map_err(queries::list_sessions(&db, tool_id, limit))?;
    // A continued Claude Code session starts as a copy of the old one. Requests
    // count once, so the other copy has none and would only be noise.
    sessions.retain(|s| s.requests > 0);
    Ok(sessions)
}

pub fn get_quota_overview(state: &AppState) -> CmdResult<QuotaOverview> {
    let db = lock(state)?;
    let engine = state.engine(&db);
    map_err(engine.quota_overview())
}

/// A newer version of the app, found by the daily check.
pub fn get_update(state: &AppState) -> CmdResult<Option<String>> {
    Ok(aim_core::updates::available(&*lock(state)?))
}

/// Tokens used today by each provider that has no current limit to show.
pub fn get_tokens_today(state: &AppState, overview: &QuotaOverview) -> CmdResult<HashMap<String, i64>> {
    let db = lock(state)?;
    overview
        .providers
        .iter()
        .filter(|p| p.tightest_remaining_percent.is_none())
        .map(|p| Ok((p.provider_id.clone(), map_err(usage::tokens_today(&db, &p.provider_id))?)))
        .collect()
}

/// Tokens per minute of each provider that is in use at the moment.
pub fn get_pace(state: &AppState, overview: &QuotaOverview) -> CmdResult<HashMap<String, i64>> {
    let db = lock(state)?;
    let mut pace = HashMap::new();
    for p in &overview.providers {
        let tokens = map_err(usage::tokens_per_minute(&db, &p.provider_id))?;
        if tokens > 0 {
            pace.insert(p.provider_id.clone(), tokens);
        }
    }
    Ok(pace)
}

pub fn get_session_detail(state: &AppState, session_id: String) -> CmdResult<SessionDetail> {
    let db = lock(state)?;
    map_err(usage::session_detail(&db, &session_id))
}

pub fn get_opencode_overview(state: &AppState, days: i64) -> CmdResult<OpenCodeOverview> {
    let db = lock(state)?;
    let settings = AppSettings::load(&db);
    map_err(usage::opencode_overview(&db, days, settings.stale_after_secs))
}

pub fn get_alert_configs(state: &AppState) -> CmdResult<Vec<AlertConfigRow>> {
    let db = lock(state)?;
    map_err(queries::list_alert_configs(&db))
}

pub fn get_notifications(state: &AppState, limit: i64) -> CmdResult<Vec<NotificationRow>> {
    let db = lock(state)?;
    map_err(queries::recent_notifications(&db, limit))
}

pub fn get_sync_history(state: &AppState, limit: i64) -> CmdResult<Vec<SyncHistoryRow>> {
    let db = lock(state)?;
    map_err(queries::recent_syncs(&db, limit))
}

pub fn get_diagnostics(state: &AppState) -> CmdResult<Diagnostics> {
    let db = lock(state)?;
    let env = &state.env;
    let probe = |label: &str, path: PathBuf| Probe {
        label: label.to_string(),
        exists: path.exists(),
        path: path.display().to_string(),
    };
    let mut probes = vec![
        probe("Application data", env.app_data_dir()),
        probe("Claude Code data", env.claude_dir()),
        probe("Claude Code projects", env.claude_projects_dir()),
        probe("Codex data", env.codex_dir()),
        probe("Codex sessions", env.codex_sessions_dir()),
    ];
    for (i, dir) in env.opencode_dirs().iter().enumerate() {
        probes.push(probe(&format!("OpenCode data ({})", i + 1), dir.clone()));
    }
    probes.push(probe("Cursor data", env.cursor_dirs().into_iter().next().unwrap_or_default()));
    probes.push(probe("Windsurf data", env.windsurf_dirs().into_iter().next().unwrap_or_default()));

    let counts = map_err(db.table_counts())?;
    let db_path = db.path().map(|p| p.display().to_string()).unwrap_or_default();
    let db_size = db
        .path()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len() as i64)
        .unwrap_or(0);

    Ok(Diagnostics {
        app_version: aim_core::APP_VERSION.to_string(),
        schema_version: map_err(db.schema_version())?,
        database_path: db_path,
        database_size_bytes: db_size,
        integrity_check: map_err(db.integrity_check())?,
        app_data_dir: env.app_data_dir().display().to_string(),
        log_path: state.log_path.as_ref().map(|p| p.display().to_string()),
        secret_store: state.secrets.description(),
        probes,
        table_counts: counts
            .into_iter()
            .map(|(table, count)| TableCount { table, count })
            .collect(),
    })
}

pub fn get_prices(state: &AppState) -> CmdResult<Vec<PriceRow>> {
    let db = lock(state)?;
    map_err(pricing::list_prices(&db))
}

/// What the user pastes to connect an AI tool: the command for Claude Code, or
/// the entry that most other tools understand.
pub fn mcp_setup(claude: bool) -> String {
    let exe = std::env::current_exe().unwrap_or_default().display().to_string();
    if claude {
        return format!("claude mcp add --scope user tokenpulse -- \"{exe}\" --mcp");
    }
    serde_json::json!({ "mcpServers": { "tokenpulse": { "command": exe, "args": ["--mcp"] } } }).to_string()
}

pub fn get_claude_bridge_snippet(state: &AppState) -> String {
    use aim_core::providers::claude::{statusline_bridge_snippet, STATUSLINE_BRIDGE_FILE};
    statusline_bridge_snippet(&state.env.claude_bridge_dir().join(STATUSLINE_BRIDGE_FILE))
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// Changes one configuration value of a provider and keeps the others.
pub fn set_provider_field(state: &AppState, provider_id: &str, key: &str, value: &str) -> CmdResult<()> {
    let db = lock(state)?;
    let rows = map_err(queries::list_integrations(&db))?;
    let row = rows.iter().find(|r| r.provider_id == provider_id).ok_or("unknown provider")?;
    let mut config: ProviderConfig = serde_json::from_str(&row.config_json).unwrap_or_default();
    if value.is_empty() {
        config.values.remove(key);
    } else {
        config.values.insert(key.into(), value.into());
    }
    let json = serde_json::to_string(&config).map_err(|e| e.to_string())?;
    map_err(aim_core::db::repo::set_integration_config(&db, provider_id, &json))
}

pub fn set_provider_secret(state: &AppState, provider_id: String, secret: String) -> CmdResult<()> {
    if secret.trim().is_empty() {
        return Err("the key is empty".into());
    }
    let secret_ref = secret_ref_for(&provider_id);
    map_err(state.secrets.set(&secret_ref, secret.trim()))?;
    let db = lock(state)?;
    map_err(aim_core::db::repo::set_integration_secret_ref(&db, &provider_id, Some(&secret_ref)))
}

pub fn clear_provider_secret(state: &AppState, provider_id: String) -> CmdResult<()> {
    let secret_ref = secret_ref_for(&provider_id);
    map_err(state.secrets.delete(&secret_ref))?;
    let db = lock(state)?;
    map_err(aim_core::db::repo::set_integration_secret_ref(&db, &provider_id, None))
}

pub fn save_alert_config(state: &AppState, config: AlertConfigRow) -> CmdResult<()> {
    let db = lock(state)?;
    map_err(queries::upsert_alert_config(&db, &config))
}

pub fn delete_alert_config(state: &AppState, id: String) -> CmdResult<()> {
    let db = lock(state)?;
    map_err(queries::delete_alert_config(&db, &id))
}

pub fn mark_notifications_read(state: &AppState) -> CmdResult<()> {
    let db = lock(state)?;
    db.connection()
        .execute(
            "UPDATE notification_history SET read_at = ?1 WHERE read_at IS NULL",
            [aim_core::util_time::now_utc()],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Writes `format` ("json" or "csv") next to the database and returns the path.
pub fn export_data(state: &AppState, format: &str) -> CmdResult<String> {
    let db = lock(state)?;
    let out = state.env.app_data_dir().join(format!("export-{}.{format}", stamp()));
    match format {
        "csv" => {
            let mut stmt = db
                .connection()
                .prepare(
                    "SELECT dedupe_key, tool_id, provider_id, model_id, session_id, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, reported_cost_usd, estimated_cost_usd, cost_source FROM usage_records ORDER BY ts",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, i64>(9)?,
                        r.get::<_, i64>(10)?,
                        r.get::<_, Option<f64>>(11)?,
                        r.get::<_, Option<f64>>(12)?,
                        r.get::<_, String>(13)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            let mut csv = String::from(
                "dedupe_key,tool_id,provider_id,model_id,session_id,timestamp,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,reasoning_tokens,reported_cost_usd,estimated_cost_usd,cost_source\n",
            );
            for row in rows {
                let r = row.map_err(|e| e.to_string())?;
                csv.push_str(&format!(
                    "{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
                    csv_escape(&r.0),
                    csv_escape(&r.1),
                    csv_escape(&r.2),
                    csv_escape(&r.3),
                    csv_escape(r.4.as_deref().unwrap_or("")),
                    csv_escape(&r.5),
                    r.6, r.7, r.8, r.9, r.10,
                    r.11.map(|v| v.to_string()).unwrap_or_default(),
                    r.12.map(|v| v.to_string()).unwrap_or_default(),
                    csv_escape(&r.13),
                ));
            }
            std::fs::write(&out, csv).map_err(|e| e.to_string())?;
        }
        _ => {
            let filter = UsageFilter::default();
            let totals = queries::usage_totals(&db, &filter).map_err(|e| e.to_string())?;
            let by_model = queries::usage_by_model(&db, &filter).map_err(|e| e.to_string())?;
            let by_provider = queries::usage_by_provider(&db, &filter).map_err(|e| e.to_string())?;
            let sessions = queries::list_sessions(&db, None, 1000).map_err(|e| e.to_string())?;
            let quotas = queries::latest_quotas(&db).map_err(|e| e.to_string())?;
            let notifications = queries::recent_notifications(&db, 500).map_err(|e| e.to_string())?;
            let payload = serde_json::json!({
                "exportedAt": aim_core::util_time::now_utc(),
                "app": "TokenPulse",
                "appVersion": aim_core::APP_VERSION,
                "totals": totals,
                "byModel": by_model,
                "byProvider": by_provider,
                "sessions": sessions,
                "latestQuotas": quotas,
                "notifications": notifications,
            });
            std::fs::write(&out, serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(out.display().to_string())
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn stamp() -> impl std::fmt::Display {
    chrono::Local::now().format("%Y%m%d-%H%M%S")
}

pub fn backup_database(state: &AppState) -> CmdResult<String> {
    let db = lock(state)?;
    let out = state.env.app_data_dir().join(format!("backup-{}.db", stamp()));
    map_err(db.backup_to(&out))?;
    Ok(out.display().to_string())
}

pub fn restore_database(state: &AppState, path: String) -> CmdResult<()> {
    // A collection that is still running would write its reading positions into
    // the restored data, and the usage in between would be skipped.
    let give_up = Instant::now() + Duration::from_secs(60);
    let _running = loop {
        if let Some(running) = state.single_flight.try_start() {
            break running;
        }
        if Instant::now() >= give_up {
            return Err("the app is still collecting, please try again in a minute".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let mut db = lock(state)?;
    map_err(db.restore_from(&PathBuf::from(&path)))?;
    // Re-seed reference data so a backup from an older schema is upgraded cleanly.
    let engine = state.engine(&db);
    map_err(engine.ensure_reference_data())
}

pub fn save_price(state: &AppState, price: PriceRow) -> CmdResult<()> {
    let db = lock(state)?;
    let p = Price::usd(
        price.input_per_mtok,
        price.output_per_mtok,
        price.cache_write_per_mtok,
        price.cache_read_per_mtok,
    );
    map_err(pricing::upsert_user_price(&db, &price.provider_id, &price.model_pattern, p))?;
    // User prices apply to existing usage immediately.
    map_err(pricing::reprice_usage(&db)).map(|_| ())
}

pub fn delete_price(state: &AppState, id: i64) -> CmdResult<()> {
    let db = lock(state)?;
    map_err(pricing::delete_price(&db, id))?;
    map_err(pricing::reprice_usage(&db)).map(|_| ())
}
