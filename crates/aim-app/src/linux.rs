//! Linux versions of the Windows helpers in `win.rs`, with the same names and
//! signatures, so the rest of the app reads the same on both systems. main.rs
//! gives this file the module name `win`.
//!
//! What is not here yet, and why:
//! * Window handles, the material behind the title bar, and the taskbar: these
//!   are Windows features. The title bar uses GPUI's own window controls.
//! * Clicking a notification does not open the app yet.
//! * Installing an update from inside the app: see `run_installer_silently`.

use aim_core::settings::{Material, OverlayShortcut};
use gpui::Window;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Passed by the autostart entry so the app starts in the tray.
pub const MINIMIZED_ARG: &str = "--minimized";

pub type Result<T> = std::result::Result<T, String>;

const APP_ID: &str = "tokenpulse";

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Shows an error. There is no console window, so it also goes to the log.
pub fn error_box(message: &str) {
    eprintln!("TokenPulse: {message}");
    let message = message.to_string();
    std::thread::spawn(move || {
        // No notification backend is built in on macOS, so a dialog is shown.
        #[cfg(target_os = "macos")]
        {
            let text = message.replace('\\', "\\\\").replace('"', "\\\"");
            let script = format!("display alert \"TokenPulse could not continue\" message \"{text}\" as critical");
            let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
            return;
        }
        let mut note = notify_rust::Notification::new();
        note.appname("TokenPulse").icon(APP_ID).summary("TokenPulse could not continue").body(&message);
        // Urgency is a Linux notification setting; macOS has no such option.
        #[cfg(target_os = "linux")]
        note.urgency(notify_rust::Urgency::Critical);
        let _ = note.show();
    });
}

/// Desktop notification. Fails when no notification service runs.
pub fn toast(title: &str, body: &str) -> Result<()> {
    notify_rust::Notification::new()
        .appname("TokenPulse")
        .icon(APP_ID)
        .summary(title)
        .body(body)
        .show()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Clicking a notification does not open the dashboard on Linux yet.
pub fn register_notifications(_app_data_dir: &Path, _on_click: fn()) {}

// ---------------------------------------------------------------------------
// One copy of the app
// ---------------------------------------------------------------------------

/// Returns false when the app already runs; that copy is asked to show its
/// window. Otherwise `on_show` is called whenever a later start asks for it.
/// A copy with its own data folder does not count as the same app.
pub fn claim_single_instance(own_data: Option<&str>, on_show: fn()) -> bool {
    let path = socket_path(own_data);
    if let Ok(mut stream) = UnixStream::connect(&path) {
        let _ = stream.write_all(b"show\n");
        return false;
    }
    // A socket left behind by a copy that has ended is replaced.
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        // Without the socket the app still runs; only the second start cannot ask.
        Err(e) => {
            tracing::warn!(error = %e, "single-instance socket not available");
            return true;
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(stream).read_line(&mut line).is_ok() && line.trim() == "show" {
                on_show();
            }
        }
    });
    true
}

fn socket_path(own_data: Option<&str>) -> PathBuf {
    // The runtime folder belongs to this user; the temporary folder is the fallback.
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let name = match own_data {
        None => format!("{APP_ID}.sock"),
        Some(folder) => {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            folder.to_lowercase().hash(&mut hasher);
            format!("{APP_ID}-{:x}.sock", hasher.finish())
        }
    };
    dir.join(name)
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

/// True when the desktop asks for the dark theme (GNOME). The answer is kept
/// for a while, because the dashboard asks on every redraw.
pub fn system_is_dark() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((when, dark)) = *cache {
        if when.elapsed() < Duration::from_secs(10) {
            return dark;
        }
    }
    let output = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output();
    let dark = output.map(|o| String::from_utf8_lossy(&o.stdout).contains("prefer-dark")).unwrap_or(false);
    *cache = Some((Instant::now(), dark));
    dark
}

/// The window decorations and the material are the desktop's (Windows only).
pub fn set_material(_window: &Window, _material: Material) {}

pub fn has_material(material: Material) -> bool {
    matches!(material, Material::Opaque)
}

pub fn transparency_is_on() -> bool {
    false
}

pub fn tint_over(_material: Material, _dark: bool) -> f32 {
    1.0
}

/// Windows handles do not exist here; the title bar uses GPUI's own controls.
pub fn handle_of(_window: &Window) -> Option<isize> {
    None
}

pub fn set_dark_title_bar(_handle: isize, _dark: bool) {}

pub fn is_minimized(_handle: isize) -> bool {
    false
}

pub fn centered(width: f64, height: f64) -> (f64, f64, f64, f64) {
    // Wayland decides where a window goes; X11 uses this place.
    (80.0, 80.0, width, height)
}

/// Keys that open the overlay need a global shortcut service, which is not
/// available on Linux yet. Only "Off" is accepted.
pub fn set_shortcut(keys: OverlayShortcut, _pressed: fn()) -> bool {
    matches!(keys, OverlayShortcut::Off)
}

// ---------------------------------------------------------------------------
// Start with the desktop (XDG autostart)
// ---------------------------------------------------------------------------

fn autostart_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("autostart").join(format!("{APP_ID}.desktop")))
}

pub fn autostart_enabled() -> bool {
    // Not done on macOS yet: no Login Item is set.
    if cfg!(target_os = "macos") {
        return false;
    }
    autostart_file().is_some_and(|file| file.is_file())
}

/// Runs once per install. A new install starts with the app when the setting
/// is on; an upgrade keeps what the user has.
pub fn set_up_autostart(upgraded: bool, wanted: bool) -> Result<()> {
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    if wanted && !upgraded && !autostart_enabled() {
        set_autostart(true)?;
    }
    Ok(())
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    if cfg!(target_os = "macos") {
        return Err("start with the Mac is not available yet".into());
    }
    let file = autostart_file().ok_or("no home folder, so the autostart entry cannot be written")?;
    if !enabled {
        return match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=TokenPulse\nComment=Monitors AI coding tool usage\n\
         Exec=\"{}\" {MINIMIZED_ARG}\nIcon={APP_ID}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exe.display()
    );
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, entry).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Clipboard, files, links
// ---------------------------------------------------------------------------

/// The clipboard is served by the app while it lives, so it is kept here.
static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

pub fn copy_text(text: &str) -> Result<()> {
    let mut slot: MutexGuard<'_, Option<arboard::Clipboard>> = CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        *slot = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    match slot.as_mut() {
        Some(clipboard) => clipboard.set_text(text.to_string()).map_err(|e| e.to_string()),
        None => Err("the clipboard is not available".into()),
    }
}

/// Opens a folder, a file or an https address with its default app.
pub fn open(target: &str) {
    let target = target.to_string();
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::thread::spawn(move || match std::process::Command::new(opener).arg(&target).spawn() {
        Ok(mut child) => {
            let _ = child.wait();
        }
        Err(e) => tracing::warn!(error = %e, "xdg-open is not available"),
    });
}

/// Asks for a database backup file. Blocks, so it must not run on the UI thread.
pub fn pick_database() -> Option<String> {
    rfd::FileDialog::new()
        .set_title("Choose a database backup")
        .add_filter("Database backup", &["db"])
        .pick_file()
        .map(|path| path.display().to_string())
}

/// Installing a downloaded update from inside the app is not done on Linux yet.
/// The package for the distribution is installed instead.
pub fn run_installer_silently(_path: &Path) -> std::result::Result<(), String> {
    Err("updates are installed from the package on Linux".into())
}
