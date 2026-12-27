//! Shared application state, collection runs and the background workers.
//! Nothing here touches a window: the interface is told to reload through the
//! `on_change` hook.

use crate::win;
use aim_core::db::Database;
use aim_core::engine::{CollectSummary, Engine, MonitorStatus, TRIGGER_FILE_CHANGE};
use aim_core::paths::PathEnv;
use aim_core::providers::common::http::UreqClient;
use aim_core::scheduler::{provider_for_path, Debouncer, Schedule, SingleFlight};
use aim_core::security::SecretStore;
use aim_core::settings::AppSettings;
use aim_core::{AimError, Result};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Status of the last and next collection run.
#[derive(Debug, Default)]
pub struct MonitorShared {
    pub last_run_at: Option<String>,
    pub last_run_duration_ms: Option<i64>,
    pub last_error: Option<String>,
    pub next_run_at: Option<String>,
    pub collecting: bool,
    pub collecting_providers: Vec<String>,
    pub providers_active: usize,
    pub providers_total: usize,
}

pub struct AppState {
    pub db: Mutex<Database>,
    pub env: PathEnv,
    pub http: UreqClient,
    pub secrets: Arc<dyn SecretStore>,
    pub single_flight: SingleFlight,
    pub monitor: Mutex<MonitorShared>,
    pub log_path: Option<PathBuf>,
    /// Called from any thread when a collection starts or ends.
    pub on_change: fn(),
}

impl AppState {
    pub fn lock_db(&self) -> Result<MutexGuard<'_, Database>> {
        self.db.lock().map_err(|_| AimError::InvalidData("database lock poisoned".into()))
    }

    pub fn settings(&self) -> AppSettings {
        self.lock_db().map(|db| AppSettings::load(&db)).unwrap_or_default()
    }

    /// Callers already hold the `db` lock, so settings are read from the
    /// borrowed connection: `self.settings()` would lock the mutex twice.
    pub fn engine<'a>(&'a self, db: &'a Database) -> Engine<'a> {
        Engine::new(db, AppSettings::load(db), self.env.clone(), &self.http, self.secrets.as_ref())
    }
}

pub fn monitor_status(state: &AppState, db: &Database, settings: &AppSettings) -> MonitorStatus {
    let fallback = MonitorShared::default();
    let guard = state.monitor.lock().ok();
    let m = guard.as_deref().unwrap_or(&fallback);
    MonitorStatus {
        running: true,
        collecting: m.collecting,
        last_run_at: m.last_run_at.clone(),
        last_run_duration_ms: m.last_run_duration_ms,
        last_error: m.last_error.clone(),
        refresh_interval_secs: settings.refresh_interval_secs,
        next_run_at: m.next_run_at.clone(),
        providers_active: m.providers_active,
        providers_total: m.providers_total,
        schema_version: db.schema_version().unwrap_or(0),
        database_path: db.path().map(|p| p.display().to_string()),
        collecting_providers: m.collecting_providers.clone(),
    }
}

fn empty_summary(trigger: String) -> CollectSummary {
    let now = aim_core::util_time::now_utc();
    CollectSummary {
        started_at: now.clone(),
        finished_at: now,
        duration_ms: 0,
        trigger,
        providers: Vec::new(),
        notifications: Vec::new(),
        total_usage_added: 0,
        total_quotas_added: 0,
    }
}

/// Runs one collection pass (all providers, or one provider). Concurrent
/// triggers collapse into one run instead of stacking up.
pub fn run_collection(state: &AppState, trigger: &str, only_provider: Option<&str>) -> Result<CollectSummary> {
    if !state.single_flight.try_acquire() {
        return Ok(empty_summary(format!("{trigger} (already running)")));
    }
    if let Ok(mut m) = state.monitor.lock() {
        m.collecting = true;
        m.collecting_providers = match only_provider {
            Some(id) => vec![id.to_string()],
            None => aim_core::engine::provider_names().keys().cloned().collect(),
        };
    }
    (state.on_change)();

    let result = collect(state, trigger, only_provider);
    state.single_flight.release();

    if let Ok(mut m) = state.monitor.lock() {
        m.collecting = false;
        m.collecting_providers.clear();
        match &result {
            Ok(summary) => {
                m.last_run_at = Some(summary.finished_at.clone());
                m.last_run_duration_ms = Some(summary.duration_ms);
                m.last_error = None;
                // A single-provider run says nothing about the other providers.
                if only_provider.is_none() {
                    use aim_core::types::IntegrationState::{Active, Idle};
                    m.providers_total = summary.providers.len();
                    m.providers_active = summary.providers.iter().filter(|p| matches!(p.state, Active | Idle)).count();
                }
            }
            Err(e) => m.last_error = Some(e.to_string()),
        }
    }
    if let Ok(summary) = &result {
        notify_user(state, &summary.notifications);
    }
    (state.on_change)();
    result
}

fn collect(state: &AppState, trigger: &str, only_provider: Option<&str>) -> Result<CollectSummary> {
    let db = state.lock_db()?;
    let engine = state.engine(&db);
    let Some(id) = only_provider else { return engine.collect_all(trigger) };
    let mut summary = empty_summary(trigger.to_string());
    if let Some((outcome, notifications)) = engine.collect_provider(id, trigger)? {
        summary.finished_at = aim_core::util_time::now_utc();
        summary.duration_ms = outcome.duration_ms;
        summary.total_usage_added = outcome.usage_added;
        summary.total_quotas_added = outcome.quotas_added;
        summary.providers = vec![outcome];
        summary.notifications = notifications;
    }
    Ok(summary)
}

/// Shows Windows notifications for new events and marks the shown ones as
/// delivered. A failed notification never breaks collection.
fn notify_user(state: &AppState, pending: &[aim_core::notifications::PendingNotification]) {
    for n in pending {
        match win::toast(&n.title, &n.body) {
            Ok(()) => {
                if let Ok(db) = state.lock_db() {
                    let _ = aim_core::db::repo::mark_notification_delivered(&db, &n.dedupe_key);
                }
            }
            Err(e) => tracing::warn!(error = %e, "notification not shown"),
        }
    }
}

/// How often the configured retention policy is applied.
const RETENTION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Deletes history older than the configured retention windows (0 = keep).
fn apply_retention(state: &AppState) {
    let Ok(db) = state.lock_db() else { return };
    let result = state.engine(&db).apply_retention();
    match result {
        Ok((usage, quotas, history)) => tracing::info!(usage, quotas, history, "retention applied"),
        Err(e) => tracing::warn!(error = %e, "retention failed"),
    }
}

pub fn start_background_workers(state: &Arc<AppState>) {
    let scheduler = state.clone();
    std::thread::Builder::new()
        .name("aim-scheduler".into())
        .spawn(move || run_scheduler(&scheduler))
        .expect("failed to spawn scheduler thread");
    let watcher = state.clone();
    std::thread::Builder::new()
        .name("aim-watcher".into())
        .spawn(move || run_watcher(&watcher))
        .expect("failed to spawn watcher thread");
}

fn run_scheduler(state: &AppState) {
    let mut schedule = Schedule::new(state.settings().refresh_interval_secs);
    let mut first = true;
    let mut last_retention: Option<Instant> = None;
    loop {
        // Read on every tick, so a new interval applies without a restart.
        schedule.set_interval(state.settings().refresh_interval_secs);
        if first || schedule.is_due(chrono::Utc::now()) {
            let succeeded = run_collection(state, if first { "startup" } else { "schedule" }, None).is_ok();
            first = false;
            schedule.record_run(chrono::Utc::now(), 0, 0);
            if succeeded && last_retention.is_none_or(|t| t.elapsed() >= RETENTION_INTERVAL) {
                last_retention = Some(Instant::now());
                apply_retention(state);
            }
        }
        if let Ok(mut m) = state.monitor.lock() {
            m.next_run_at = Some(schedule.next_run_at(chrono::Utc::now()).to_rfc3339());
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Collects a provider shortly after its files change. Best effort: the
/// periodic schedule is the fallback.
fn run_watcher(state: &AppState) {
    use notify::{RecursiveMode, Watcher};
    use std::sync::mpsc::RecvTimeoutError;

    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = match notify::recommended_watcher(tx) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(error = %e, "file watcher unavailable; relying on the periodic schedule");
            return;
        }
    };
    let env = &state.env;
    let recursive = [env.claude_projects_dir(), env.codex_sessions_dir(), env.codex_archived_sessions_dir()];
    let targets = recursive
        .into_iter()
        .map(|dir| (dir, RecursiveMode::Recursive))
        .chain(env.opencode_dirs().into_iter().map(|dir| (dir, RecursiveMode::NonRecursive)));
    let mut watched = 0usize;
    for (dir, mode) in targets.filter(|(dir, _)| dir.exists()) {
        match watcher.watch(&dir, mode) {
            Ok(()) => watched += 1,
            Err(e) => tracing::warn!(error = %e, dir = %dir.display(), "folder not watched"),
        }
    }
    tracing::info!(watched, "file watcher started");

    let mut debouncer = Debouncer::new(3_000);
    // Providers whose files changed since the last collection.
    let mut changed: BTreeSet<&'static str> = BTreeSet::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(event)) => {
                let before = changed.len();
                let affected = event.paths.iter().filter_map(|p| provider_for_path(&p.display().to_string()));
                let mut relevant = false;
                for id in affected {
                    relevant = true;
                    changed.insert(id);
                }
                if relevant && debouncer.notify_event(chrono::Utc::now().timestamp_millis()) && before == 0 {
                    tracing::debug!("source files changed; scheduling collection");
                }
            }
            Ok(Err(e)) => tracing::warn!(error = %e, "watcher error"),
            Err(RecvTimeoutError::Timeout) => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                if !debouncer.should_flush(now_ms) {
                    continue;
                }
                if state.single_flight.is_running() {
                    // Another pass is busy: keep the change and try again.
                    debouncer.notify_event(now_ms);
                } else {
                    for id in std::mem::take(&mut changed) {
                        let _ = run_collection(state, TRIGGER_FILE_CHANGE, Some(id));
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}
