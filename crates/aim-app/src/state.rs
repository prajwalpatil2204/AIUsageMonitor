//! Shared application state, collection runs and the background workers.
//! Nothing here touches a window: the interface is told to reload through the
//! `on_change` hook.

use crate::win;
use aim_core::db::Database;
use aim_core::engine::{CollectSummary, Engine, MonitorStatus, WatchedFolder, TRIGGER_FILE_CHANGE};
use aim_core::paths::PathEnv;
use aim_core::providers::common::http::UreqClient;
use aim_core::scheduler::{Debouncer, Schedule, SingleFlight};
use aim_core::security::SecretStore;
use aim_core::settings::AppSettings;
use aim_core::Result;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Status of the last and next collection run.
#[derive(Debug, Default)]
pub struct MonitorShared {
    pub last_run_at: Option<String>,
    pub last_run_duration_ms: Option<i64>,
    pub last_error: Option<String>,
    pub next_run_at: Option<String>,
    pub collecting_providers: Vec<String>,
    pub providers_active: usize,
    pub providers_total: usize,
}

pub struct AppState {
    /// The connection of the pages. A collection opens its own.
    pub db: Mutex<Database>,
    pub db_path: PathBuf,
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
        // A crash elsewhere rolls its transaction back, so the connection stays usable.
        Ok(self.db.lock().unwrap_or_else(PoisonError::into_inner))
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
        collecting: state.single_flight.is_running(),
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
    let Some(running) = state.single_flight.try_start() else {
        return Ok(empty_summary(format!("{trigger} (already running)")));
    };
    if let Ok(mut m) = state.monitor.lock() {
        m.collecting_providers = match only_provider {
            Some(id) => vec![id.to_string()],
            None => aim_core::engine::provider_names().keys().cloned().collect(),
        };
    }
    (state.on_change)();

    let result = collect(state, trigger, only_provider);
    drop(running);

    if let Ok(mut m) = state.monitor.lock() {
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
    // Web requests can take many seconds, and the pages must not wait for them.
    let db = Database::open(&state.db_path)?;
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

/// How often the scheduler looks whether the daily update check is due.
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(10 * 60);

fn look_for_update(state: &AppState, notify: bool) {
    // Its own connection, because the pages must not wait for the web request.
    let found = Database::open(&state.db_path)
        .and_then(|db| aim_core::updates::check_if_due(&db, &state.http, chrono::Utc::now()));
    match found {
        Ok(Some(version)) => {
            if notify {
                let title = format!("Version {version} is available");
                if let Err(e) = win::toast(&title, "Click to open the dashboard and get it.") {
                    tracing::warn!(error = %e, "notification not shown");
                }
            }
            (state.on_change)();
        }
        Ok(None) => {}
        Err(e) => tracing::info!(error = %e, "update check failed"),
    }
    // Keep the newest installer ready, so the update can be installed at once.
    // Only Windows installs in the app; on Linux the update is a new package, so the
    // dashboard links to the release page instead.
    #[cfg(windows)]
    if let Some(version) = Database::open(&state.db_path).ok().and_then(|db| aim_core::updates::available(&db)) {
        aim_core::updates::start_download(&version, state.env.app_data_dir().join("updates"), state.on_change);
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
    let mut last_update_check: Option<Instant> = None;
    loop {
        // Read on every tick, so a new interval applies without a restart.
        let settings = state.settings();
        schedule.set_interval(settings.refresh_interval_secs);
        if first || schedule.is_due(chrono::Utc::now()) {
            let succeeded = run_collection(state, if first { "startup" } else { "schedule" }, None).is_ok();
            first = false;
            schedule.record_run(chrono::Utc::now());
            if succeeded && last_retention.is_none_or(|t| t.elapsed() >= RETENTION_INTERVAL) {
                last_retention = Some(Instant::now());
                apply_retention(state);
            }
        }
        if settings.check_for_updates && last_update_check.is_none_or(|t| t.elapsed() >= UPDATE_CHECK_INTERVAL) {
            last_update_check = Some(Instant::now());
            look_for_update(state, settings.notifications.enabled);
        }
        if let Ok(mut m) = state.monitor.lock() {
            m.next_run_at = Some(schedule.next_run_at(chrono::Utc::now()).to_rfc3339());
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// How often the watcher looks for new folders and changed folder settings.
const WATCH_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// Watches the folders that exist now and lets go of the others.
fn update_watched(state: &AppState, watcher: &mut impl notify::Watcher, watched: &mut Vec<WatchedFolder>) {
    use notify::RecursiveMode;

    let Ok(mut wanted) = state.lock_db().map(|db| state.engine(&db).watched_folders()) else { return };
    wanted.retain(|folder| folder.path.exists());
    if wanted == *watched {
        return;
    }
    watched.retain(|folder| {
        let keep = wanted.contains(folder);
        if !keep {
            let _ = watcher.unwatch(&folder.path);
        }
        keep
    });
    for folder in wanted {
        if watched.contains(&folder) {
            continue;
        }
        let mode = if folder.recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        match watcher.watch(&folder.path, mode) {
            Ok(()) => watched.push(folder),
            Err(e) => tracing::warn!(error = %e, dir = %folder.path.display(), "folder not watched"),
        }
    }
    tracing::info!(watched = watched.len(), "watched folders updated");
}

/// Collects a provider shortly after its files change. Best effort: the
/// periodic schedule is the fallback.
fn run_watcher(state: &AppState) {
    use std::sync::mpsc::RecvTimeoutError;

    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = match notify::recommended_watcher(tx) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(error = %e, "file watcher unavailable; relying on the periodic schedule");
            return;
        }
    };
    let mut watched: Vec<WatchedFolder> = Vec::new();
    let mut checked: Option<Instant> = None;

    let mut debouncer = Debouncer::new(3_000);
    // Providers whose files changed since the last collection.
    let mut changed: BTreeSet<&'static str> = BTreeSet::new();
    loop {
        if checked.is_none_or(|at| at.elapsed() >= WATCH_CHECK_INTERVAL) {
            checked = Some(Instant::now());
            update_watched(state, &mut watcher, &mut watched);
        }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(event)) => {
                let before = changed.len();
                let affected = event
                    .paths
                    .iter()
                    .filter_map(|p| watched.iter().find(|w| p.starts_with(&w.path)).map(|w| w.provider_id));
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
