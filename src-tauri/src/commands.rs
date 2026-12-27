//! Tauri IPC commands.
//!
//! The React frontend only ever *displays* data; every number it shows is
//! computed in Rust (aim-core) and returned through these commands. Command
//! names match `src/services/ipc.ts` exactly.

use crate::AppState;
use std::sync::Arc;
use aim_core::db::repo::queries::{
    self, AlertConfigRow, NotificationRow, SessionRow, SyncHistoryRow, UsageFilter,
};
use aim_core::db::Database;
use aim_core::engine::MonitorStatus;
use aim_core::pricing::{self, Price, PriceRow};
use aim_core::providers::{self, ProviderConfig};
use aim_core::quota::{self, EvaluatedQuota, LocalConsumption, QuotaOverview};
use aim_core::security::{secret_ref_for, SecretStore};
use aim_core::settings::AppSettings;
use aim_core::types::*;
use aim_core::usage::{self, DashboardSummary, ModelDirectoryEntry, OpenCodeOverview, SessionDetail};
use aim_core::{AimError, CollectSummary, Engine, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use tauri::State;

type CmdResult<T> = std::result::Result<T, String>;

fn err<T>(e: impl std::fmt::Display) -> CmdResult<T> {
    Err(e.to_string())
}

fn map_err<T>(r: Result<T>) -> CmdResult<T> {
    r.map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// DTOs that do not exist in aim-core (UI-only shapes)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub provider_id: String,
    pub display_name: String,
    pub tool_id: String,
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
    pub requires_credentials: bool,
    pub requires_secret: bool,
    pub has_secret: bool,
    pub config: BTreeMap<String, String>,
    pub docs_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDetail {
    pub info: ProviderInfo,
    pub usage: queries::UsageTotals,
    pub models: Vec<queries::ModelUsageRow>,
    pub series: Vec<queries::TimeSeriesPoint>,
    pub quotas: Vec<EvaluatedQuota>,
    pub sessions: Vec<SessionRow>,
    pub local_consumption: Vec<LocalConsumption>,
    pub quota_history: Vec<QuotaRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsResponse {
    pub totals: queries::UsageTotals,
    pub previous_totals: queries::UsageTotals,
    pub series: Vec<queries::TimeSeriesPoint>,
    pub by_model: Vec<queries::ModelUsageRow>,
    pub by_provider: Vec<queries::ProviderUsageRow>,
    pub model_series: Vec<queries::ModelSeries>,
    pub range: AnalyticsRange,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsRange {
    pub from: String,
    pub to: String,
    pub days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayData {
    pub overview: QuotaOverview,
    pub compact: bool,
    pub show_reset_times: bool,
    pub show_progress_bars: bool,
    pub hidden_providers: Vec<String>,
    pub status: MonitorStatus,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeDto {
    pub label: String,
    pub path: String,
    pub exists: bool,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCountDto {
    pub table: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    pub app_version: String,
    pub schema_version: i64,
    pub database_path: String,
    pub database_size_bytes: i64,
    pub integrity_check: String,
    pub app_data_dir: String,
    pub app_config_dir: String,
    pub log_path: Option<String>,
    pub secret_store: String,
    pub secret_store_persistent: bool,
    pub platform: String,
    pub probes: Vec<ProbeDto>,
    pub table_counts: Vec<TableCountDto>,
    pub cursor_count: i64,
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
        _ => None,
    }
}

fn provider_info(
    state: &AppState,
    db: &Database,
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
        tool_id: adapter.as_ref().map(|a| a.tool_id().to_string()).unwrap_or_default(),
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
        requires_credentials: adapter.as_ref().map(|a| a.requires_credentials()).unwrap_or(false),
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

#[tauri::command]
pub fn get_dashboard_summary(state: State<'_, Arc<AppState>>) -> CmdResult<DashboardSummary> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(usage::dashboard_summary(&db))
}

#[tauri::command]
pub fn get_quota_overview(state: State<'_, Arc<AppState>>) -> CmdResult<QuotaOverview> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let settings = AppSettings::load(&db);
    let engine = Engine::new(&db, settings, state.env.clone(), &state.http, state.secrets.as_ref());
    map_err(engine.quota_overview())
}

#[tauri::command]
pub fn get_overlay_data(state: State<'_, Arc<AppState>>) -> CmdResult<OverlayData> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let settings = AppSettings::load(&db);
    let engine = Engine::new(&db, settings.clone(), state.env.clone(), &state.http, state.secrets.as_ref());
    let overview = engine.quota_overview().map_err(|e| e.to_string())?;
    let status = crate::monitor_status(&state, &db, &settings);
    Ok(OverlayData {
        overview,
        compact: settings.overlay.compact,
        show_reset_times: settings.overlay.show_reset_times,
        show_progress_bars: settings.overlay.show_progress_bars,
        hidden_providers: settings.overlay.hidden_providers.clone(),
        status,
        updated_at: aim_core::util_time::now_utc(),
    })
}

#[tauri::command]
pub fn get_providers(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<ProviderInfo>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let settings = AppSettings::load(&db);
    let rows = map_err(queries::list_integrations(&db))?;
    Ok(rows.iter().map(|r| provider_info(&state, &db, &settings, r)).collect())
}

#[tauri::command]
pub fn get_provider_detail(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
    days: Option<i64>,
) -> CmdResult<ProviderDetail> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let days = days.unwrap_or(30).clamp(1, 3650);
    let settings = AppSettings::load(&db);
    let rows = map_err(queries::list_integrations(&db))?;
    let row = rows
        .into_iter()
        .find(|r| r.provider_id == provider_id)
        .ok_or_else(|| format!("unknown provider: {provider_id}"))?;
    let info = provider_info(&state, &db, &settings, &row);

    // Local-history integrations may record usage under a provider id that
    // differs from the integration id (e.g. Codex stores usage as "openai"
    // with tool_id "codex-cli"), so they are scoped by tool_id instead.
    let local_records = info.capabilities.local_usage_records && !info.capabilities.requires_network;
    let (provider_filter, tool_filter) = providers::usage_scope(&provider_id);
    let filter = UsageFilter {
        from: Some(days_ago(days)),
        provider_id: provider_filter,
        tool_id: tool_filter,
        ..Default::default()
    };
    let usage = map_err(queries::usage_totals(&db, &filter))?;
    let models = map_err(queries::usage_by_model(&db, &filter))?;
    let series = map_err(queries::usage_series(&db, &filter, "day"))?;
    let sessions = map_err(queries::list_sessions(&db, Some(&info.tool_id), 50))?;
    let sessions: Vec<SessionRow> = sessions
        .into_iter()
        .filter(|s| local_records || s.provider_id == provider_id || info.tool_id == "opencode")
        .collect();

    let stored = map_err(queries::latest_quotas(&db))?;
    let now = chrono::Utc::now();
    let quotas: Vec<EvaluatedQuota> = stored
        .into_iter()
        .filter(|q| q.provider_id.as_str() == provider_id)
        .map(|q| quota::evaluate_record(q, now, settings.stale_after_secs))
        .collect();
    let local_consumption = map_err(quota::local_consumption(&db, &provider_id, now))?;
    let quota_history = map_err(queries::quota_history(&db, Some(&provider_id), None, 200))?;

    Ok(ProviderDetail {
        info,
        usage,
        models,
        series,
        quotas,
        sessions,
        local_consumption,
        quota_history,
    })
}

#[tauri::command]
pub fn get_models(state: State<'_, Arc<AppState>>, filter: UsageFilter) -> CmdResult<Vec<ModelDirectoryEntry>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(usage::model_directory(&db, &filter))
}

#[tauri::command]
pub fn get_analytics(
    state: State<'_, Arc<AppState>>,
    days: i64,
    bucket: String,
    filter: UsageFilter,
) -> CmdResult<AnalyticsResponse> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let days = days.clamp(1, 3650);
    let bucket = match bucket.as_str() {
        "hour" | "day" | "week" | "month" => bucket.clone(),
        _ => "day".to_string(),
    };
    let now = chrono::Utc::now();
    let to = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let from = (now - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let prev_to = from.clone();
    let prev_from = (now - chrono::Duration::days(days * 2)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    // Integration filters arrive as integration ids ("openai-codex"), which may
    // not match the provider id stored on usage records; map them the same way
    // as get_provider_detail.
    let mut filter = filter;
    if let Some(pid) = filter.provider_id.clone() {
        let (provider_filter, tool_filter) = providers::usage_scope(&pid);
        filter.provider_id = provider_filter;
        if tool_filter.is_some() {
            filter.tool_id = tool_filter;
        }
    }

    let mut current = filter.clone();
    current.from = Some(from.clone());
    current.to = Some(to.clone());
    let mut previous = filter.clone();
    previous.from = Some(prev_from.clone());
    previous.to = Some(prev_to.clone());

    let totals = map_err(queries::usage_totals(&db, &current))?;
    let previous_totals = map_err(queries::usage_totals(&db, &previous))?;
    let series = map_err(queries::usage_series(&db, &current, &bucket))?;
    let by_model = map_err(queries::usage_by_model(&db, &current))?;
    let by_provider = map_err(queries::usage_by_provider(&db, &current))?;
    let model_series = map_err(queries::usage_series_by_model(&db, &current, &bucket, 8))?;

    Ok(AnalyticsResponse {
        totals,
        previous_totals,
        series,
        by_model,
        by_provider,
        model_series,
        range: AnalyticsRange { from, to, days },
    })
}

#[tauri::command]
pub fn get_sessions(
    state: State<'_, Arc<AppState>>,
    tool_id: Option<String>,
    limit: Option<i64>,
) -> CmdResult<Vec<SessionRow>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(queries::list_sessions(&db, tool_id.as_deref(), limit.unwrap_or(100).clamp(1, 1000)))
}

#[tauri::command]
pub fn get_session_detail(state: State<'_, Arc<AppState>>, session_id: String) -> CmdResult<SessionDetail> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(usage::session_detail(&db, &session_id))
}

#[tauri::command]
pub fn get_opencode_overview(state: State<'_, Arc<AppState>>, days: i64) -> CmdResult<OpenCodeOverview> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let settings = AppSettings::load(&db);
    map_err(usage::opencode_overview(&db, days.clamp(1, 3650), settings.stale_after_secs))
}

#[tauri::command]
pub fn get_alert_configs(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<AlertConfigRow>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(queries::list_alert_configs(&db))
}

#[tauri::command]
pub fn get_notifications(state: State<'_, Arc<AppState>>, limit: Option<i64>) -> CmdResult<Vec<NotificationRow>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(queries::recent_notifications(&db, limit.unwrap_or(50).clamp(1, 500)))
}

#[tauri::command]
pub fn get_sync_history(state: State<'_, Arc<AppState>>, limit: Option<i64>) -> CmdResult<Vec<SyncHistoryRow>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(queries::recent_syncs(&db, limit.unwrap_or(50).clamp(1, 500)))
}

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<AppState>>) -> CmdResult<AppSettings> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    Ok(AppSettings::load(&db))
}

#[tauri::command]
pub fn get_monitor_status(state: State<'_, Arc<AppState>>) -> CmdResult<MonitorStatus> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let settings = AppSettings::load(&db);
    Ok(crate::monitor_status(&state, &db, &settings))
}

#[tauri::command]
pub fn get_diagnostics(state: State<'_, Arc<AppState>>) -> CmdResult<Diagnostics> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let env = &state.env;
    let probe = |label: &str, path: PathBuf| -> ProbeDto {
        let exists = path.exists();
        let is_dir = path.is_dir();
        ProbeDto { label: label.to_string(), path: path.display().to_string(), exists, is_dir }
    };
    let mut probes = vec![
        probe("Application data", env.app_data_dir()),
        probe("Application config", env.app_config_dir()),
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
    let cursors = map_err(aim_core::db::repo::load_cursors(&db))?;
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
        app_config_dir: env.app_config_dir().display().to_string(),
        log_path: state.log_path.as_ref().map(|p| p.display().to_string()),
        secret_store: state.secrets.description(),
        secret_store_persistent: state.secrets.persistent(),
        platform: std::env::consts::OS.to_string(),
        probes,
        table_counts: counts
            .into_iter()
            .map(|(table, count)| TableCountDto { table, count })
            .collect(),
        cursor_count: cursors.len() as i64,
    })
}

#[tauri::command]
pub fn get_prices(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<PriceRow>> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(pricing::list_prices(&db))
}

#[tauri::command]
pub fn get_autostart(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    let _ = state;
    Ok(crate::autostart_enabled())
}

#[tauri::command]
pub fn get_claude_bridge_snippet(state: State<'_, Arc<AppState>>) -> CmdResult<String> {
    let bridge_path = state
        .env
        .claude_bridge_dir()
        .join(aim_core::providers::claude::STATUSLINE_BRIDGE_FILE);
    Ok(aim_core::providers::claude::statusline_bridge_snippet(&bridge_path))
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn collect_now(state: State<'_, Arc<AppState>>) -> CmdResult<CollectSummary> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::run_collection(&state, "manual", None).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn collect_provider_now(state: State<'_, Arc<AppState>>, provider_id: String) -> CmdResult<CollectSummary> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::run_collection(&state, "manual-provider", Some(provider_id)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn save_settings(state: State<'_, Arc<AppState>>, settings: AppSettings) -> CmdResult<AppSettings> {
    let mut db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let mut settings = settings;
    settings.sanitize();
    map_err(settings.save(&db))?;
    drop(db);
    crate::apply_settings_side_effects(&state, &settings);
    Ok(settings)
}

#[tauri::command]
pub fn set_provider_enabled(state: State<'_, Arc<AppState>>, provider_id: String, enabled: bool) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let mut settings = AppSettings::load(&db);
    if enabled {
        settings.disabled_providers.retain(|p| p != &provider_id);
    } else if !settings.disabled_providers.contains(&provider_id) {
        settings.disabled_providers.push(provider_id.clone());
    }
    map_err(settings.save(&db))
}

#[tauri::command]
pub fn set_provider_config(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
    config: BTreeMap<String, String>,
) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let cfg = ProviderConfig { values: config };
    let json = serde_json::to_string(&cfg).map_err(|e| e.to_string())?;
    map_err(aim_core::db::repo::set_integration_config(&db, &provider_id, &json))
}

#[tauri::command]
pub fn set_provider_secret(state: State<'_, Arc<AppState>>, provider_id: String, secret: String) -> CmdResult<()> {
    if secret.trim().is_empty() {
        return err("secret must not be empty");
    }
    let secret_ref = secret_ref_for(&provider_id);
    map_err(state.secrets.set(&secret_ref, secret.trim()))?;
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(aim_core::db::repo::set_integration_secret_ref(&db, &provider_id, Some(&secret_ref)))
}

#[tauri::command]
pub fn clear_provider_secret(state: State<'_, Arc<AppState>>, provider_id: String) -> CmdResult<()> {
    let secret_ref = secret_ref_for(&provider_id);
    map_err(state.secrets.delete(&secret_ref))?;
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(aim_core::db::repo::set_integration_secret_ref(&db, &provider_id, None))
}

#[tauri::command]
pub fn save_alert_config(state: State<'_, Arc<AppState>>, config: AlertConfigRow) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(queries::upsert_alert_config(&db, &config))
}

#[tauri::command]
pub fn delete_alert_config(state: State<'_, Arc<AppState>>, id: String) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(queries::delete_alert_config(&db, &id))
}

#[tauri::command]
pub fn mark_notifications_read(state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    db.connection()
        .execute(
            "UPDATE notification_history SET read_at = ?1 WHERE read_at IS NULL",
            [aim_core::util_time::now_utc()],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_autostart(state: State<'_, Arc<AppState>>, enabled: bool) -> CmdResult<bool> {
    let _ = state;
    crate::set_autostart(enabled);
    Ok(crate::autostart_enabled())
}

#[tauri::command]
pub fn set_overlay_compact(state: State<'_, Arc<AppState>>, compact: bool) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let mut settings = AppSettings::load(&db);
    settings.overlay.compact = compact;
    map_err(settings.save(&db))?;
    drop(db);
    crate::apply_overlay_settings(&state);
    Ok(())
}

#[tauri::command]
pub fn set_overlay_content_height(state: State<'_, Arc<AppState>>, height: f64) -> CmdResult<()> {
    crate::fit_overlay_to_content(&state, height);
    Ok(())
}

#[tauri::command]
pub fn set_overlay_visible(state: State<'_, Arc<AppState>>, visible: bool) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let mut settings = AppSettings::load(&db);
    settings.overlay.enabled = visible;
    map_err(settings.save(&db))?;
    drop(db);
    crate::apply_overlay_settings(&state);
    Ok(())
}

#[tauri::command]
pub fn open_main_window(state: State<'_, Arc<AppState>>, page: Option<String>) -> CmdResult<()> {
    crate::show_main_window(&state, page.as_deref());
    Ok(())
}

#[tauri::command]
pub fn hide_to_tray(state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    crate::hide_main_window(&state);
    Ok(())
}

#[tauri::command]
pub fn quit_app(state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    crate::quit_app(&state);
    Ok(())
}

#[tauri::command]
pub fn export_data(state: State<'_, Arc<AppState>>, format: String, path: Option<String>) -> CmdResult<String> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let out = match path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => {
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            let ext = if format == "csv" { "csv" } else { "json" };
            state.env.app_data_dir().join(format!("export-{stamp}.{ext}"))
        }
    };
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    match format.as_str() {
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
                "app": "AI Usage Monitor",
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

#[tauri::command]
pub fn backup_database(state: State<'_, Arc<AppState>>, path: Option<String>) -> CmdResult<String> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    let out = match path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => {
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            state.env.app_data_dir().join(format!("backup-{stamp}.db"))
        }
    };
    let size = map_err(db.backup_to(&out))?;
    let _ = size;
    Ok(out.display().to_string())
}

#[tauri::command]
pub fn restore_database(state: State<'_, Arc<AppState>>, path: String) -> CmdResult<()> {
    let mut db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(db.restore_from(&PathBuf::from(&path)))?;
    // Re-seed reference data so a backup from an older schema is upgraded cleanly.
    let settings = AppSettings::load(&db);
    let engine = Engine::new(&db, settings, state.env.clone(), &state.http, state.secrets.as_ref());
    map_err(engine.ensure_reference_data())
}

#[tauri::command]
pub fn open_data_folder(state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    crate::open_path(&state.env.app_data_dir());
    Ok(())
}

#[tauri::command]
pub fn open_log_file(state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    match &state.log_path {
        Some(p) => crate::open_path(p),
        None => return err("no log file is configured"),
    }
    Ok(())
}

#[tauri::command]
pub fn save_price(state: State<'_, Arc<AppState>>, price: PriceRow) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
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

#[tauri::command]
pub fn delete_price(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let db = state.db.lock().map_err(|_| "database lock poisoned".to_string())?;
    map_err(pricing::delete_price(&db, id))?;
    map_err(pricing::reprice_usage(&db)).map(|_| ())
}
