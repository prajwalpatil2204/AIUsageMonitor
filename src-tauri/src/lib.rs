//! AI Usage Monitor — Tauri 2 desktop shell.
//!
//! This crate is a thin host around `aim-core`: it owns the SQLite database
//! handle, the background collection scheduler, the system tray, the floating
//! quota overlay window, Windows notifications and autostart. All data logic
//! lives in aim-core and is shared with the headless CLI.

mod commands;

use aim_core::db::Database;
use aim_core::engine::{CollectSummary, Engine, MonitorStatus, TRIGGER_FILE_CHANGE};
use aim_core::paths::PathEnv;
use aim_core::providers::common::http::UreqClient;
use aim_core::scheduler::{Debouncer, Schedule, SingleFlight, provider_for_path};
use aim_core::security::SecretStore;
use aim_core::settings::AppSettings;
use aim_core::{AimError, Result};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_notification::NotificationExt;

// ---------------------------------------------------------------------------
// Application state
// ---------------------------------------------------------------------------

/// Shared, mutable monitoring status (last run, next run, in-flight providers).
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
    pub single_flight: Arc<SingleFlight>,
    pub monitor: Mutex<MonitorShared>,
    pub log_path: Option<PathBuf>,
    /// Height the compact overlay needs for its content, measured by the panel.
    pub overlay_content_height: Mutex<Option<f64>>,
}

impl AppState {
    pub fn settings(&self) -> AppSettings {
        match self.db.lock() {
            Ok(db) => AppSettings::load(&db),
            Err(_) => AppSettings::default(),
        }
    }

    /// Callers already hold the `db` lock, so settings must be read from the
    /// borrowed connection; calling `self.settings()` here would re-lock the
    /// non-reentrant mutex on the same thread and deadlock forever.
    pub fn engine<'a>(&'a self, db: &'a Database) -> Engine<'a> {
        Engine::new(db, AppSettings::load(db), self.env.clone(), &self.http, self.secrets.as_ref())
    }
}

/// Builds the serialisable monitor status shown in the UI.
pub fn monitor_status(state: &AppState, db: &Database, settings: &AppSettings) -> MonitorStatus {
    let shared = state.monitor.lock().map(|m| {
        (
            m.last_run_at.clone(),
            m.last_run_duration_ms,
            m.last_error.clone(),
            m.next_run_at.clone(),
            m.collecting,
            m.collecting_providers.clone(),
            m.providers_active,
            m.providers_total,
        )
    });
    let (last_run_at, last_run_duration_ms, last_error, next_run_at, collecting, collecting_providers, active, total) =
        shared.unwrap_or((None, None, None, None, false, Vec::new(), 0, 0));
    let schema_version = db.schema_version().unwrap_or(0);
    MonitorStatus {
        running: true,
        collecting,
        last_run_at,
        last_run_duration_ms,
        last_error,
        refresh_interval_secs: settings.refresh_interval_secs,
        next_run_at,
        providers_active: active,
        providers_total: total,
        schema_version,
        database_path: db.path().map(|p| p.display().to_string()),
        collecting_providers,
    }
}

// ---------------------------------------------------------------------------
// Collection orchestration
// ---------------------------------------------------------------------------

/// Runs one collection pass (all providers, or one provider). Single-flight:
/// concurrent triggers collapse into one run instead of stacking up.
pub fn run_collection(state: &Arc<AppState>, trigger: &str, only_provider: Option<String>) -> Result<CollectSummary> {
    if !state.single_flight.try_acquire() {
        // Another run is in flight; return the current status as an empty summary
        // rather than queueing a duplicate collector.
        let db = state.db.lock().map_err(|_| AimError::InvalidData("database lock poisoned".into()))?;
        let settings = AppSettings::load(&db);
        let status = monitor_status(state, &db, &settings);
        return Ok(CollectSummary {
            started_at: aim_core::util_time::now_utc(),
            finished_at: aim_core::util_time::now_utc(),
            duration_ms: 0,
            trigger: format!("{trigger} (already running)"),
            providers: Vec::new(),
            notifications: Vec::new(),
            total_usage_added: 0,
            total_quotas_added: 0,
        });
    }

    let result = (|| -> Result<CollectSummary> {
        let db = state.db.lock().map_err(|_| AimError::InvalidData("database lock poisoned".into()))?;
        let settings = AppSettings::load(&db);
        let engine = state.engine(&db);
        let summary = match &only_provider {
            Some(provider_id) => match engine.collect_provider(provider_id, trigger)? {
                Some((outcome, notifications)) => CollectSummary {
                    started_at: aim_core::util_time::now_utc(),
                    finished_at: aim_core::util_time::now_utc(),
                    duration_ms: outcome.duration_ms,
                    trigger: trigger.to_string(),
                    total_usage_added: outcome.usage_added,
                    total_quotas_added: outcome.quotas_added,
                    providers: vec![outcome],
                    notifications,
                },
                None => CollectSummary {
                    started_at: aim_core::util_time::now_utc(),
                    finished_at: aim_core::util_time::now_utc(),
                    duration_ms: 0,
                    trigger: trigger.to_string(),
                    providers: Vec::new(),
                    notifications: Vec::new(),
                    total_usage_added: 0,
                    total_quotas_added: 0,
                },
            },
            None => engine.collect_all(trigger)?,
        };
        Ok(summary)
    })();

    state.single_flight.release();

    match &result {
        Ok(summary) => {
            if let Ok(mut m) = state.monitor.lock() {
                m.last_run_at = Some(summary.finished_at.clone());
                m.last_run_duration_ms = Some(summary.duration_ms);
                m.last_error = None;
                m.collecting = false;
                m.collecting_providers.clear();
                // A single-provider run says nothing about the other providers.
                if only_provider.is_none() {
                    m.providers_total = summary.providers.len();
                    m.providers_active = summary
                        .providers
                        .iter()
                        .filter(|p| matches!(p.state, aim_core::types::IntegrationState::Active | aim_core::types::IntegrationState::Idle))
                        .count();
                }
            }
            dispatch_notifications(state, &summary.notifications);
        }
        Err(e) => {
            if let Ok(mut m) = state.monitor.lock() {
                m.last_error = Some(e.to_string());
                m.collecting = false;
                m.collecting_providers.clear();
            }
        }
    }
    result
}

/// Sends Windows toast notifications for freshly persisted events and marks
/// them delivered. Notifications are best-effort: a failed toast must never
/// break collection.
fn dispatch_notifications(state: &Arc<AppState>, pending: &[aim_core::notifications::PendingNotification]) {
    if pending.is_empty() {
        return;
    }
    let app = match state.app_handle() {
        Some(app) => app,
        None => return,
    };
    for n in pending {
        let _ = app
            .notification()
            .builder()
            .title(&n.title)
            .body(&n.body)
            .show();
        if let Ok(db) = state.db.lock() {
            let _ = aim_core::db::repo::mark_notification_delivered(&db, &n.dedupe_key);
        }
    }
}

impl AppState {
    /// The AppHandle is stashed in a global once the app is ready so background
    /// threads can post notifications without a Tauri command context.
    fn app_handle(&self) -> Option<AppHandle> {
        APP_HANDLE.get().cloned()
    }
}

/// Global app handle. `OnceLock` (not `thread_local!`) so the scheduler and
/// watcher threads — which run on their own threads — can see it too.
static APP_HANDLE: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

fn set_app_handle(app: AppHandle) {
    let _ = APP_HANDLE.set(app);
}

// ---------------------------------------------------------------------------
// Background scheduler + file watcher
// ---------------------------------------------------------------------------

/// How often the configured retention policy is applied.
const RETENTION_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Deletes history older than the configured retention windows (0 = keep).
fn apply_retention(state: &AppState) {
    let Ok(db) = state.db.lock() else { return };
    let result = state.engine(&db).apply_retention();
    match result {
        Ok((usage, quotas, history)) => tracing::info!(usage, quotas, history, "retention applied"),
        Err(e) => tracing::warn!(error = %e, "retention failed"),
    }
}

fn start_background_workers(state: Arc<AppState>) {
    // --- periodic scheduler ---
    let scheduler_state = state.clone();
    std::thread::Builder::new()
        .name("aim-scheduler".into())
        .spawn(move || {
            let mut schedule = Schedule::new(scheduler_state.settings().refresh_interval_secs);
            // First run shortly after startup so the dashboard is populated.
            let mut first = true;
            let mut last_retention: Option<std::time::Instant> = None;
            loop {
                let settings = scheduler_state.settings();
                schedule.set_interval(settings.refresh_interval_secs);
                let now = chrono::Utc::now();
                if first || schedule.is_due(now) {
                    if let Ok(mut m) = scheduler_state.monitor.lock() {
                        m.collecting = true;
                        m.collecting_providers = aim_core::engine::provider_names().keys().cloned().collect();
                    }
                    let succeeded = run_collection(&scheduler_state, if first { "startup" } else { "schedule" }, None).is_ok();
                    first = false;
                    schedule.record_run(chrono::Utc::now(), 0, 0);
                    let retention_due = last_retention.map(|t| t.elapsed() >= RETENTION_INTERVAL).unwrap_or(true);
                    if succeeded && retention_due {
                        last_retention = Some(std::time::Instant::now());
                        apply_retention(&scheduler_state);
                    }
                }
                if let Ok(mut m) = scheduler_state.monitor.lock() {
                    m.next_run_at = Some(schedule.next_run_at(chrono::Utc::now()).to_rfc3339());
                }
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
        })
        .expect("failed to spawn scheduler thread");

    // --- file watcher (best effort; the periodic schedule is the fallback) ---
    let watcher_state = state.clone();
    std::thread::Builder::new()
        .name("aim-watcher".into())
        .spawn(move || {
            use notify::{RecursiveMode, Watcher};
            let (tx, rx) = std::sync::mpsc::channel();
            let mut watcher = match notify::recommended_watcher(tx) {
                Ok(w) => w,
                Err(e) => {
                    tracing::warn!(error = %e, "file watcher unavailable; relying on the periodic schedule");
                    return;
                }
            };
            let env = watcher_state.env.clone();
            let mut watched = 0usize;
            for dir in [env.claude_projects_dir(), env.codex_sessions_dir(), env.codex_archived_sessions_dir()] {
                if dir.exists() {
                    let _ = watcher.watch(&dir, RecursiveMode::Recursive);
                    watched += 1;
                }
            }
            for dir in env.opencode_dirs() {
                if dir.exists() {
                    let _ = watcher.watch(&dir, RecursiveMode::NonRecursive);
                    watched += 1;
                }
            }
            tracing::info!(watched, "file watcher started");
            let mut debouncer = Debouncer::new(3_000);
            // Providers whose files changed since the last collection.
            let mut changed: std::collections::BTreeSet<&'static str> = std::collections::BTreeSet::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                    Ok(Ok(event)) => {
                        let now_ms = chrono::Utc::now().timestamp_millis();
                        let affected: Vec<&'static str> = event
                            .paths
                            .iter()
                            .filter_map(|p| provider_for_path(&p.display().to_string()))
                            .collect();
                        let relevant = !affected.is_empty();
                        changed.extend(affected);
                        if relevant && debouncer.notify_event(now_ms) {
                            tracing::debug!("source files changed; scheduling collection");
                        }
                    }
                    Ok(Err(e)) => tracing::warn!(error = %e, "watcher error"),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        let now_ms = chrono::Utc::now().timestamp_millis();
                        if debouncer.should_flush(now_ms) {
                            if watcher_state.single_flight.is_running() {
                                // Another pass is busy: keep the change and try again.
                                debouncer.notify_event(now_ms);
                            } else {
                                for id in std::mem::take(&mut changed) {
                                    let _ = run_collection(&watcher_state, TRIGGER_FILE_CHANGE, Some(id.to_string()));
                                }
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .expect("failed to spawn watcher thread");
}

// ---------------------------------------------------------------------------
// Window management
// ---------------------------------------------------------------------------

pub fn show_main_window(state: &Arc<AppState>, page: Option<&str>) {
    let Some(app) = state.app_handle() else { return };
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        if let Some(page) = page {
            let _ = window.eval(&format!("window.location.hash = '#/{page}'"));
        }
    }
}

pub fn hide_main_window(state: &Arc<AppState>) {
    let Some(app) = state.app_handle() else { return };
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

pub fn quit_app(state: &Arc<AppState>) {
    let Some(app) = state.app_handle() else { return };
    app.exit(0);
}

const OVERLAY_WIDTH: f64 = 340.0;
const OVERLAY_HEIGHT: f64 = 360.0;
const OVERLAY_COMPACT_HEIGHT: f64 = 150.0;

/// Overlay window size in logical pixels. The compact panel is as tall as its
/// content, up to the height of the expanded one.
fn overlay_size(state: &AppState, overlay: &aim_core::settings::OverlaySettings) -> tauri::LogicalSize<f64> {
    let scale = overlay.scale.clamp(0.5, 2.0);
    let max_height = OVERLAY_HEIGHT * scale;
    let height = if overlay.compact {
        let measured = state.overlay_content_height.lock().ok().and_then(|h| *h);
        measured.map(|h| h.clamp(80.0, max_height)).unwrap_or(OVERLAY_COMPACT_HEIGHT * scale)
    } else {
        max_height
    };
    tauri::LogicalSize::new(OVERLAY_WIDTH * scale, height)
}

/// Stores the height the compact panel needs and resizes the window in place:
/// the bottom edge stays where it is, also when the user moved the overlay.
pub fn fit_overlay_to_content(state: &Arc<AppState>, content_height: f64) {
    if !content_height.is_finite() || content_height <= 0.0 {
        return;
    }
    if let Ok(mut stored) = state.overlay_content_height.lock() {
        *stored = Some(content_height);
    }
    let Some(app) = state.app_handle() else { return };
    let Some(window) = app.get_webview_window("overlay") else { return };
    let settings = state.settings();
    if !settings.overlay.enabled || !settings.overlay.compact {
        return;
    }
    let (Ok(position), Ok(size), Ok(factor)) = (window.outer_position(), window.inner_size(), window.scale_factor()) else {
        return;
    };
    let wanted: tauri::PhysicalSize<u32> = overlay_size(state, &settings.overlay).to_physical(factor);
    if wanted.height == size.height {
        return;
    }
    let y = position.y + size.height as i32 - wanted.height as i32;
    let _ = window.set_size(wanted);
    let _ = window.set_position(tauri::PhysicalPosition::new(position.x, y));
}

/// Applies the overlay settings (visibility, size, position, opacity, topmost)
/// to the overlay window. Never steals keyboard focus.
pub fn apply_overlay_settings(state: &Arc<AppState>) {
    let Some(app) = state.app_handle() else { return };
    let Some(window) = app.get_webview_window("overlay") else { return };
    let settings = state.settings();
    let overlay = &settings.overlay;

    if !overlay.enabled {
        let _ = window.hide();
        return;
    }

    let _ = window.set_size(overlay_size(state, overlay));
    let _ = window.set_always_on_top(overlay.always_on_top);

    #[cfg(windows)]
    {
        set_window_opacity(&window, overlay.opacity.clamp(0.2, 1.0));
        make_window_no_activate(&window);
    }

    position_overlay(&window, &settings);
    let _ = window.show();
    // Deliberately no set_focus(): the overlay must never steal focus.
}

/// Positions the overlay in the work area of the chosen monitor, anchored to
/// the configured edge. Falls back to the primary monitor.
fn position_overlay(window: &tauri::WebviewWindow, settings: &AppSettings) {
    let overlay = &settings.overlay;
    let monitors = match window.available_monitors() {
        Ok(m) if !m.is_empty() => m,
        _ => return,
    };
    let monitor = match overlay.monitor {
        aim_core::settings::MonitorPreference::FollowCursor => {
            #[cfg(windows)]
            {
                cursor_monitor(&monitors).unwrap_or_else(|| monitors[0].clone())
            }
            #[cfg(not(windows))]
            {
                monitors[0].clone()
            }
        }
        aim_core::settings::MonitorPreference::Primary => monitors[0].clone(),
    };
    let work = monitor.work_area();
    let size = match window.inner_size() {
        Ok(s) => s,
        Err(_) => return,
    };
    let margin = 12.0f64;
    let x = match overlay.anchor {
        aim_core::settings::OverlayAnchor::BottomRight => work.position.x as f64 + work.size.width as f64 - size.width as f64 - margin,
        aim_core::settings::OverlayAnchor::BottomLeft => work.position.x as f64 + margin,
        aim_core::settings::OverlayAnchor::BottomCenter => {
            work.position.x as f64 + (work.size.width as f64 - size.width as f64) / 2.0
        }
    };
    let y = work.position.y as f64 + work.size.height as f64 - size.height as f64 - margin;
    let _ = window.set_position(tauri::PhysicalPosition::new(x as i32, y as i32));
}

#[cfg(windows)]
fn cursor_monitor(monitors: &[tauri::Monitor]) -> Option<tauri::Monitor> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).ok()? };
    monitors
        .iter()
        .find(|m| {
            let p = m.position();
            let s = m.size();
            pt.x >= p.x && pt.x < p.x + s.width as i32 && pt.y >= p.y && pt.y < p.y + s.height as i32
        })
        .cloned()
}

/// Sets window opacity on Windows via a layered window.
#[cfg(windows)]
fn set_window_opacity(window: &tauri::WebviewWindow, opacity: f64) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE, LWA_ALPHA,
        WS_EX_LAYERED,
    };
    // tauri returns its own `windows` crate version's HWND; reinterpret the raw
    // pointer as ours so both crate versions never have to agree on types.
    let hwnd = match window.hwnd() {
        Ok(h) => windows::Win32::Foundation::HWND(h.0),
        Err(_) => return,
    };
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize | WS_EX_LAYERED.0 as isize);
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF::default(), alpha, LWA_ALPHA);
    }
}

/// WS_EX_NOACTIVATE: the overlay can be shown without taking keyboard focus.
#[cfg(windows)]
fn make_window_no_activate(window: &tauri::WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE};
    let hwnd = match window.hwnd() {
        Ok(h) => windows::Win32::Foundation::HWND(h.0),
        Err(_) => return,
    };
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize | WS_EX_NOACTIVATE.0 as isize);
    }
}

// ---------------------------------------------------------------------------
// Autostart + OS helpers
// ---------------------------------------------------------------------------

/// Passed by the Windows autostart entry so the app starts in the tray.
const MINIMIZED_ARG: &str = "--minimized";

pub fn autostart_enabled() -> bool {
    // Read the registry Run key directly so this works without an AppHandle.
    #[cfg(windows)]
    {
        autostart_registry_enabled()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn autostart_registry_enabled() -> bool {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ};
    use windows::core::PCWSTR;
    unsafe {
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0".encode_utf16().collect();
        let mut key = Default::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let name: Vec<u16> = "AI Usage Monitor\0".encode_utf16().collect();
        let mut data = [0u16; 1024];
        let mut bytes = (data.len() * 2) as u32;
        let result = RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            None,
            Some(data.as_mut_ptr() as *mut u8),
            Some(&mut bytes),
        );
        let _ = windows::Win32::System::Registry::RegCloseKey(key);
        result == ERROR_SUCCESS
    }
}

pub fn set_autostart(enabled: bool) {
    let Some(app) = APP_HANDLE.get().cloned() else { return };
    let autolaunch = app.autolaunch();
    if enabled {
        let _ = autolaunch.enable();
    } else {
        let _ = autolaunch.disable();
    }
}

/// Applies side effects of a settings change that need a live AppHandle.
pub fn apply_settings_side_effects(state: &Arc<AppState>, settings: &AppSettings) {
    set_autostart(settings.start_with_windows);
    apply_overlay_settings(state);
    // The scheduler reads the interval from settings on every tick, so a new
    // refresh interval takes effect without restarting the thread.
}

/// Opens a path in the OS file manager.
pub fn open_path(path: &PathBuf) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

// ---------------------------------------------------------------------------
// Tray
// ---------------------------------------------------------------------------

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let open_item = MenuItemBuilder::with_id("open_dashboard", "Open Dashboard")
        .accelerator("CmdOrCtrl+O")
        .build(app)?;
    let overlay_item = MenuItemBuilder::with_id("toggle_overlay", "Show / Hide Overlay").build(app)?;
    let refresh_item = MenuItemBuilder::with_id("refresh_now", "Refresh Now").build(app)?;
    let settings_item = MenuItemBuilder::with_id("open_settings", "Settings").build(app)?;
    let autostart_item = CheckMenuItemBuilder::with_id("autostart", "Start with Windows")
        .checked(autostart_enabled())
        .build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "Exit").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[&open_item, &overlay_item, &refresh_item, &settings_item, &autostart_item, &quit_item])
        .build()?;

    let icon = match tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png")) {
        Ok(icon) => icon,
        // Fall back to the bundled window icon; the generated file is always
        // valid, so this arm only compiles the safety net.
        Err(_) => app.default_window_icon().cloned().ok_or_else(|| {
            tauri::Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "no icon available"))
        })?,
    };

    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip("AI Usage Monitor")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let state = app.state::<Arc<AppState>>().inner().clone();
            match event.id.as_ref() {
                "open_dashboard" => show_main_window(&state, Some("dashboard")),
                "open_settings" => show_main_window(&state, Some("settings")),
                "toggle_overlay" => {
                    let settings = state.settings();
                    let mut next = settings.clone();
                    next.overlay.enabled = !next.overlay.enabled;
                    if let Ok(db) = state.db.lock() {
                        let _ = next.save(&db);
                    }
                    apply_overlay_settings(&state);
                }
                "refresh_now" => {
                    let s = state.clone();
                    std::thread::spawn(move || {
                        let _ = run_collection(&s, "tray-refresh", None);
                    });
                }
                "autostart" => {
                    let enabled = !autostart_enabled();
                    set_autostart(enabled);
                    let mut settings = state.settings();
                    settings.start_with_windows = enabled;
                    if let Ok(db) = state.db.lock() {
                        let _ = settings.save(&db);
                    }
                }
                "quit" => app.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            let state = app.state::<Arc<AppState>>().inner().clone();
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if let Some(window) = app.get_webview_window("main") {
                    if window.is_visible().unwrap_or(false) {
                        let _ = window.hide();
                    } else {
                        show_main_window(&state, None);
                    }
                }
            }
        })
        .build(app)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Startup failures must be visible: with `windows_subsystem = "windows"`
    // stderr is discarded, so a silent panic looks like "nothing happened".
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("unexpected error: {info}");
        append_startup_log(&msg);
        show_fatal_error(&msg);
    }));
    set_phase("process starting");
    spawn_startup_watchdog();
    // Resolve directories before any Tauri machinery so logging works even if
    // the UI fails to start.
    let env = PathEnv::from_process();
    let app_data_dir = env.app_data_dir();
    let log_path = aim_core::logging::init_logging(&app_data_dir, "info", false);

    let db_path = app_data_dir.join("ai-usage-monitor.db");
    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(e) => {
            fatal(&format!(
                "failed to open database at {}: {e}",
                db_path.display()
            ));
            return;
        }
    };
    if let Err(e) = db.migrate() {
        fatal(&format!("failed to run database migrations: {e}"));
        return;
    }
    set_phase("database opened and migrated");

    let settings = AppSettings::load(&db);
    let state = Arc::new(AppState {
        db: Mutex::new(db),
        env: env.clone(),
        http: UreqClient::default(),
        secrets: Arc::from(aim_core::security::default_secret_store(&app_data_dir)),
        single_flight: Arc::new(SingleFlight::new()),
        monitor: Mutex::new(MonitorShared::default()),
        log_path,
        overlay_content_height: Mutex::new(None),
    });

    // Seed reference data (providers, tools, default alerts, prices).
    {
        let db = state.db.lock().expect("db lock");
        let engine = state.engine(&db);
        if let Err(e) = engine.ensure_reference_data() {
            tracing::error!(error = %e, "failed to seed reference data");
        }
    }

    let state_for_setup = state.clone();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![MINIMIZED_ARG])))
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard_summary,
            commands::get_quota_overview,
            commands::get_overlay_data,
            commands::get_providers,
            commands::get_provider_detail,
            commands::get_models,
            commands::get_analytics,
            commands::get_sessions,
            commands::get_session_detail,
            commands::get_opencode_overview,
            commands::get_alert_configs,
            commands::get_notifications,
            commands::get_sync_history,
            commands::get_settings,
            commands::get_monitor_status,
            commands::get_diagnostics,
            commands::get_prices,
            commands::get_autostart,
            commands::get_claude_bridge_snippet,
            commands::collect_now,
            commands::collect_provider_now,
            commands::save_settings,
            commands::set_provider_enabled,
            commands::set_provider_config,
            commands::set_provider_secret,
            commands::clear_provider_secret,
            commands::save_alert_config,
            commands::delete_alert_config,
            commands::mark_notifications_read,
            commands::set_autostart,
            commands::set_overlay_compact,
            commands::set_overlay_content_height,
            commands::set_overlay_visible,
            commands::open_main_window,
            commands::hide_to_tray,
            commands::quit_app,
            commands::export_data,
            commands::backup_database,
            commands::restore_database,
            commands::open_data_folder,
            commands::open_log_file,
            commands::save_price,
            commands::delete_price,
        ])
        .setup(move |app| {
            set_app_handle(app.handle().clone());

            // Windows are declared with create:false so they are built here,
            // instrumented: WebView2 environment creation is where startup
            // can silently stall, and this makes the exact phase visible.
            let webview_data_dir = state_for_setup.env.app_data_dir().join("WebView2");
            for cfg in app.config().app.windows.clone() {
                let label = cfg.label.clone();
                let (creating, created) = if label == "main" {
                    ("setup: creating main window", "setup: main window created")
                } else {
                    ("setup: creating overlay window", "setup: overlay window created")
                };
                set_phase(creating);
                let built = tauri::WebviewWindowBuilder::from_config(app.handle(), &cfg)
                    .map(|b| b.data_directory(webview_data_dir.clone()))
                    .and_then(|b| b.build());
                if let Err(e) = built {
                    let msg = format!("failed to create the '{label}' window: {e}");
                    append_startup_log(&msg);
                    show_fatal_error(&msg);
                    return Err(e.into());
                }
                set_phase(created);
            }

            set_phase("setup: building tray icon");
            build_tray(app)?;
            set_phase("setup: tray icon built");

            // Start minimized / overlay visibility from settings.
            let settings = state_for_setup.settings();
            let autostarted = std::env::args().any(|arg| arg == MINIMIZED_ARG);
            if autostarted || settings.start_minimized {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }
            if settings.start_minimized && !autostarted {
                // Tell the user where the app went instead of a black hole.
                let _ = app
                    .notification()
                    .builder()
                    .title("AI Usage Monitor is running")
                    .body("Hidden to the tray — click the tray icon to open it.")
                    .show();
                append_startup_log("start_minimized: window hidden, tray notification shown");
            }
            apply_overlay_settings(&state_for_setup);

            // Background collection + file watching.
            set_phase("setup: starting background workers");
            start_background_workers(state_for_setup.clone());

            // Close-to-tray for the main window.
            if let Some(window) = app.get_webview_window("main") {
                let state = state_for_setup.clone();
                let win = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let settings = state.settings();
                        if settings.close_to_tray {
                            api.prevent_close();
                            let _ = win.hide();
                        }
                    }
                });
            }
            set_phase("startup complete");
            Ok(())
        });

    if let Err(e) = builder.run(tauri::generate_context!()) {
        fatal(&format!("AI Usage Monitor failed to start: {e}"));
        std::process::exit(1);
    }
    append_startup_log("event loop exited");
}

// ---------------------------------------------------------------------------
// Startup diagnostics: anything that can kill the app before a window
// appears must be logged and shown to the user, never swallowed.
// ---------------------------------------------------------------------------

/// Startup phase mirror for the watchdog; every set_phase also logs.
static STARTUP_PHASE: std::sync::Mutex<&'static str> = std::sync::Mutex::new("starting");

fn set_phase(phase: &'static str) {
    if let Ok(mut slot) = STARTUP_PHASE.lock() {
        *slot = phase;
    }
    append_startup_log(phase);
}

fn startup_phase() -> String {
    STARTUP_PHASE
        .lock()
        .map(|p| (*p).to_string())
        .unwrap_or_else(|_| "unknown".to_string())
}

/// A silent startup hang (e.g. WebView2 environment creation wedging) must
/// become visible: after 90s without reaching the end of setup, show a
/// dialog naming the phase and exit so the single-instance lock is released.
fn spawn_startup_watchdog() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(90));
        let phase = startup_phase();
        if phase != "startup complete" {
            append_startup_log(&format!("watchdog: startup stuck at '{phase}'"));
            show_fatal_error(&format!(
                "AI Usage Monitor is stuck while starting up.\n\nStage: {phase}\n\n\
                 Please reinstall the app. If this message appears again, send the file\n                 %LOCALAPPDATA%\\AIUsageMonitor\\startup.log to the developer."
            ));
            std::process::exit(2);
        }
    });
}

/// Append-only startup log next to the app data dir; survives even if the
/// tracing subscriber never initializes.
fn append_startup_log(message: &str) {
    use std::io::Write as _;
    let dir = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("AIUsageMonitor");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("startup.log"))
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(file, "[{secs}] {message}");
    }
}

/// Native error dialog so startup failures are visible even when built with
/// `windows_subsystem = "windows"` (stderr is discarded on Windows).
#[cfg(target_os = "windows")]
fn show_fatal_error(message: &str) {
    use std::os::windows::ffi::OsStrExt as _;
    fn wide(s: &str) -> Vec<u16> {
        let mut wide: Vec<u16> = std::ffi::OsStr::new(s).encode_wide().collect();
        wide.push(0);
        wide
    }
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
            None,
            windows::core::PCWSTR(wide(message).as_ptr()),
            windows::core::PCWSTR(wide("AI Usage Monitor").as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn show_fatal_error(message: &str) {
    eprintln!("fatal: {message}");
}

/// Log + surface a fatal startup error.
fn fatal(message: &str) {
    append_startup_log(message);
    show_fatal_error(message);
}
