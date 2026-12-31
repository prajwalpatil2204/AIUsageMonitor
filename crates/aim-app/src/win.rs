//! Everything that talks to Windows directly: window styles, notifications,
//! autostart, single instance, theme and file dialogs.

use aim_core::settings::{Material, MonitorPreference, OverlayAnchor, OverlaySettings, OverlayShortcut};
use gpui::{Window, WindowBackgroundAppearance};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use windows::core::{w, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentThreadId, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
    INFINITE,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_U,
};
use windows::Win32::UI::Shell::{SetCurrentProcessExplicitAppUserModelID, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetMessageW, GetWindowRect, IsIconic, IsZoomed, MessageBoxW, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, MB_ICONERROR, MSG, PM_NOREMOVE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL,
    WM_CLOSE, WM_HOTKEY, WM_QUIT,
};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

pub const APP_NAME: &str = aim_core::APP_NAME;
/// Identifies the app to Windows notifications.
const APP_USER_MODEL_ID: &str = "PrajwalPatil.TokenPulse";
/// Passed by the autostart entry so the app starts in the tray.
pub const MINIMIZED_ARG: &str = "--minimized";

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

// ---------------------------------------------------------------------------
// Registry (current user)
// ---------------------------------------------------------------------------

fn write_text(key: &str, name: &str, value: &str) -> Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let bytes = (wide.len() * 2) as u32;
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            bytes,
        )
        .ok()
    }
}

fn delete_value(key: &str, name: &str) -> Result<()> {
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    result.ok()
}

fn has_text(key: &str, name: &str) -> bool {
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, None, None)
            .is_ok()
    }
}

fn read_number(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    let data = Some((&raw mut value).cast());
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, data, Some(&mut size)) }.ok().ok()?;
    Some(value)
}

const THEME_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

/// True when Windows apps use the dark theme.
pub fn system_is_dark() -> bool {
    read_number(THEME_KEY, w!("AppsUseLightTheme")) == Some(0)
}

/// The taskbar has its own theme setting. Without one it is dark.
pub fn taskbar_is_dark() -> bool {
    read_number(THEME_KEY, w!("SystemUsesLightTheme")).unwrap_or(0) == 0
}

/// True when the taskbar is painted in the accent color of Windows.
pub fn taskbar_has_accent_color() -> bool {
    read_number(THEME_KEY, w!("ColorPrevalence")) == Some(1)
}

// ---------------------------------------------------------------------------
// Start with Windows
// ---------------------------------------------------------------------------

pub fn autostart_enabled() -> bool {
    autostart_entry(APP_NAME) == Some(true)
}

/// Whether the entry of this name is switched on, or nothing if there is none.
fn autostart_entry(name: &str) -> Option<bool> {
    if !has_text(RUN_KEY, name) {
        return None;
    }
    // Task Manager's "Startup apps" list turns an entry off here: an odd first
    // byte means disabled.
    let mut data = [0u8; 12];
    let mut size = data.len() as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_APPROVED_KEY),
            &HSTRING::from(name),
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .is_ok()
    };
    Some(!(found && data[0] % 2 == 1))
}

/// Name of the app before it was called TokenPulse.
const LEGACY_NAME: &str = "AI Usage Monitor";

/// Runs once per install. It takes over the choice made under the old name and
/// otherwise applies the setting, which is on for a new install.
pub fn set_up_autostart(upgraded: bool, wanted: bool) -> Result<()> {
    if let Some(on) = first_autostart(autostart_entry(LEGACY_NAME), autostart_entry(APP_NAME), upgraded, wanted) {
        set_autostart(on)?;
    }
    delete_value(RUN_APPROVED_KEY, LEGACY_NAME)?;
    delete_value(RUN_KEY, LEGACY_NAME)
}

/// What to change on the first start, if anything.
fn first_autostart(legacy: Option<bool>, current: Option<bool>, upgraded: bool, wanted: bool) -> Option<bool> {
    match (current, legacy) {
        // Also when it is off: then the user did that in the Task Manager.
        (Some(_), _) => None,
        (None, Some(on)) => Some(on),
        // Version 1.3.1 removed the old entry without adding the new one, so a
        // missing entry is added again if the setting is on.
        (None, None) => (wanted && !upgraded).then_some(true),
    }
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    // Removing the Task Manager flag lets the user's latest choice win.
    delete_value(RUN_APPROVED_KEY, APP_NAME)?;
    if !enabled {
        return delete_value(RUN_KEY, APP_NAME);
    }
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
    write_text(RUN_KEY, APP_NAME, &format!("\"{}\" {MINIMIZED_ARG}", exe.display()))
}

// ---------------------------------------------------------------------------
// Single instance
// ---------------------------------------------------------------------------

/// Returns false when the app already runs; that instance is asked to show its
/// window. Otherwise `on_show` is called whenever a later start asks for it.
/// A copy with its own data folder does not count as the same app.
pub fn claim_single_instance(own_data: Option<&str>, on_show: fn()) -> bool {
    let copy = own_data.map_or(0, |folder| {
        let mut hasher = DefaultHasher::new();
        folder.to_lowercase().hash(&mut hasher);
        hasher.finish()
    });
    let name = |what: &str| match own_data {
        None => HSTRING::from(format!(r"Local\TokenPulse.{what}")),
        Some(_) => HSTRING::from(format!(r"Local\TokenPulse.{what}.{copy:x}")),
    };
    let (instance, show) = (name("Instance"), name("Show"));
    unsafe {
        // The handle is kept for the lifetime of the process.
        let _mutex = CreateMutexW(None, false, &instance);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &show) {
                let _ = SetEvent(event);
            }
            return false;
        }
        let Ok(event) = CreateEventW(None, false, false, &show) else { return true };
        let event = event.0 as usize;
        std::thread::spawn(move || loop {
            WaitForSingleObject(HANDLE(event as *mut _), INFINITE);
            on_show();
        });
    }
    true
}

// ---------------------------------------------------------------------------
// Keyboard shortcut
// ---------------------------------------------------------------------------

/// The thread that waits for the keys, by its Windows id.
static SHORTCUT: Mutex<Option<(u32, JoinHandle<()>)>> = Mutex::new(None);

/// Calls `pressed` when the user presses the keys in any app, instead of the
/// keys before. Returns false when another app has them.
pub fn set_shortcut(keys: OverlayShortcut, pressed: fn()) -> bool {
    let Ok(mut current) = SHORTCUT.lock() else { return false };
    if let Some((id, thread)) = current.take() {
        if unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok() {
            let _ = thread.join();
        }
    }
    let modifiers = match keys {
        OverlayShortcut::Off => return true,
        OverlayShortcut::CtrlAltU => MOD_CONTROL | MOD_ALT,
        OverlayShortcut::CtrlShiftU => MOD_CONTROL | MOD_SHIFT,
        OverlayShortcut::AltShiftU => MOD_ALT | MOD_SHIFT,
    };
    let (tell, told) = std::sync::mpsc::channel();
    // Windows sends the key press to the thread that asked for the keys.
    let thread = std::thread::spawn(move || unsafe {
        let mut message = MSG::default();
        // Creates the message queue, so that WM_QUIT cannot come too early.
        let _ = PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_NOREMOVE);
        let registered = RegisterHotKey(None, 1, modifiers | MOD_NOREPEAT, VK_U.0 as u32).is_ok();
        let _ = tell.send(registered.then(|| GetCurrentThreadId()));
        // 0 is WM_QUIT, and -1 an error.
        while registered && GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.message == WM_HOTKEY {
                pressed();
            }
        }
        if registered {
            let _ = UnregisterHotKey(None, 1);
        }
    });
    let id = told.recv().ok().flatten();
    *current = id.map(|id| (id, thread));
    id.is_some()
}

// ---------------------------------------------------------------------------
// Clipboard
// ---------------------------------------------------------------------------

pub fn copy_text(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(None)?;
        let copied = EmptyClipboard().and_then(|()| {
            let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let target = GlobalLock(memory).cast::<u16>();
            if target.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            target.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
            let _ = GlobalUnlock(memory);
            // The clipboard owns the memory from here.
            SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0)))
        });
        let _ = CloseClipboard();
        copied.map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

static TOAST_CLICKED: OnceLock<fn()> = OnceLock::new();

/// Registers the name and icon Windows shows on this app's notifications.
pub fn register_notifications(app_data_dir: &Path, on_click: fn()) {
    let _ = TOAST_CLICKED.set(on_click);
    let icon = app_data_dir.join("notification-icon.png");
    let _ = std::fs::write(&icon, include_bytes!("../icons/128x128.png"));
    let key = format!(r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}");
    let registered = write_text(&key, "DisplayName", APP_NAME)
        .and_then(|()| write_text(&key, "IconUri", &icon.display().to_string()))
        .and_then(|()| unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_USER_MODEL_ID)) });
    if let Err(e) = registered {
        tracing::warn!(error = %e, "notifications not registered");
    }
}

pub fn toast(title: &str, body: &str) -> Result<()> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape_xml(title),
        escape_xml(body)
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    if let Some(on_click) = TOAST_CLICKED.get() {
        toast.Activated(&windows::Foundation::TypedEventHandler::new(move |_, _| {
            on_click();
            Ok(())
        }))?;
    }
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_USER_MODEL_ID))?.Show(&toast)
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Other control characters are not allowed in XML.
            c if c.is_control() && c != '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

/// The Windows handle of a GPUI window, as a number that can be kept.
pub fn handle_of(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

pub fn set_dark_title_bar(handle: isize, dark: bool) {
    let value = BOOL::from(dark);
    let hwnd = HWND(handle as *mut _);
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const value).cast(), 4) };
}

/// Windows 11 22H2, the first one that draws all materials itself.
const BUILD_WITH_BACKDROPS: u32 = 22621;
/// Windows 10 1809, the first one where GPUI can blur what is behind a window.
const BUILD_WITH_BLUR: u32 = 17763;

fn windows_build() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut version =
            OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        let _ = unsafe { RtlGetVersion(&mut version) };
        version.dwBuildNumber
    })
}

/// Whether this version of Windows has the material.
pub fn has_material(material: Material) -> bool {
    match material {
        Material::Opaque => true,
        Material::Acrylic => windows_build() >= BUILD_WITH_BLUR,
        Material::Mica | Material::MicaAlt => windows_build() >= BUILD_WITH_BACKDROPS,
    }
}

/// "Transparency effects" in the settings of Windows.
pub fn transparency_is_on() -> bool {
    read_number(THEME_KEY, w!("EnableTransparency")) != Some(0)
}

/// How much of the own color lies over the material, so that text on it can be
/// read. Windows 11 colors its materials itself, Windows 10 only blurs.
pub fn tint_over(material: Material, dark: bool) -> f32 {
    match material {
        Material::Opaque => 1.0,
        Material::Acrylic if windows_build() < BUILD_WITH_BACKDROPS => 0.9,
        Material::Acrylic if dark => 0.5,
        // Over a dark desktop it would be too gray for dark text.
        Material::Acrylic => 0.75,
        Material::Mica | Material::MicaAlt => 0.0,
    }
}

/// The dashboard must leave its background free for the material to be seen.
pub fn set_material(window: &Window, material: Material) {
    use WindowBackgroundAppearance as Back;
    let modern = windows_build() >= BUILD_WITH_BACKDROPS;
    window.set_background_appearance(match material {
        Material::Opaque => Back::Opaque,
        Material::Acrylic if !modern => Back::Blurred,
        // GPUI has no acrylic of Windows 11: it is set below, in place of Mica.
        Material::Acrylic | Material::Mica => Back::MicaBackdrop,
        Material::MicaAlt => Back::MicaAltBackdrop,
    });
    if let (true, Some(handle)) = (modern, handle_of(window)) {
        let kind = match material {
            Material::Opaque => DWMSBT_NONE,
            Material::Acrylic => DWMSBT_TRANSIENTWINDOW,
            Material::Mica => DWMSBT_MAINWINDOW,
            Material::MicaAlt => DWMSBT_TABBEDWINDOW,
        };
        let hwnd = HWND(handle as *mut _);
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, (&raw const kind).cast(), 4) };
    }
}

unsafe fn info_of(monitor: HMONITOR) -> Option<(MONITORINFO, f64)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return None;
    }
    let (mut dpi, mut dpi_y) = (96u32, 96u32);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    Some((info, dpi as f64 / 96.0))
}

/// A place in the middle of the main monitor, without the taskbar, for a window
/// that wants this size: left, top, width and height in logical pixels.
pub fn centered(width: f64, height: f64) -> (f64, f64, f64, f64) {
    /// Title bar and edges, which are not part of the size.
    const FRAME: (f64, f64) = (16.0, 40.0);
    let monitor = unsafe { info_of(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)) };
    let Some((info, factor)) = monitor else { return (40.0, 40.0, width, height) };
    let logical = |v: i32| v as f64 / factor;
    let work = info.rcWork;
    let (room_x, room_y) = (logical(work.right - work.left), logical(work.bottom - work.top));
    let (w, h) = (width.min(room_x - FRAME.0), height.min(room_y - FRAME.1));
    let x = logical(work.left) + (room_x - w) / 2.0;
    let y = logical(work.top) + (room_y - h - FRAME.1) / 2.0;
    (x, y, w, h)
}

/// The area of the monitor a window is on, and its scaling.
pub fn monitor_of(hwnd: HWND) -> Option<(RECT, f64)> {
    unsafe {
        let (info, factor) = info_of(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY))?;
        Some((info.rcMonitor, factor))
    }
}

/// Shows the overlay without giving it the keyboard, above other windows or not.
pub fn show_overlay(hwnd: HWND, on_top: bool) {
    let level = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    let _ = unsafe { SetWindowPos(hwnd, Some(level), 0, 0, 0, 0, flags) };
}

/// The work area of the monitor chosen for the overlay, and its scaling.
pub fn overlay_monitor(settings: &OverlaySettings) -> Option<(RECT, f64)> {
    let mut point = POINT::default();
    unsafe {
        let monitor = match settings.monitor {
            MonitorPreference::FollowCursor if GetCursorPos(&mut point).is_ok() => {
                MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST)
            }
            _ => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let (info, factor) = info_of(monitor)?;
        Some((info.rcWork, factor))
    }
}

/// Where the overlay goes. All sizes are physical pixels.
pub fn anchored_position(work: RECT, anchor: OverlayAnchor, w: i32, h: i32, margin: i32) -> (i32, i32) {
    let x = match anchor {
        OverlayAnchor::BottomRight => work.right - w - margin,
        OverlayAnchor::BottomLeft => work.left + margin,
        OverlayAnchor::BottomCenter => work.left + (work.right - work.left - w) / 2,
    };
    (x, work.bottom - h - margin)
}

pub fn rect_of(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

/// True while a window is only a button on the taskbar.
pub fn is_minimized(handle: isize) -> bool {
    unsafe { IsIconic(HWND(handle as *mut _)) }.as_bool()
}

/// The caption buttons call these, so they work whatever the window's hit test reports.
pub fn minimize(handle: isize) {
    let _ = unsafe { ShowWindow(HWND(handle as *mut _), SW_MINIMIZE) };
}

pub fn toggle_maximize(handle: isize) {
    let hwnd = HWND(handle as *mut _);
    let command = if unsafe { IsZoomed(hwnd) }.as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
    let _ = unsafe { ShowWindow(hwnd, command) };
}

/// Runs a downloaded installer without its windows. It stops this app, updates
/// it, and starts it again (`/relaunch`, see installer.nsi).
pub fn run_installer_silently(path: &Path) -> std::result::Result<(), String> {
    std::process::Command::new(path).args(["/S", "/relaunch"]).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Sends the same message as the system close button, so the close and
/// close-to-tray rules apply.
pub fn close(handle: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(handle as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------

/// Opens a folder, a file or an https address with its default app. Windows may
/// handle other messages meanwhile, so this has a thread of its own.
pub fn open(target: &str) {
    let target = HSTRING::from(target);
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(None, w!("open"), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    });
}

/// Asks for a database file. Blocks, so it must not run on the UI thread.
pub fn pick_database() -> Option<String> {
    let mut file = [0u16; 1024];
    let filter: Vec<u16> = "Database backup (*.db)\0*.db\0All files\0*.*\0\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: w!("Restore a database backup"),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        return None;
    }
    let end = file.iter().position(|c| *c == 0).unwrap_or(file.len());
    Some(String::from_utf16_lossy(&file[..end]))
}

/// Shows an error and waits until it is closed. The box has its own thread, so
/// that this one handles no messages in the middle of something else.
pub fn error_box(message: &str) {
    let message = HSTRING::from(message);
    let shown = std::thread::spawn(move || unsafe {
        MessageBoxW(None, &message, &HSTRING::from(APP_NAME), MB_ICONERROR);
    });
    let _ = shown.join();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_stays_inside_the_work_area() {
        let work = RECT { left: 100, top: 0, right: 2020, bottom: 1032 };
        assert_eq!(anchored_position(work, OverlayAnchor::BottomRight, 340, 200, 12), (1668, 820));
        assert_eq!(anchored_position(work, OverlayAnchor::BottomLeft, 340, 200, 12), (112, 820));
        assert_eq!(anchored_position(work, OverlayAnchor::BottomCenter, 340, 200, 12), (890, 820));
    }

    #[test]
    fn notification_text_is_escaped() {
        assert_eq!(escape_xml("a<b> & \"c\"\u{1}"), "a&lt;b&gt; &amp; &quot;c&quot; ");
    }

    #[test]
    fn the_first_start_keeps_the_choice_of_the_user() {
        let (on, off) = (Some(true), Some(false));
        // Upgrade from the old name: same choice as there.
        assert_eq!(first_autostart(on, None, true, true), on);
        assert_eq!(first_autostart(off, None, true, true), off);
        assert_eq!(first_autostart(None, None, true, true), None);
        // New install.
        assert_eq!(first_autostart(None, None, false, true), on);
        // Upgrade from 1.3.1, which lost the entry.
        assert_eq!(first_autostart(None, None, false, false), None);
        // Whatever is set under the new name stays.
        assert_eq!(first_autostart(on, off, true, true), None);
        assert_eq!(first_autostart(None, off, false, true), None);
    }
}
