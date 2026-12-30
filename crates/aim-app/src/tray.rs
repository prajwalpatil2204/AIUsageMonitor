//! The icon next to the clock and its menu.

use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NINF_KEY, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, GetSystemMetrics,
    LoadImageW, PostMessageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, HICON,
    IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_NULL, WNDCLASSW,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// A click on the icon itself.
    OpenLast,
    OpenDashboard,
    OpenSettings,
    ToggleOverlay,
    ToggleRings,
    Collect,
    ToggleAutostart,
    GetUpdate,
    Quit,
}

/// What the icon and its menu show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub summary: String,
    pub overlay: bool,
    pub rings: bool,
    pub autostart: bool,
    /// A newer version of the app, or empty.
    pub update: String,
}

struct Shared {
    shown: Shown,
    on_command: Option<fn(Command)>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    shown: Shown { summary: String::new(), overlay: false, rings: false, autostart: false, update: String::new() },
    on_command: None,
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sent by Windows when the user does something with the icon.
const WM_ICON: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
const SEPARATOR: &str = "";

pub struct Tray {
    window: HWND,
}

impl Tray {
    /// `on_command` is called on this thread.
    pub fn new(on_command: fn(Command)) -> windows::core::Result<Tray> {
        shared().on_command = Some(on_command);
        const CLASS: PCWSTR = w!("TokenPulseTray");
        unsafe {
            let instance = GetModuleHandleW(None)?;
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            });
            // Not a message-only window: those are not told about a new taskbar.
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("TokenPulse"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            add_icon(window);
            Ok(Tray { window })
        }
    }

    pub fn show(&self, shown: Shown) {
        let changed = {
            let mut shared = shared();
            let changed = shared.shown.summary != shown.summary;
            shared.shown = shown;
            changed
        };
        if changed {
            send(self.window, NIM_MODIFY);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        send(self.window, NIM_DELETE);
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

fn icon() -> HICON {
    // The icon of the program, see build.rs. It lives as long as the app.
    static ICON: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let icon = *ICON.get_or_init(|| unsafe {
        let (width, height) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let loaded = LoadImageW(module, PCWSTR(1 as _), IMAGE_ICON, width, height, LR_DEFAULTCOLOR);
        loaded.map_or(0, |handle| handle.0 as usize)
    });
    HICON(icon as *mut _)
}

fn send(window: HWND, action: NOTIFY_ICON_MESSAGE) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_ICON,
        hIcon: icon(),
        ..Default::default()
    };
    let mut tip = [0u16; 128];
    // The last place stays empty to mark the end.
    for (place, letter) in tip.iter_mut().take(127).zip(shared().shown.summary.encode_utf16()) {
        *place = letter;
    }
    data.szTip = tip;
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    unsafe { Shell_NotifyIconW(action, &data) }.as_bool()
}

fn add_icon(window: HWND) {
    if send(window, NIM_ADD) {
        send(window, NIM_SETVERSION);
    } else {
        // Added when Windows says that the taskbar is ready.
        tracing::warn!("tray icon not shown yet");
    }
}

fn run(command: Command) {
    let on_command = shared().on_command;
    if let Some(on_command) = on_command {
        on_command(command);
    }
}

/// Ends the app, as Exit in the menu does.
pub fn quit() {
    run(Command::Quit);
}

unsafe extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let taskbar_created = *TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
    if message == taskbar_created {
        add_icon(window);
        return LRESULT(0);
    }
    if message == WM_CLOSE {
        // Someone asks the app to end. Without this only the icon would go.
        quit();
        return LRESULT(0);
    }
    if message != WM_ICON {
        return DefWindowProcW(window, message, wparam, lparam);
    }
    const BY_KEY: u32 = NIN_SELECT | NINF_KEY;
    match lparam.0 as u32 & 0xffff {
        NIN_SELECT | BY_KEY => run(Command::OpenLast),
        WM_CONTEXTMENU => {
            let at = POINT { x: (wparam.0 & 0xffff) as i16 as i32, y: (wparam.0 >> 16 & 0xffff) as i16 as i32 };
            if let Some(command) = choose(window, at) {
                run(command);
            }
        }
        _ => {}
    }
    LRESULT(0)
}

/// Entries of the menu: what they do, their text, and whether they are ticked.
fn entries(shown: &Shown) -> Vec<(Command, String, bool)> {
    let hide_or_show = |on: bool, what: &str| format!("{} {what}", if on { "Hide" } else { "Show" });
    let mut list = Vec::new();
    if !shown.update.is_empty() {
        list.push((Command::GetUpdate, format!("Get version {}", shown.update), false));
    }
    list.extend([
        (Command::OpenDashboard, "Open dashboard".into(), false),
        (Command::ToggleOverlay, hide_or_show(shown.overlay, "overlay"), false),
        (Command::ToggleRings, hide_or_show(shown.rings, "taskbar rings"), false),
        (Command::Collect, "Collect now".into(), false),
        (Command::OpenSettings, "Settings".into(), false),
        (Command::Quit, SEPARATOR.into(), false),
        (Command::ToggleAutostart, "Start with Windows".into(), shown.autostart),
        (Command::Quit, SEPARATOR.into(), false),
        (Command::Quit, "Exit".into(), false),
    ]);
    list
}

/// Shows the menu and waits for the choice.
unsafe fn choose(window: HWND, at: POINT) -> Option<Command> {
    let entries = entries(&shared().shown);
    let menu = CreatePopupMenu().ok()?;
    for (i, (_, text, ticked)) in entries.iter().enumerate() {
        let kind = match (text.as_str(), ticked) {
            (SEPARATOR, _) => MF_SEPARATOR,
            (_, true) => MF_STRING | MF_CHECKED,
            _ => MF_STRING,
        };
        // 0 means that nothing was chosen.
        let _ = AppendMenuW(menu, kind, i + 1, &HSTRING::from(text));
    }
    // Without this the menu stays open when the user clicks somewhere else.
    let _ = SetForegroundWindow(window);
    let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
    let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None).0;
    let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
    let index = usize::try_from(chosen - 1).ok()?;
    entries.get(index).map(|entry| entry.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_says_what_a_click_does() {
        let titles = |shown: &Shown| entries(shown).into_iter().map(|e| e.1).collect::<Vec<_>>();
        let off = titles(&Shown::default());
        assert_eq!(off[..3], ["Open dashboard", "Show overlay", "Show taskbar rings"]);
        let on = Shown { overlay: true, rings: true, autostart: true, update: "1.7.0".into(), ..Default::default() };
        assert_eq!(titles(&on)[..4], ["Get version 1.7.0", "Open dashboard", "Hide overlay", "Hide taskbar rings"]);
        assert_eq!(entries(&on).iter().filter(|e| e.2).count(), 1);
    }
}
