//! TokenPulse: native Windows desktop app by Prajwal Patil.
//!
//! A thin shell around `aim-core`: it owns the database handle, the background
//! collection, the tray icon, the overlay and the dashboard. All numbers come
//! from aim-core, which is shared with the headless CLI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod charts;
mod format;
mod state;
mod ui;
// Windows: the full set. Linux: a tray icon, and stand-ins for the features that
// are not on Linux yet. `win` is the Linux helper module under its usual name.
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod rings;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod win;
#[cfg(unix)]
mod platform_stubs;
#[cfg(unix)]
use platform_stubs::{native, overlay};
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "tray_linux.rs"]
mod tray;
#[cfg(target_os = "macos")]
#[path = "tray_mac.rs"]
mod tray;
#[cfg(unix)]
#[path = "linux.rs"]
mod win;

use aim_core::db::Database;
use aim_core::paths::PathEnv;
use aim_core::providers::common::http::UreqClient;
use aim_core::scheduler::SingleFlight;
use state::{AppState, MonitorShared};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

static STARTUP_LOG: OnceLock<std::path::PathBuf> = OnceLock::new();

/// Opens the dashboard at a page: "--page models" or "--page settings/3".
const PAGE_ARG: &str = "--page";

/// Started by an AI tool instead of the user: answers its questions, see
/// `aim_core::mcp`. No window opens, and an app that already runs is left alone.
const MCP_ARG: &str = "--mcp";

fn main() {
    let env = PathEnv::from_process();
    if std::env::args().any(|arg| arg == MCP_ARG) {
        let db = env.app_data_dir().join("tokenpulse.db");
        let done = aim_core::mcp::serve(std::io::stdin().lock(), std::io::stdout().lock(), || Database::open_read_only(&db));
        std::process::exit(done.is_err().into());
    }
    let upgraded = match env.migrate_legacy_dirs() {
        Ok(upgraded) => upgraded,
        Err(e) => {
            win::error_box(&format!(
                "Your data from AI Usage Monitor could not be moved to TokenPulse: {e}\n\nClose AI Usage Monitor, or restart Windows, and start TokenPulse again. Nothing was lost."
            ));
            std::process::exit(1);
        }
    };
    let app_data_dir = env.app_data_dir();
    let _ = std::fs::create_dir_all(&app_data_dir);
    let _ = STARTUP_LOG.set(app_data_dir.join("startup.log"));

    // Without a console a panic would look like "nothing happened".
    std::panic::set_hook(Box::new(|info| {
        let message = format!("Unexpected error: {info}");
        startup_log(&message);
        // A crashed reader is caught and shown as that provider's error.
        if !aim_core::engine::reader_running() {
            win::error_box(&message);
        }
    }));

    if !win::claim_single_instance(env.var("AIM_DATA_DIR"), ui::request_show) {
        return;
    }
    startup_log(concat!("starting ", env!("CARGO_PKG_VERSION")));
    if let Err(message) = run(env, &app_data_dir, upgraded) {
        startup_log(&message);
        win::error_box(&message);
        std::process::exit(1);
    }
    startup_log("closed");
}

fn run(env: PathEnv, app_data_dir: &Path, upgraded: bool) -> Result<(), String> {
    let log_path = aim_core::logging::init_logging(app_data_dir, "info", false);
    let db_path = app_data_dir.join("tokenpulse.db");
    let db = Database::open(&db_path).map_err(|e| format!("Could not open the database {}: {e}", db_path.display()))?;
    db.migrate().map_err(|e| format!("Could not update the database: {e}"))?;
    // Saved keys moved to the new name with the rename; move them once.
    match aim_core::security::migrate_legacy_secret_refs(&*aim_core::security::default_secret_store(app_data_dir)) {
        Ok(0) => {}
        Ok(n) => tracing::info!(moved = n, "moved saved keys to the new names"),
        Err(e) => tracing::warn!(error = %e, "could not move saved keys to the new names"),
    }

    win::register_notifications(app_data_dir, ui::request_show);
    let state = Arc::new(AppState {
        db: Mutex::new(db),
        db_path,
        env,
        http: UreqClient::default(),
        secrets: Arc::from(aim_core::security::default_secret_store(app_data_dir)),
        single_flight: SingleFlight::new(),
        monitor: Mutex::new(MonitorShared::default()),
        log_path,
        on_change: ui::request_reload,
    });
    {
        let db = state.lock_db().map_err(|e| e.to_string())?;
        if let Err(e) = state.engine(&db).ensure_reference_data() {
            tracing::error!(error = %e, "failed to seed reference data");
        }
        // A copy with its own data folder must not change how Windows starts.
        const AUTOSTART_DONE: &str = "app.autostart.v1";
        if state.env.var("AIM_DATA_DIR").is_none() && matches!(db.get_setting(AUTOSTART_DONE), Ok(None)) {
            let wanted = aim_core::AppSettings::load(&db).start_with_windows;
            match win::set_up_autostart(upgraded, wanted) {
                Ok(()) => {
                    let _ = db.set_setting(AUTOSTART_DONE, "done");
                }
                Err(e) => tracing::warn!(error = %e, "could not set up start with Windows"),
            }
        }
    }

    let autostarted = std::env::args().any(|arg| arg == win::MINIMIZED_ARG);
    let page = std::env::args().skip_while(|arg| arg != PAGE_ARG).nth(1);
    ui::run(state, autostarted, page).map_err(|e| format!("Could not start the window system: {e}"))
}

/// Append-only log that works even when normal logging never starts.
fn startup_log(message: &str) {
    use std::io::Write as _;
    let Some(path) = STARTUP_LOG.get() else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{}] {message}", aim_core::util_time::now_utc());
    }
}
