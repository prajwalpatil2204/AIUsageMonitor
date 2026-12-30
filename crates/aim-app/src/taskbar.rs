//! Finds free room on the Windows taskbar and keeps the rings there.
//!
//! Works with every place and size of the main taskbar: icons in the middle or
//! at the left (Windows 10 and 11), small icons, a taskbar at the side of the
//! screen, one that hides itself, and right-to-left languages. The rings never
//! cover a button: they are only shown where the taskbar is empty.
//!
//! The taskbar owns the window of the rings. While the Start menu or the search
//! is open, Windows lifts the taskbar above all windows of normal apps, and only
//! windows it owns come along. The window is not made a child of the taskbar:
//! that would tie the message queues together, and a pause in this app would
//! also stop the taskbar.

use crate::win;
use aim_core::settings::TaskbarPosition;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::{Duration, Instant};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, SetWinEventHook, TreeScope_Descendants, UIA_BoundingRectanglePropertyId,
    UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_ProcessIdPropertyId,
    UnhookWinEvent, HWINEVENTHOOK,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetDesktopWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER, EVENT_SYSTEM_FOREGROUND, GWLP_HWNDPARENT, GWL_EXSTYLE,
    GW_HWNDNEXT, GW_OWNER, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WINEVENT_OUTOFCONTEXT, WS_EX_TOPMOST,
};

/// How often the buttons are read again. A new window is noticed at once.
const READ_EVERY: Duration = Duration::from_secs(2);
/// The same while nobody uses the PC: the buttons hardly ever change then.
const READ_EVERY_IDLE: Duration = Duration::from_secs(10);
/// Below this height, in logical pixels, only a small ring and one line fit.
const SMALL: f64 = 38.0;
/// Empty space around the rings, in logical pixels.
const MARGIN: f64 = 8.0;

// ---------------------------------------------------------------------------
// Free room
// ---------------------------------------------------------------------------

/// An empty part of the taskbar, measured along its long side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Gap {
    from: i32,
    to: i32,
    /// The rings go to the end of the gap instead of its start.
    at_end: bool,
}

impl Gap {
    fn place(&self, length: i32, margin: i32) -> Option<i32> {
        let fits = self.to - self.from >= length + 2 * margin;
        fits.then(|| if self.at_end { self.to - margin - length } else { self.from + margin })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Room {
    /// Between the end of the screen and the first button.
    outer: Gap,
    /// Between the last button and the icons next to the clock.
    clock: Gap,
}

impl Room {
    /// `bar`, `tray` and `buttons` are (start, end) along the long side.
    fn new(bar: (i32, i32), tray: (i32, i32), buttons: &[(i32, i32)]) -> Room {
        let in_tray = |b: &(i32, i32)| b.0 >= tray.0 && b.1 <= tray.1;
        let used = buttons.iter().copied().filter(|b| b.1 > b.0 && !in_tray(b));
        let (first, last) = used.fold((i32::MAX, i32::MIN), |(a, z), b| (a.min(b.0), z.max(b.1)));
        let mirrored = tray.0 - bar.0 < bar.1 - tray.1;
        if first > last {
            // No buttons at all: everything up to the clock is free.
            let clock = if mirrored {
                Gap { from: tray.1, to: bar.1, at_end: false }
            } else {
                Gap { from: bar.0, to: tray.0, at_end: true }
            };
            return Room { outer: Gap { at_end: !clock.at_end, ..clock }, clock };
        }
        if mirrored {
            Room {
                outer: Gap { from: last, to: bar.1, at_end: true },
                clock: Gap { from: tray.1, to: first, at_end: false },
            }
        } else {
            Room {
                outer: Gap { from: bar.0, to: first, at_end: false },
                clock: Gap { from: last, to: tray.0, at_end: true },
            }
        }
    }

    /// Start of the rings, and whether the names fit next to them. `full` is the
    /// length with names, if they are wanted. None when the taskbar is full.
    fn place(&self, full: Option<i32>, short: i32, margin: i32, wanted: TaskbarPosition) -> Option<(i32, bool)> {
        let with_names = |gap: Gap| full.and_then(|full| gap.place(full, margin)).map(|at| (at, true));
        let without = |gap: Gap| gap.place(short, margin).map(|at| (at, false));
        let (outer, clock) = (self.outer, self.clock);
        match wanted {
            // Names matter more than the place.
            TaskbarPosition::Auto => {
                with_names(outer).or_else(|| with_names(clock)).or_else(|| without(outer)).or_else(|| without(clock))
            }
            // The place matters more than the names.
            TaskbarPosition::NearClock => {
                with_names(clock).or_else(|| without(clock)).or_else(|| with_names(outer)).or_else(|| without(outer))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Reading the buttons
// ---------------------------------------------------------------------------

/// Free room at the last reading. The buttons are read on their own thread,
/// because Windows has to ask the taskbar for them.
static ROOM: Mutex<Option<Room>> = Mutex::new(None);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// Set to read the buttons without waiting.
static ASKED: AtomicBool = AtomicBool::new(false);
static READER: OnceLock<Thread> = OnceLock::new();
static CHANGED: OnceLock<fn()> = OnceLock::new();

/// Starts or stops following the taskbar. `changed` can be called on any
/// thread, whenever the rings may have to move.
pub fn watch(on: bool, changed: fn()) {
    let _ = CHANGED.set(changed);
    WATCHING.store(on, Ordering::Relaxed);
    if on && READER.get().is_none() {
        match std::thread::Builder::new().name("aim-taskbar".into()).spawn(read_buttons) {
            Ok(thread) => drop(READER.set(thread.thread().clone())),
            Err(e) => tracing::warn!(error = %e, "taskbar buttons are not read"),
        }
    }
    read_again();
}

fn read_again() {
    ASKED.store(true, Ordering::Relaxed);
    if let Some(reader) = READER.get() {
        reader.unpark();
    }
}

fn notify() {
    if let Some(changed) = CHANGED.get() {
        changed();
    }
}

fn read_buttons() {
    let automation: Result<IUIAutomation> = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
    };
    if let Err(e) = &automation {
        tracing::warn!(error = %e, "taskbar buttons cannot be read");
    }
    loop {
        if !WATCHING.load(Ordering::Relaxed) {
            std::thread::park();
            continue;
        }
        ASKED.store(false, Ordering::Relaxed);
        let (read_at, input) = (Instant::now(), last_input());
        if let Some(room) = unsafe { read_room(automation.as_ref().ok()) } {
            let before = ROOM.lock().unwrap_or_else(PoisonError::into_inner).replace(room);
            if before != Some(room) {
                notify();
            }
        }
        loop {
            std::thread::park_timeout(READ_EVERY);
            let idle = last_input() == input && read_at.elapsed() < READ_EVERY_IDLE;
            if ASKED.load(Ordering::Relaxed) || !idle {
                break;
            }
        }
    }
}

/// When the keyboard or mouse was last used, in Windows' own milliseconds.
fn last_input() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    let _ = unsafe { GetLastInputInfo(&mut info) };
    info.dwTime
}

unsafe fn read_room(automation: Option<&IUIAutomation>) -> Option<Room> {
    let bar = find_taskbar()?;
    let area = rect_of(bar)?;
    let along = |r: RECT| if is_vertical(area) { (r.top, r.bottom) } else { (r.left, r.right) };
    let end = along(area).1;
    let tray = child_rect(bar, w!("TrayNotifyWnd")).map(along).unwrap_or((end, end));
    let buttons = match automation.map(|a| button_rects(a, bar)) {
        Some(Ok(rects)) if !rects.is_empty() => rects.into_iter().map(along).collect(),
        // Without a list of buttons only the edges are known to be free.
        _ => {
            let start = child_rect(bar, w!("Start")).map(along)?;
            let apps = child_rect(bar, w!("ReBarWindow32")).map(along).unwrap_or(start);
            vec![start, apps]
        }
    };
    Some(Room::new(along(area), tray, &buttons))
}

unsafe fn button_rects(automation: &IUIAutomation, bar: HWND) -> Result<Vec<RECT>> {
    let kind = |id: i32| automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &id.into());
    // The search box of Windows 10 can be a text field.
    let buttons = automation.CreateOrCondition(&kind(UIA_ButtonControlTypeId.0)?, &kind(UIA_EditControlTypeId.0)?)?;
    // The rings are listed as a part of the taskbar, because it owns them.
    let own = automation.CreatePropertyCondition(UIA_ProcessIdPropertyId, &(std::process::id() as i32).into())?;
    let condition = automation.CreateAndCondition(&buttons, &automation.CreateNotCondition(&own)?)?;
    let cache = automation.CreateCacheRequest()?;
    cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
    let found = automation.ElementFromHandle(bar)?.FindAllBuildCache(TreeScope_Descendants, &condition, &cache)?;
    (0..found.Length()?).map(|i| found.GetElement(i)?.CachedBoundingRectangle()).collect()
}

// ---------------------------------------------------------------------------
// The taskbar window
// ---------------------------------------------------------------------------

unsafe fn find_taskbar() -> Option<HWND> {
    FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()
}

unsafe fn rect_of(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect).ok()?;
    Some(rect)
}

unsafe fn child_rect(bar: HWND, class: PCWSTR) -> Option<RECT> {
    rect_of(FindWindowExW(Some(bar), None, class, PCWSTR::null()).ok()?)
}

fn is_vertical(area: RECT) -> bool {
    area.bottom - area.top > area.right - area.left
}

/// The main taskbar while it can be seen.
pub struct Taskbar {
    hwnd: HWND,
    area: RECT,
    screen: RECT,
    /// Physical pixels for one logical pixel.
    pub factor: f64,
    pub vertical: bool,
    /// Small icons of Windows 10.
    pub small: bool,
}

/// None while there is no taskbar to see: a full-screen app is open, or the
/// taskbar hides itself.
pub fn visible() -> Option<Taskbar> {
    unsafe {
        let hwnd = find_taskbar()?;
        follow(hwnd);
        let area = rect_of(hwnd)?;
        let (screen, factor) = win::monitor_of(hwnd)?;
        // Windows takes the taskbar out of the topmost windows for full-screen apps.
        let on_top = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0;
        let inside = area.left >= screen.left
            && area.top >= screen.top
            && area.right <= screen.right
            && area.bottom <= screen.bottom;
        if !on_top || !inside || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let vertical = is_vertical(area);
        let small = !vertical && ((area.bottom - area.top) as f64) < SMALL * factor;
        Some(Taskbar { hwnd, area, screen, factor, vertical, small })
    }
}

/// False after Windows removed the window together with the taskbar.
pub fn exists(hwnd: HWND) -> bool {
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

pub fn hide(hwnd: HWND) {
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
}

impl Taskbar {
    /// Changes when Windows restarts the taskbar.
    pub fn id(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// Finds room for the rings. The lengths are logical pixels; the result is
    /// the start in physical pixels and whether the names fit.
    pub fn find_room(&self, full: Option<f64>, short: f64, wanted: TaskbarPosition) -> Option<(i32, bool)> {
        let room = (*ROOM.lock().unwrap_or_else(PoisonError::into_inner))?;
        let physical = |length: f64| (length * self.factor).ceil() as i32;
        room.place(full.map(physical), physical(short), physical(MARGIN), wanted)
    }

    /// Size of the rings in physical pixels, for a length in logical ones.
    pub fn size(&self, length: f64) -> (i32, i32) {
        let length = (length * self.factor).ceil() as i32;
        if self.vertical {
            (self.area.right - self.area.left, length)
        } else {
            (length, self.area.bottom - self.area.top)
        }
    }

    /// Shows the rings from `start`, as wide or high as the taskbar.
    pub fn show(&self, hwnd: HWND, start: i32, length: f64) {
        let (width, height) = self.size(length);
        let target = if self.vertical {
            RECT { top: start, bottom: start + height, ..self.area }
        } else {
            RECT { left: start, right: start + width, ..self.area }
        };
        unsafe {
            // The task view puts the taskbar above the rings, even though it owns
            // them. The order cannot be read while the taskbar is lifted: then
            // this moves the rings to the top at every check.
            let in_place = rect_of(hwnd) == Some(target) && IsWindowVisible(hwnd).as_bool();
            if !in_place || !is_above(hwnd, self.hwnd) {
                move_to(hwnd, target);
            }
            // Only found below the rings while it is not lifted.
            if LINKED.get() != Some((hwnd, self.hwnd)) && is_above(hwnd, self.hwnd) {
                self.link(hwnd);
            }
        }
    }

    /// Makes the taskbar the owner of the rings, once. The taskbar must not be
    /// lifted at that moment: Windows would refuse, and leave the rings in the
    /// upper layer. It also reports no owner while the taskbar is lifted, so the
    /// link is remembered instead of asked for.
    unsafe fn link(&self, hwnd: HWND) {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, self.hwnd.0 as isize);
        if GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| owner == self.hwnd) {
            LINKED.set(Some((hwnd, self.hwnd)));
        }
    }

    /// Puts the info box next to the taskbar. `center` is the middle of the ring
    /// in logical pixels from the start of the ring window `rings`.
    pub fn show_hint(&self, hint: HWND, rings: HWND, center: f64, size: (f64, f64)) {
        let Some(rings) = (unsafe { rect_of(rings) }) else { return };
        let physical = |length: f64| (length * self.factor).ceil() as i32;
        let target = hint_rect(
            self.area,
            self.screen,
            if self.vertical { rings.top } else { rings.left } + physical(center),
            (physical(size.0), physical(size.1)),
            physical(MARGIN),
        );
        unsafe { move_to(hint, target) };
    }
}

unsafe fn move_to(hwnd: HWND, r: RECT) {
    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
}

/// Next to the taskbar on the side of the desktop, centered on the ring and
/// completely on the screen.
fn hint_rect(bar: RECT, screen: RECT, center: i32, (w, h): (i32, i32), margin: i32) -> RECT {
    let along = |from: i32, to: i32, length: i32| (center - length / 2).min(to - length - margin).max(from + margin);
    let (left, top) = if is_vertical(bar) {
        let at_left = bar.left - screen.left < screen.right - bar.right;
        (if at_left { bar.right + margin } else { bar.left - margin - w }, along(screen.top, screen.bottom, h))
    } else {
        let at_top = bar.top - screen.top < screen.bottom - bar.bottom;
        (along(screen.left, screen.right, w), if at_top { bar.bottom + margin } else { bar.top - margin - h })
    };
    RECT { left, top, right: left + w, bottom: top + h }
}

unsafe fn is_above(hwnd: HWND, other: HWND) -> bool {
    let mut below = GetWindow(hwnd, GW_HWNDNEXT);
    while let Ok(window) = below {
        if window == other {
            return true;
        }
        below = GetWindow(window, GW_HWNDNEXT);
    }
    false
}

// ---------------------------------------------------------------------------
// Changes Windows reports
// ---------------------------------------------------------------------------

thread_local! {
    /// The taskbar the hooks below belong to, and the hooks.
    static FOLLOWED: Cell<Option<(HWND, [HWINEVENTHOOK; 3])>> = const { Cell::new(None) };
    /// The window of the rings and the taskbar that owns it.
    static LINKED: Cell<Option<(HWND, HWND)>> = const { Cell::new(None) };
}

/// Reacts at once when the taskbar moves above the rings, hides itself or
/// appears. Starts again when Windows restarted the taskbar.
unsafe fn follow(bar: HWND) {
    if FOLLOWED.get().is_some_and(|(followed, _)| followed == bar) {
        return;
    }
    if let Some((_, hooks)) = FOLLOWED.take() {
        for hook in hooks.into_iter().filter(|h| !h.is_invalid()) {
            let _ = UnhookWinEvent(hook);
        }
    }
    let mut process = 0;
    let thread = GetWindowThreadProcessId(bar, Some(&mut process));
    let hook = |event, process, thread| {
        SetWinEventHook(event, event, None, Some(on_event), process, thread, WINEVENT_OUTOFCONTEXT)
    };
    let hooks = [
        hook(EVENT_SYSTEM_FOREGROUND, 0, 0),
        hook(EVENT_OBJECT_REORDER, process, 0),
        hook(EVENT_OBJECT_LOCATIONCHANGE, process, thread),
    ];
    if hooks.iter().any(|h| h.is_invalid()) {
        tracing::warn!("some changes of the taskbar are not reported");
    }
    FOLLOWED.set(Some((bar, hooks)));
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    let bar = FOLLOWED.get().map(|(bar, _)| bar);
    let relevant = match event {
        EVENT_SYSTEM_FOREGROUND => {
            // The active window changes when an app starts or ends.
            read_again();
            true
        }
        EVENT_OBJECT_REORDER => hwnd == GetDesktopWindow() || Some(hwnd) == bar,
        _ => Some(hwnd) == bar,
    };
    if relevant && WATCHING.load(Ordering::Relaxed) {
        notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskbarPosition::{Auto, NearClock};

    const BAR: (i32, i32) = (0, 1920);
    const TRAY: (i32, i32) = (1560, 1920);

    #[test]
    fn centered_icons_leave_the_left_end_free() {
        let room = Room::new(BAR, TRAY, &[(822, 877), (878, 1098), (1561, 1601)]);
        assert_eq!(room.place(Some(450), 160, 10, Auto), Some((10, true)));
        assert_eq!(room.place(Some(440), 160, 10, NearClock), Some((1110, true)));
        // The chosen place is kept, also when the names do not fit there.
        assert_eq!(room.place(Some(450), 160, 10, NearClock), Some((1390, false)));
        // The weather button of Windows 11 takes the left end.
        let room = Room::new(BAR, TRAY, &[(10, 180), (822, 1098)]);
        assert_eq!(room.place(Some(440), 160, 10, Auto), Some((1110, true)));
    }

    #[test]
    fn icons_at_the_left_leave_room_next_to_the_clock() {
        let room = Room::new(BAR, TRAY, &[(0, 48), (48, 392), (392, 700)]);
        assert_eq!(room.place(Some(450), 160, 10, Auto), Some((1100, true)));
        // Many open apps: first the names go, then the rings.
        let room = Room::new(BAR, TRAY, &[(0, 1200)]);
        assert_eq!(room.place(Some(450), 160, 10, Auto), Some((1390, false)));
        let room = Room::new(BAR, TRAY, &[(0, 1500)]);
        assert_eq!(room.place(Some(450), 160, 10, Auto), None);
        // Names switched off.
        let room = Room::new(BAR, TRAY, &[(0, 48)]);
        assert_eq!(room.place(None, 160, 10, Auto), Some((1390, false)));
    }

    #[test]
    fn right_to_left_taskbars_are_mirrored() {
        let room = Room::new(BAR, (0, 360), &[(1872, 1920), (1400, 1872)]);
        assert_eq!(room.place(Some(450), 160, 10, Auto), Some((370, true)));
    }

    #[test]
    fn an_empty_taskbar_is_all_room() {
        let room = Room::new(BAR, TRAY, &[]);
        assert_eq!(room.place(Some(450), 160, 10, Auto), Some((10, true)));
        assert_eq!(room.place(Some(450), 160, 10, NearClock), Some((1100, true)));
    }

    #[test]
    fn the_info_box_stays_on_the_screen() {
        let screen = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let at = |bar, center| {
            let r = hint_rect(bar, screen, center, (300, 80), 10);
            (r.left, r.top)
        };
        assert_eq!(at(RECT { top: 1020, ..screen }, 30), (10, 930));
        assert_eq!(at(RECT { top: 1020, ..screen }, 1900), (1610, 930));
        assert_eq!(at(RECT { bottom: 60, ..screen }, 500), (350, 70));
        assert_eq!(at(RECT { right: 60, ..screen }, 1070), (70, 990));
        assert_eq!(at(RECT { left: 1860, ..screen }, 500), (1550, 460));
    }
}
