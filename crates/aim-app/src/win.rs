//! Everything that talks to Windows directly: window styles, notifications,
//! autostart, single instance, theme and file dialogs.

use aim_core::settings::{MonitorPreference, OverlayAnchor, OverlaySettings, OverlayShortcut};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use windows::core::{w, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    RRF_RT_REG_SZ,
};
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
    GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, MessageBoxW, PeekMessageW, PostThreadMessageW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST,
    HWND_TOPMOST, LWA_ALPHA, MB_ICONERROR, MSG, PM_NOREMOVE, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNORMAL, WM_HOTKEY,
    WM_QUIT, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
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

const INSTANCE_MUTEX: PCWSTR = w!("Local\\TokenPulse.Instance");
const SHOW_EVENT: PCWSTR = w!("Local\\TokenPulse.Show");

/// Returns false when the app already runs; that instance is asked to show its
/// window. Otherwise `on_show` is called whenever a later start asks for it.
pub fn claim_single_instance(on_show: fn()) -> bool {
    unsafe {
        // The handle is kept for the lifetime of the process.
        let _mutex = CreateMutexW(None, false, INSTANCE_MUTEX);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, SHOW_EVENT) {
                let _ = SetEvent(event);
            }
            return false;
        }
        let Ok(event) = CreateEventW(None, false, false, SHOW_EVENT) else { return true };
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

pub fn hwnd_of(window: &slint::Window) -> Option<HWND> {
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

pub fn set_dark_title_bar(hwnd: HWND, dark: bool) {
    let value = BOOL::from(dark);
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const value).cast(), 4) };
}

pub fn bring_to_front(hwnd: HWND) {
    let _ = unsafe { SetForegroundWindow(hwnd) };
}

/// Makes a tool window: no taskbar button, and it never takes keyboard focus.
pub fn style_panel(hwnd: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let wanted = style & !(WS_EX_APPWINDOW.0 as isize) | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 as isize;
        if style != wanted {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
        }
    }
}

/// Rounded corners, as far as this version of Windows has them.
pub fn round_corners(hwnd: HWND) {
    let round = DWMWCP_ROUND;
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), 4) };
}

/// A tool window with rounded corners and the chosen opacity.
pub fn style_overlay(hwnd: HWND, opacity: f64) {
    style_panel(hwnd);
    round_corners(hwnd);
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) | WS_EX_LAYERED.0 as isize);
        let alpha = (opacity.clamp(0.2, 1.0) * 255.0).round() as u8;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

/// Centers a window in the work area of its monitor, and shrinks it when it is
/// larger than that.
pub fn center(hwnd: HWND) {
    unsafe {
        let mut rect = RECT::default();
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetWindowRect(hwnd, &mut rect).is_err() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;
        let (w, h) = ((rect.right - rect.left).min(work.right - work.left), (rect.bottom - rect.top).min(work.bottom - work.top));
        let (x, y) = (work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2);
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
    }
}

/// The area of the monitor a window is on, and its scaling.
pub fn monitor_of(hwnd: HWND) -> Option<(RECT, f64)> {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let (mut dpi, mut dpi_y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        Some((info.rcMonitor, dpi as f64 / 96.0))
    }
}

fn topmost(on: bool) -> HWND {
    if on {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    }
}

/// Puts the overlay at its anchor, inside the work area of the chosen monitor.
/// `width` and `height` are logical pixels; returns the scaling of that monitor.
pub fn anchor_overlay(hwnd: HWND, settings: &OverlaySettings, width: f64, height: f64) -> f64 {
    unsafe {
        let mut point = POINT::default();
        let monitor = match settings.monitor {
            MonitorPreference::FollowCursor if GetCursorPos(&mut point).is_ok() => {
                MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST)
            }
            _ => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return 1.0;
        }
        let (mut dpi, mut dpi_y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let factor = dpi as f64 / 96.0;
        let (w, h) = ((width * factor).round() as i32, (height * factor).round() as i32);
        let (x, y) = anchored_position(info.rcWork, settings.anchor, w, h, (12.0 * factor) as i32);
        let _ = SetWindowPos(hwnd, Some(topmost(settings.always_on_top)), x, y, w, h, SWP_NOACTIVATE);
        factor
    }
}

fn anchored_position(work: RECT, anchor: OverlayAnchor, w: i32, h: i32, margin: i32) -> (i32, i32) {
    let x = match anchor {
        OverlayAnchor::BottomRight => work.right - w - margin,
        OverlayAnchor::BottomLeft => work.left + margin,
        OverlayAnchor::BottomCenter => work.left + (work.right - work.left - w) / 2,
    };
    (x, work.bottom - h - margin)
}

pub fn size_of(hwnd: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

/// Changes the height only. The bottom edge stays where it is, also when the
/// user moved the overlay.
pub fn resize_overlay(hwnd: HWND, settings: &OverlaySettings, height: f64, factor: f64) {
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return;
        }
        let h = (height * factor).round() as i32;
        let insert = Some(topmost(settings.always_on_top));
        let _ = SetWindowPos(hwnd, insert, rect.left, rect.bottom - h, rect.right - rect.left, h, SWP_NOACTIVATE);
    }
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------

/// Opens a folder, a file or an https address with its default app.
pub fn open(target: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(target), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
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

pub fn error_box(message: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(message), &HSTRING::from(APP_NAME), MB_ICONERROR);
    }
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
