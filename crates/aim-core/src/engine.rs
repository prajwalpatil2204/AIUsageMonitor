//! The collection engine: runs provider adapters, persists their results, applies
//! the quota engine and produces notification events.
//!
//! This is the single place where "collect → normalise → persist → alert"
//! happens. It is used identically by the desktop app, the background scheduler
//! and the headless CLI, which keeps behaviour consistent and testable.

use crate::db::repo::{self, IntegrationUpdate, PersistOutcome, ResetEvent};
use crate::db::Database;
use crate::error::Result;
use crate::notifications::{self, PendingNotification};
use crate::paths::PathEnv;
use crate::providers::common::http::HttpClient;
use crate::providers::{registry, CollectContext, ProviderAdapter, ProviderConfig};
use crate::quota::{add_forecasts, build_overview, QuotaOverview};
use crate::security::SecretStore;
use crate::settings::{AppSettings, NotificationSettings};
use crate::types::*;
use crate::usage;
use crate::util_time::now_utc;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::Instant;

/// Trigger name of collections started by the file watcher.
pub const TRIGGER_FILE_CHANGE: &str = "file-change";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRunOutcome {
    pub provider_id: String,
    pub display_name: String,
    pub state: IntegrationState,
    pub detected: bool,
    pub usage_added: usize,
    pub quotas_added: usize,
    pub sessions_added: usize,
    pub message: Option<String>,
    pub error: Option<String>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectSummary {
    pub started_at: String,
    pub finished_at: String,
    pub duration_ms: i64,
    pub trigger: String,
    pub providers: Vec<ProviderRunOutcome>,
    pub notifications: Vec<PendingNotification>,
    pub total_usage_added: usize,
    pub total_quotas_added: usize,
}

thread_local! {
    static READER_RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// True while this thread runs a reader. Its crash is caught and reported as
/// that provider's error, so a panic hook must not treat it as fatal.
pub fn reader_running() -> bool {
    READER_RUNNING.get()
}

/// Runs one reader. A crash inside it becomes that provider's error and never
/// stops the other providers or the app.
fn read_provider(adapter: &dyn ProviderAdapter, ctx: &CollectContext<'_>) -> CollectionResult {
    READER_RUNNING.set(true);
    let result = catch_unwind(AssertUnwindSafe(|| adapter.collect(ctx)));
    READER_RUNNING.set(false);
    result.unwrap_or_else(|panic| {
        let reason = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("no details");
        tracing::error!(provider = adapter.id(), reason, "reader crashed");
        CollectionResult {
            tool_id: adapter.tool_id().to_string(),
            detected: true,
            error: Some(format!("The data could not be read: {reason}")),
            ..Default::default()
        }
    })
}

/// A folder whose changes start a collection of one provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedFolder {
    pub path: PathBuf,
    pub provider_id: &'static str,
    pub recursive: bool,
}

pub struct Engine<'a> {
    pub db: &'a Database,
    pub settings: AppSettings,
    pub env: PathEnv,
    pub http: &'a dyn HttpClient,
    pub secrets: &'a dyn SecretStore,
}

impl<'a> Engine<'a> {
    pub fn new(
        db: &'a Database,
        settings: AppSettings,
        env: PathEnv,
        http: &'a dyn HttpClient,
        secrets: &'a dyn SecretStore,
    ) -> Engine<'a> {
        Engine { db, settings, env, http, secrets }
    }

    /// Creates the provider/tool rows for every built-in integration so the UI
    /// can list and configure providers before the first collection ran.
    pub fn ensure_reference_data(&self) -> Result<()> {
        for adapter in registry() {
            let kind = if adapter.capabilities().requires_network && adapter.capabilities().requires_credentials {
                "api"
            } else {
                "subscription"
            };
            repo::ensure_provider(self.db, adapter.id(), adapter.display_name(), kind)?;
            repo::ensure_tool(self.db, adapter.tool_id(), adapter.display_name())?;
            let sources: Vec<String> = Vec::new();
            repo::update_integration_state(
                self.db,
                &IntegrationUpdate {
                    provider_id: adapter.id(),
                    enabled: self.settings.provider_enabled(adapter.id()),
                    state: if self.settings.provider_enabled(adapter.id()) {
                        IntegrationState::NotDetected
                    } else {
                        IntegrationState::Disabled
                    },
                    detected: false,
                    plan: None,
                    account_label: None,
                    sources: &sources,
                    message: None,
                    error: None,
                    success: false,
                },
            )?;
        }
        repo::ensure_default_alerts(self.db, &self.settings.notifications.thresholds)?;
        // New built-in prices also apply to usage recorded before they existed.
        if crate::pricing::seed_builtin_prices(self.db)? > 0 {
            crate::pricing::reprice_usage(self.db)?;
        }
        Ok(())
    }

    /// Notification settings with the rules from the Alerts page applied. The
    /// rules decide which events fire; the master switch and cooldown stay in
    /// Settings.
    fn effective_notifications(&self) -> NotificationSettings {
        let mut effective = self.settings.notifications.clone();
        let rows = match repo::queries::list_alert_configs(self.db) {
            Ok(rows) if !rows.is_empty() => rows,
            _ => return effective,
        };
        let enabled = |kind: AlertKind, fallback: bool| {
            rows.iter().find(|r| r.kind == kind.as_str()).map(|r| r.enabled).unwrap_or(fallback)
        };
        effective.notify_on_run_out = enabled(AlertKind::RunsOut, effective.notify_on_run_out);
        effective.notify_on_unusual_use = enabled(AlertKind::UnusualUse, effective.notify_on_unusual_use);
        effective.notify_weekly_summary = enabled(AlertKind::WeeklySummary, effective.notify_weekly_summary);
        effective.notify_on_reset = enabled(AlertKind::QuotaReset, effective.notify_on_reset);
        effective.notify_on_disconnect = enabled(AlertKind::ProviderDisconnected, effective.notify_on_disconnect);
        effective.notify_on_collection_failure =
            enabled(AlertKind::CollectionFailure, effective.notify_on_collection_failure);
        effective.notify_on_stale_data = enabled(AlertKind::StaleData, effective.notify_on_stale_data);
        let mut thresholds: Vec<f64> = rows
            .iter()
            .filter(|r| r.enabled && r.kind == AlertKind::Threshold.as_str())
            .filter_map(|r| r.threshold)
            .collect();
        thresholds.sort_by(f64::total_cmp);
        thresholds.dedup();
        effective.thresholds = thresholds;
        effective
    }

    fn config_for(&self, provider_id: &str) -> ProviderConfig {
        let mut config = ProviderConfig::default();
        if let Ok(rows) = repo::queries::list_integrations(self.db) {
            if let Some(row) = rows.into_iter().find(|r| r.provider_id == provider_id) {
                if let Ok(parsed) = serde_json::from_str::<ProviderConfig>(&row.config_json) {
                    config = parsed;
                }
            }
        }
        // Directory overrides from Settings win over per-provider config.
        match provider_id {
            ProviderId::CLAUDE => {
                if let Some(dir) = &self.settings.claude_dir_override {
                    config.values.insert("claudeDir".into(), dir.clone());
                }
                // Claude's limits are read from OpenCode's database.
                if let Some(dir) = self.config_for(ProviderId::OPENCODE).get("opencodeDir") {
                    config.values.insert("opencodeDir".into(), dir.to_string());
                }
            }
            ProviderId::OPENAI_CODEX => {
                if let Some(dir) = &self.settings.codex_dir_override {
                    config.values.insert("codexDir".into(), dir.clone());
                }
            }
            ProviderId::OPENCODE => {
                if let Some(dir) = &self.settings.opencode_dir_override {
                    config.values.insert("opencodeDir".into(), dir.clone());
                }
            }
            _ => {}
        }
        config
    }

    /// The folders the tools write to, including the ones the user configured.
    pub fn watched_folders(&self) -> Vec<WatchedFolder> {
        let configured = |id: &str, key: &str| {
            self.config_for(id).get(key).map(|raw| crate::paths::expand_tilde(&self.env, raw))
        };
        let claude = configured(ProviderId::CLAUDE, "claudeDir").unwrap_or_else(|| self.env.claude_dir());
        let codex = configured(ProviderId::OPENAI_CODEX, "codexDir").unwrap_or_else(|| self.env.codex_dir());
        let opencode = configured(ProviderId::OPENCODE, "opencodeDir")
            .map(|dir| vec![dir])
            .unwrap_or_else(|| self.env.opencode_dirs());
        let folder = |path, provider_id, recursive| WatchedFolder { path, provider_id, recursive };
        let mut out = vec![
            folder(claude.join("projects"), ProviderId::CLAUDE, true),
            folder(codex.join("sessions"), ProviderId::OPENAI_CODEX, true),
            folder(codex.join("archived_sessions"), ProviderId::OPENAI_CODEX, true),
        ];
        out.extend(opencode.into_iter().map(|dir| folder(dir, ProviderId::OPENCODE, false)));
        for tool in crate::providers::local::TOOLS {
            out.extend(tool.found_folders(&self.env).into_iter().map(|dir| folder(dir, tool.id, true)));
        }
        out
    }

    /// Runs every enabled collector once.
    pub fn collect_all(&self, trigger: &str) -> Result<CollectSummary> {
        let started = now_utc();
        let started_instant = Instant::now();
        let mut outcomes = Vec::new();
        let mut resets: Vec<ResetEvent> = Vec::new();
        let mut all_pending: Vec<PendingNotification> = Vec::new();
        let now = chrono::Utc::now();
        let cursors = repo::load_cursors(self.db)?;

        for adapter in registry() {
            let provider_id = adapter.id().to_string();
            if !self.settings.provider_enabled(&provider_id) {
                let sources: Vec<String> = Vec::new();
                repo::update_integration_state(
                    self.db,
                    &IntegrationUpdate {
                        provider_id: &provider_id,
                        enabled: false,
                        state: IntegrationState::Disabled,
                        detected: false,
                        plan: None,
                        account_label: None,
                        sources: &sources,
                        message: Some("Disabled on the Providers page"),
                        error: None,
                        success: false,
                    },
                )?;
                continue;
            }
            let config = self.config_for(&provider_id);
            let ctx = CollectContext {
                env: &self.env,
                settings: &self.settings,
                config,
                http: self.http,
                secrets: self.secrets,
                now,
                cursors: &cursors,
            };
            let outcome = self.run_one(adapter.as_ref(), &ctx, trigger)?;
            outcomes.push(outcome.0);
            resets.extend(outcome.1);
            all_pending.extend(outcome.2);
        }

        // Quota-based notifications are evaluated across everything we know.
        let stored_quotas = repo::queries::latest_quotas(self.db)?;
        let mut evaluated: Vec<_> = stored_quotas
            .into_iter()
            .map(|q| crate::quota::evaluate_record(q, now, self.settings.stale_after_secs))
            .collect();
        let name_of = |id: &str| crate::models::provider_display_name(id);
        let rules = self.effective_notifications();
        add_forecasts(self.db, &mut evaluated, now)?;
        all_pending.extend(notifications::threshold_notifications(&evaluated, &rules, &name_of));
        all_pending.extend(notifications::run_out_notifications(&evaluated, &rules, &name_of, now));
        all_pending.extend(notifications::reset_notifications(&resets, &rules, &name_of));
        all_pending.extend(notifications::stale_notification(&evaluated, &rules, &name_of));
        all_pending.extend(notifications::usage_notifications(self.db, &rules, now.with_timezone(&chrono::Local))?);
        for outcome in &outcomes {
            if let Some(err) = &outcome.error {
                if let Some(n) = notifications::failure_notification(self.db, &outcome.provider_id, err, &rules, &name_of) {
                    all_pending.push(n);
                }
            }
        }
        let new_notifications = notifications::persist_new(self.db, all_pending)?;

        let total_usage_added = outcomes.iter().map(|o| o.usage_added).sum();
        let total_quotas_added = outcomes.iter().map(|o| o.quotas_added).sum();

        Ok(CollectSummary {
            started_at: started,
            finished_at: now_utc(),
            duration_ms: started_instant.elapsed().as_millis() as i64,
            trigger: trigger.to_string(),
            providers: outcomes,
            total_usage_added,
            total_quotas_added,
            notifications: new_notifications,
        })
    }

    /// Runs a single collector by provider id. File changes never run a disabled
    /// provider; an explicit request from the user still does.
    pub fn collect_provider(&self, provider_id: &str, trigger: &str) -> Result<Option<(ProviderRunOutcome, Vec<PendingNotification>)>> {
        let Some(adapter) = crate::providers::find_adapter(provider_id) else {
            return Ok(None);
        };
        if trigger == TRIGGER_FILE_CHANGE && !self.settings.provider_enabled(provider_id) {
            return Ok(None);
        }
        let now = chrono::Utc::now();
        let cursors = repo::load_cursors(self.db)?;
        let config = self.config_for(provider_id);
        let ctx = CollectContext {
            env: &self.env,
            settings: &self.settings,
            config,
            http: self.http,
            secrets: self.secrets,
            now,
            cursors: &cursors,
        };
        let (outcome, resets, pending) = self.run_one(adapter.as_ref(), &ctx, trigger)?;
        let mut pending = pending;
        let stored_quotas = repo::queries::latest_quotas(self.db)?;
        let mut evaluated: Vec<_> = stored_quotas
            .into_iter()
            .filter(|q| q.provider_id.as_str() == provider_id)
            .map(|q| crate::quota::evaluate_record(q, now, self.settings.stale_after_secs))
            .collect();
        let name_of = |id: &str| crate::models::provider_display_name(id);
        let rules = self.effective_notifications();
        add_forecasts(self.db, &mut evaluated, now)?;
        pending.extend(notifications::threshold_notifications(&evaluated, &rules, &name_of));
        pending.extend(notifications::run_out_notifications(&evaluated, &rules, &name_of, now));
        pending.extend(notifications::reset_notifications(&resets, &rules, &name_of));
        if let Some(err) = &outcome.error {
            if let Some(n) = notifications::failure_notification(self.db, &outcome.provider_id, err, &rules, &name_of) {
                pending.push(n);
            }
        }
        let new_notifications = notifications::persist_new(self.db, pending)?;
        Ok(Some((outcome, new_notifications)))
    }

    fn run_one(
        &self,
        adapter: &dyn ProviderAdapter,
        ctx: &CollectContext<'_>,
        trigger: &str,
    ) -> Result<(ProviderRunOutcome, Vec<ResetEvent>, Vec<PendingNotification>)> {
        let provider_id = adapter.id().to_string();
        let display_name = adapter.display_name().to_string();
        let previous = repo::queries::list_integrations(self.db)?
            .into_iter()
            .find(|r| r.provider_id == provider_id);
        let was_active = previous.as_ref().map(|p| p.state == "active").unwrap_or(false);

        let started_at = now_utc();
        let started = Instant::now();
        let mut pending: Vec<PendingNotification> = Vec::new();
        let mut resets: Vec<ResetEvent> = Vec::new();

        let mut result = read_provider(adapter, ctx);
        result.provider_id = provider_id.clone();
        // One stable name per integration, whatever the collector filled in.
        result.display_name = display_name.clone();

        let mut persist = PersistOutcome::default();
        if result.error.is_none() || !result.usage.is_empty() || !result.quotas.is_empty() {
            persist = self.persist(&mut result)?;
            resets = persist.resets.clone();
        }
        for cursor in &result.cursors {
            repo::save_cursor(self.db, cursor)?;
        }

        let mut state = result.state.unwrap_or(if result.error.is_some() {
            IntegrationState::Error
        } else if !result.detected {
            IntegrationState::NotDetected
        } else if result.usage.is_empty() && result.quotas.iter().all(|q| !q.has_value()) {
            IntegrationState::Idle
        } else {
            IntegrationState::Active
        });

        // Collectors report Idle whenever a pass finds no NEW records. For
        // local-history integrations that already tracked requests, keep the
        // integration Active and show the all-time total in the message.
        if result.detected && result.error.is_none() && adapter.capabilities().local_usage_records {
            let tool_id = adapter.tool_id();
            let total: i64 = self
                .db
                .connection()
                .query_row("SELECT COUNT(*) FROM usage_records WHERE tool_id = ?1 OR via_tool_id = ?1", [tool_id], |r| r.get(0))
                .unwrap_or(0);
            let since = (chrono::Utc::now() - chrono::Duration::hours(24))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let recent: i64 = self
                .db
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM usage_records WHERE (tool_id = ?1 OR via_tool_id = ?1) AND ts >= ?2",
                    rusqlite::params![tool_id, since],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if state == IntegrationState::Idle && recent > 0 {
                state = IntegrationState::Active;
            }
            if total > 0 {
                let tracked = format!("{total} request(s) tracked in total");
                result.message = Some(match result.message.take().filter(|base| !base.is_empty()) {
                    Some(base) => format!("{base} · {tracked}"),
                    None => tracked,
                });
            }
        }

        repo::update_integration_state(
            self.db,
            &IntegrationUpdate {
                provider_id: &provider_id,
                enabled: self.settings.provider_enabled(&provider_id),
                state,
                detected: result.detected,
                plan: result.plan.as_deref(),
                account_label: result.account_label.as_deref(),
                sources: &result.sources,
                message: result.message.as_deref(),
                error: result.error.as_deref(),
                success: result.error.is_none(),
            },
        )?;
        if result.detected && (result.plan.is_some() || result.account_label.is_some()) {
            repo::upsert_account(
                self.db,
                &provider_id,
                result.account_label.as_deref(),
                result.plan.as_deref(),
                result.account_label.as_deref(),
            )?;
        }

        // Provider disconnected (was working, now no longer detected).
        let available = matches!(state, IntegrationState::Active | IntegrationState::Idle);
        let name_of = |id: &str| crate::models::provider_display_name(id);
        let rules = self.effective_notifications();
        if let Some(n) = notifications::disconnect_notification(&provider_id, was_active, available, &rules, &name_of) {
            pending.push(n);
        }

        let duration_ms = started.elapsed().as_millis() as i64;
        // Most runs find nothing new, and a lasting problem fails every time: only
        // new data and new failures are worth a row.
        let known_error = previous.as_ref().and_then(|p| p.last_error.as_deref());
        let new_failure = result.error.is_some() && result.error.as_deref() != known_error;
        if persist.usage_added + persist.quotas_added > 0 || new_failure {
            repo::record_sync(
                self.db,
                &provider_id,
                trigger,
                &started_at,
                duration_ms,
                persist.usage_added,
                persist.quotas_added,
                result.error.as_deref(),
            )?;
        }

        Ok((
            ProviderRunOutcome {
                provider_id,
                display_name,
                state,
                detected: result.detected,
                usage_added: persist.usage_added,
                quotas_added: persist.quotas_added,
                sessions_added: persist.sessions_added,
                message: result.message.clone(),
                error: result.error.clone(),
                duration_ms,
            },
            resets,
            pending,
        ))
    }

    /// Writes one collection result into the database (transaction-safe).
    pub fn persist(&self, result: &mut CollectionResult) -> Result<PersistOutcome> {
        let mut outcome = PersistOutcome::default();
        let tx = self.db.begin()?;
        repo::ensure_provider(self.db, &result.provider_id, &result.display_name, "subscription")?;
        repo::ensure_tool(self.db, &result.tool_id, &result.display_name)?;
        for model in &result.models {
            repo::ensure_model(
                self.db,
                model.provider_id.as_str(),
                &model.model_id,
                &model.display_name,
                model.first_seen_at.as_deref(),
            )?;
        }
        for session in &result.sessions {
            if repo::upsert_session(self.db, session)? {
                outcome.sessions_added += 1;
            }
        }
        for record in result.usage.iter_mut() {
            // Insert only: usage may belong to a provider that is also an
            // integration ("anthropic"), whose name must not be overwritten.
            repo::ensure_provider_insert_only(
                self.db,
                record.provider_id.as_str(),
                &crate::models::provider_display_name(record.provider_id.as_str()),
                "api",
            )?;
            usage::enrich(self.db, record)?;
            if repo::insert_usage_record_counted(self.db, record)? {
                outcome.usage_added += 1;
            }
        }
        for quota in &result.quotas {
            if repo::newer_reading_exists(self.db, quota)? {
                // The plan came with the same old reading.
                result.plan = None;
                continue;
            }
            let (added, reset) = repo::insert_quota_snapshot(self.db, quota)?;
            if added {
                outcome.quotas_added += 1;
            }
            if let Some(r) = reset {
                outcome.resets.push(r);
            }
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Current quota view used by the overlay and dashboard.
    pub fn quota_overview(&self) -> Result<QuotaOverview> {
        let stored = repo::queries::latest_quotas(self.db)?;
        let now = chrono::Utc::now();
        let mut overview = build_overview(stored, now, self.settings.stale_after_secs);
        add_forecasts(self.db, overview.providers.iter_mut().flat_map(|p| &mut p.quotas), now)?;
        Ok(overview)
    }

    /// Applies the configured retention policy (never deletes history when the
    /// retention window is 0 / "keep forever").
    pub fn apply_retention(&self) -> Result<(usize, usize, usize)> {
        repo::queries::apply_retention(self.db, &self.settings.retention)
    }
}

/// Serialisable status of the whole monitoring service, shown in the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorStatus {
    pub running: bool,
    pub collecting: bool,
    pub last_run_at: Option<String>,
    pub last_run_duration_ms: Option<i64>,
    pub last_error: Option<String>,
    pub refresh_interval_secs: u64,
    pub next_run_at: Option<String>,
    pub providers_active: usize,
    pub providers_total: usize,
    pub schema_version: i64,
    pub database_path: Option<String>,
    pub collecting_providers: Vec<String>,
}

/// Map of provider id → display name, handy for the UI.
pub fn provider_names() -> BTreeMap<String, String> {
    registry()
        .into_iter()
        .map(|a| (a.id().to_string(), a.display_name().to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{HostOs, PathEnv};
    use crate::providers::common::http::MockHttpClient;
    use crate::security::{MemorySecretStore, SecretStore};
    use chrono::TimeZone;

    fn engine_fixture<'a>(
        db: &'a Database,
        env: PathEnv,
        http: &'a MockHttpClient,
        secrets: &'a MemorySecretStore,
    ) -> Engine<'a> {
        Engine::new(db, AppSettings::default(), env, http, secrets)
    }

    #[test]
    fn reference_data_is_created_for_every_adapter() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let rows = repo::queries::list_integrations(&db).unwrap();
        assert!(rows.len() >= 9, "every built-in adapter has a configuration row");
        assert!(repo::queries::list_alert_configs(&db).unwrap().len() >= 5);
        assert!(!crate::pricing::list_prices(&db).unwrap().is_empty());
    }

    #[test]
    fn collection_on_an_empty_machine_never_fabricates_numbers() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let summary = engine.collect_all("manual").unwrap();
        assert!(summary.providers.len() >= 9);
        assert_eq!(summary.total_usage_added, 0);
        assert_eq!(summary.total_quotas_added, 0, "nothing detected -> no quota rows invented");
        let overview = engine.quota_overview().unwrap();
        assert!(!overview.any_provider_reported);
        assert!(overview.most_restrictive_provider.is_none());
    }

    #[test]
    fn collecting_twice_does_not_duplicate_usage() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join("s.jsonl"),
            "{\"type\":\"assistant\",\"sessionId\":\"s1\",\"requestId\":\"r1\",\"timestamp\":\"2026-12-25T10:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-4-5\",\"usage\":{\"input_tokens\":100,\"output_tokens\":10}}}\n",
        )
        .unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let first = engine.collect_all("manual").unwrap();
        let second = engine.collect_all("manual").unwrap();
        assert_eq!(first.total_usage_added, 1);
        assert_eq!(second.total_usage_added, 0, "second run adds nothing");
        let claude = repo::queries::list_integrations(&db)
            .unwrap()
            .into_iter()
            .find(|r| r.provider_id == "anthropic")
            .unwrap();
        assert_eq!(claude.display_name, "Claude Code", "usage records do not rename the integration");
        let count: i64 = db.connection().query_row("SELECT COUNT(*) FROM usage_records", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        let totals = repo::queries::usage_totals(&db, &Default::default()).unwrap();
        assert_eq!(totals.requests, 1);
        assert!(totals.estimated_cost_usd > 0.0, "cost estimate computed from the price table");
    }

    #[test]
    fn disabled_providers_are_skipped_and_history_survives() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join("s.jsonl"),
            "{\"type\":\"assistant\",\"sessionId\":\"s1\",\"requestId\":\"r1\",\"timestamp\":\"2026-12-25T10:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-4-5\",\"usage\":{\"input_tokens\":100,\"output_tokens\":10}}}\n",
        )
        .unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        {
            let engine = engine_fixture(&db, env.clone(), &http, &secrets);
            engine.ensure_reference_data().unwrap();
            engine.collect_all("manual").unwrap();
        }
        let mut settings = AppSettings::default();
        settings.disabled_providers = vec!["anthropic".into()];
        let engine = Engine::new(&db, settings, env, &http, &secrets);
        let summary = engine.collect_all("manual").unwrap();
        assert!(!summary.providers.iter().any(|p| p.provider_id == "anthropic"));
        let count: i64 = db.connection().query_row("SELECT COUNT(*) FROM usage_records", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1, "history is never deleted when a provider is disconnected");
        let row = repo::queries::list_integrations(&db)
            .unwrap()
            .into_iter()
            .find(|r| r.provider_id == "anthropic")
            .unwrap();
        assert_eq!(row.state, "disabled");
    }

    #[test]
    fn quota_overview_reflects_stored_provider_reported_quota() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let day = home.join(".codex").join("sessions").join("2026").join("12").join("25");
        std::fs::create_dir_all(&day).unwrap();
        // The event is one hour old and both windows reset *after* the event
        // (primary +5h, secondary +7d), so the fixture is valid whenever the
        // suite runs — reset epochs must never be hardcoded.
        let event = chrono::Utc::now() - chrono::Duration::hours(1);
        let event_s = event.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let primary_reset = (event + chrono::Duration::hours(5)).timestamp();
        let secondary_reset = (event + chrono::Duration::days(7)).timestamp();
        let line = format!(
            "{{\"timestamp\":\"{event_s}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_limits\":{{\"plan_type\":\"plus\",\"primary\":{{\"used_percent\":91,\"window_minutes\":300,\"resets_at\":{primary_reset}}},\"secondary\":{{\"used_percent\":17,\"window_minutes\":10080,\"resets_at\":{secondary_reset}}}}}}}}}\n"
        );
        std::fs::write(day.join("rollout-a.jsonl"), &line).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let summary = engine.collect_all("manual").unwrap();
        assert!(summary.total_quotas_added >= 2);
        let overview = engine.quota_overview().unwrap();
        assert!(overview.any_provider_reported);
        let codex = overview.providers.iter().find(|p| p.provider_id == "openai-codex").unwrap();
        assert!(codex.has_provider_reported_data);
        assert_eq!(codex.tightest_remaining_percent, Some(9.0));
    }

    #[test]
    fn second_pass_with_nothing_new_reports_active_with_tracked_total() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&proj).unwrap();
        let ts = (chrono::Utc::now() - chrono::Duration::hours(1))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let line = format!(
            "{{\"type\":\"assistant\",\"sessionId\":\"s1\",\"requestId\":\"r1\",\"timestamp\":\"{ts}\",\"message\":{{\"id\":\"m1\",\"model\":\"claude-opus-4-5\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":10}}}}}}\n"
        );
        std::fs::write(proj.join("s.jsonl"), line).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();

        let first = engine.collect_all("manual").unwrap();
        let first_claude = first.providers.iter().find(|p| p.provider_id == "anthropic").unwrap();
        assert_eq!(first_claude.state, IntegrationState::Active);
        assert_eq!(first_claude.usage_added, 1);

        let second = engine.collect_all("manual").unwrap();
        let second_claude = second.providers.iter().find(|p| p.provider_id == "anthropic").unwrap();
        assert_eq!(second_claude.usage_added, 0, "second pass finds nothing new");
        assert_eq!(
            second_claude.state,
            IntegrationState::Active,
            "recent tracked usage keeps an integration active across idle passes"
        );
        let msg = second_claude.message.as_deref().unwrap_or_default();
        assert!(msg.contains("1 request(s) tracked in total"), "message was: {msg}");
        let stored = repo::queries::list_integrations(&db)
            .unwrap()
            .into_iter()
            .find(|r| r.provider_id == "anthropic")
            .unwrap();
        assert_eq!(stored.state, "active");
        assert!(stored.message.unwrap_or_default().contains("1 request(s) tracked in total"));
    }

    #[test]
    fn single_provider_collection_works_independently() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let (outcome, _) = engine.collect_provider("opencode", "manual").unwrap().unwrap();
        assert_eq!(outcome.provider_id, "opencode");
        assert!(!outcome.detected);
        assert!(engine.collect_provider("nope", "manual").unwrap().is_none());
    }

    #[test]
    fn file_changes_do_not_run_a_disabled_provider() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let mut settings = AppSettings::default();
        settings.disabled_providers = vec!["opencode".into()];
        let engine = Engine::new(&db, settings, env, &http, &secrets);
        engine.ensure_reference_data().unwrap();
        assert!(engine.collect_provider("opencode", TRIGGER_FILE_CHANGE).unwrap().is_none());
        assert!(engine.collect_provider("opencode", "manual").unwrap().is_some());
    }

    #[test]
    fn alert_rules_decide_which_notifications_fire() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        assert_eq!(engine.effective_notifications().thresholds, vec![50.0, 75.0, 90.0, 95.0], "no rules: settings apply");

        engine.ensure_reference_data().unwrap();
        for mut row in repo::queries::list_alert_configs(&db).unwrap() {
            if row.threshold == Some(90.0) || row.kind == "quota-reset" {
                row.enabled = false;
                repo::queries::upsert_alert_config(&db, &row).unwrap();
            }
        }
        repo::queries::upsert_alert_config(
            &db,
            &repo::queries::AlertConfigRow {
                id: "threshold-85".into(),
                provider_id: None,
                kind: "threshold".into(),
                threshold: Some(85.0),
                enabled: true,
                cooldown_minutes: 30,
            },
        )
        .unwrap();
        let rules = engine.effective_notifications();
        assert_eq!(rules.thresholds, vec![50.0, 75.0, 85.0, 95.0]);
        assert!(!rules.notify_on_reset);
        assert!(rules.notify_on_disconnect);
        assert!(!rules.notify_on_stale_data);
    }

    #[test]
    fn retention_defaults_keep_everything() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let engine = engine_fixture(&db, env, &http, &secrets);
        let (usage_deleted, _, _) = engine.apply_retention().unwrap();
        assert_eq!(usage_deleted, 0);
    }

    #[test]
    fn provider_names_cover_registry() {
        let names = provider_names();
        assert_eq!(names.get("anthropic").map(|s| s.as_str()), Some("Claude Code"));
        assert!(chrono::Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).single().is_some());
    }

    /// One Codex reading of the weekly limit, `hours` ago.
    fn codex_reading(hours: i64, used: i64, plan: &str) -> String {
        let at = (chrono::Utc::now() - chrono::Duration::hours(hours)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let reset = (chrono::Utc::now() + chrono::Duration::days(2)).timestamp();
        format!(
            "{{\"timestamp\":\"{at}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_limits\":{{\"plan_type\":\"{plan}\",\"primary\":{{\"used_percent\":{used},\"window_minutes\":10080,\"resets_at\":{reset}}}}}}}}}\n"
        )
    }

    #[test]
    fn an_archived_codex_file_does_not_replace_the_newest_limit() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join(".codex").join("sessions");
        let archive = dir.path().join(".codex").join("archived_sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(sessions.join("rollout-old.jsonl"), codex_reading(48, 10, "free")).unwrap();
        std::fs::write(sessions.join("rollout-new.jsonl"), codex_reading(1, 90, "plus")).unwrap();
        let (http, secrets) = (MockHttpClient::new(), MemorySecretStore::new());
        let engine = engine_fixture(&db, PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap()), &http, &secrets);
        engine.ensure_reference_data().unwrap();
        engine.collect_all("manual").unwrap();

        std::fs::rename(sessions.join("rollout-old.jsonl"), archive.join("rollout-old.jsonl")).unwrap();
        let second = engine.collect_all("manual").unwrap();
        assert!(second.notifications.iter().all(|n| !n.title.contains("reset")), "no reset happened");
        let used = repo::queries::latest_quotas(&db)
            .unwrap()
            .into_iter()
            .find(|q| q.provider_id.as_str() == ProviderId::OPENAI_CODEX)
            .unwrap()
            .used_percent;
        assert_eq!(used, Some(90.0));
        let rows = repo::queries::list_integrations(&db).unwrap();
        let codex = rows.iter().find(|r| r.provider_id == ProviderId::OPENAI_CODEX).unwrap();
        assert_eq!(codex.plan.as_deref(), Some("ChatGPT Plus"));
    }

    #[test]
    fn a_growing_openai_day_is_counted_once() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for(ProviderId::OPENAI_API), "key").unwrap();
        let day = chrono::Utc::now().timestamp() / 86_400 * 86_400;
        for tokens in [1000, 2000, 3000] {
            let body = format!(
                "{{\"data\":[{{\"start_time\":{day},\"results\":[{{\"model\":\"gpt-5\",\"input_tokens\":{tokens},\"output_tokens\":0}}]}}]}}"
            );
            let http = MockHttpClient::new().with_json("https://api.openai.com/v1/organization/usage", 200, &body);
            let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
            let engine = engine_fixture(&db, env, &http, &secrets);
            engine.ensure_reference_data().unwrap();
            engine.collect_provider(ProviderId::OPENAI_API, "manual").unwrap();
        }
        let (provider_id, tool_id) = crate::providers::usage_scope(ProviderId::OPENAI_API);
        let page = repo::queries::UsageFilter { provider_id, tool_id, ..Default::default() };
        let totals = repo::queries::usage_totals(&db, &page).unwrap();
        assert_eq!((totals.requests, totals.total_tokens), (1, 3000), "the page of the integration shows it");
    }

    struct CrashingReader;

    impl ProviderAdapter for CrashingReader {
        fn id(&self) -> &'static str {
            ProviderId::CUSTOM
        }
        fn display_name(&self) -> &'static str {
            "Crashing"
        }
        fn tool_id(&self) -> &'static str {
            ToolId::CUSTOM
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::default()
        }
        fn description(&self) -> &'static str {
            "Crashes on every read"
        }
        fn collect(&self, _ctx: &CollectContext<'_>) -> CollectionResult {
            assert!(reader_running());
            panic!("bad value")
        }
    }

    #[test]
    fn a_crashing_reader_is_reported_and_a_lasting_failure_recorded_once() {
        let db = Database::open_in_memory().unwrap();
        let (http, secrets) = (MockHttpClient::new(), MemorySecretStore::new());
        let engine = engine_fixture(&db, PathEnv::for_test(HostOs::Linux, "/nowhere"), &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext {
            env: &engine.env,
            settings: &engine.settings,
            config: ProviderConfig::default(),
            http: &http,
            secrets: &secrets,
            now: chrono::Utc::now(),
            cursors: &cursors,
        };
        for _ in 0..3 {
            let (outcome, _, _) = engine.run_one(&CrashingReader, &ctx, "manual").unwrap();
            assert_eq!(outcome.state, IntegrationState::Error);
            assert!(outcome.error.unwrap().contains("bad value"));
        }
        assert!(!reader_running());
        assert_eq!(repo::queries::recent_syncs(&db, 10).unwrap().len(), 1);
    }

    #[test]
    fn runs_without_news_are_not_recorded() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join(".codex").join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("rollout-a.jsonl"), codex_reading(1, 40, "plus")).unwrap();
        let (http, secrets) = (MockHttpClient::new(), MemorySecretStore::new());
        let engine = engine_fixture(&db, PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap()), &http, &secrets);
        engine.ensure_reference_data().unwrap();
        for _ in 0..3 {
            engine.collect_all("schedule").unwrap();
        }
        let runs = repo::queries::recent_syncs(&db, 100).unwrap();
        assert_eq!(runs.len(), 1, "only the run that found the limit");
        assert_eq!((runs[0].provider_id.as_str(), runs[0].quotas_added, runs[0].ok), (ProviderId::OPENAI_CODEX, 1, true));
    }

    #[test]
    fn a_configured_folder_is_used_everywhere() {
        let db = Database::open_in_memory().unwrap();
        let (http, secrets) = (MockHttpClient::new(), MemorySecretStore::new());
        let engine = engine_fixture(&db, PathEnv::for_test(HostOs::Linux, "/home/dev"), &http, &secrets);
        engine.ensure_reference_data().unwrap();
        let paths = |provider: &str| -> Vec<PathBuf> {
            engine.watched_folders().into_iter().filter(|w| w.provider_id == provider).map(|w| w.path).collect()
        };
        assert_eq!(paths(ProviderId::OPENCODE), engine.env.opencode_dirs());
        assert_eq!(paths(ProviderId::CLAUDE), [engine.env.claude_projects_dir()]);

        repo::set_integration_config(&db, ProviderId::OPENCODE, r#"{"values":{"opencodeDir":"/data/oc"}}"#).unwrap();
        repo::set_integration_config(&db, ProviderId::CLAUDE, r#"{"values":{"claudeDir":"~/work/claude"}}"#).unwrap();
        assert_eq!(paths(ProviderId::OPENCODE), [PathBuf::from("/data/oc")]);
        assert_eq!(paths(ProviderId::CLAUDE), [PathBuf::from("/home/dev/work/claude").join("projects")]);
        assert_eq!(
            engine.config_for(ProviderId::CLAUDE).get("opencodeDir"),
            Some("/data/oc"),
            "Claude's limits are read from the same folder"
        );
    }
}
