//! The menu bar icon on macOS, made with `tray-icon`. It has the same interface
//! as `tray_linux.rs`, so the shared UI code does not change. The icon is a
//! template image: macOS draws it in the colour of the menu bar.
//!
//! The menu leaves out "Start with the desktop" for now: autostart on macOS is
//! not done yet (see `linux.rs`).

#![allow(dead_code)]

use std::sync::Mutex;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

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

/// The function that receives the commands, set when the icon is made.
static ON_COMMAND: Mutex<Option<fn(Command)>> = Mutex::new(None);

fn run(command: Command) {
    let on_command = ON_COMMAND.lock().ok().and_then(|slot| *slot);
    if let Some(on_command) = on_command {
        on_command(command);
    }
}

// Menu item ids. Fixed strings, so the event handler can map them back.
const ID_UPDATE: &str = "update";
const ID_DASHBOARD: &str = "dashboard";
const ID_COLLECT: &str = "collect";
const ID_SETTINGS: &str = "settings";
const ID_QUIT: &str = "quit";

/// Size of the template image in `icons/tray-mac-44.rgba` (RGBA, 44 x 44).
const ICON_SIZE: u32 = 44;
const ICON_RGBA: &[u8] = include_bytes!("../icons/tray-mac-44.rgba");

pub struct Tray {
    icon: TrayIcon,
    update: MenuItem,
}

impl Tray {
    /// Shows the icon in the menu bar. Must be called on the main thread.
    pub fn new(on_command: fn(Command)) -> Result<Tray, String> {
        *ON_COMMAND.lock().map_err(|_| "tray state is unavailable".to_string())? = Some(on_command);

        let update = MenuItem::with_id(MenuId::new(ID_UPDATE), "Get update", false, None);
        let menu = Menu::new();
        let dashboard = MenuItem::with_id(MenuId::new(ID_DASHBOARD), "Open dashboard", true, None);
        let collect = MenuItem::with_id(MenuId::new(ID_COLLECT), "Collect now", true, None);
        let settings = MenuItem::with_id(MenuId::new(ID_SETTINGS), "Settings", true, None);
        let separator = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id(MenuId::new(ID_QUIT), "Quit TokenPulse", true, None);
        let items: [&dyn tray_icon::menu::IsMenuItem; 6] = [&update, &dashboard, &collect, &settings, &separator, &quit];
        for item in items {
            menu.append(item).map_err(|e| e.to_string())?;
        }

        let icon = Icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIZE, ICON_SIZE).map_err(|e| e.to_string())?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(icon)
            .with_icon_as_template(true)
            .with_tooltip(aim_core::APP_NAME)
            .build()
            .map_err(|e| e.to_string())?;

        // Menu clicks and icon clicks arrive on channels; the UI thread is
        // reached through `run`, as on Linux.
        std::thread::spawn(|| {
            while let Ok(event) = MenuEvent::receiver().recv() {
                let ids = [
                    (ID_UPDATE, Command::GetUpdate),
                    (ID_DASHBOARD, Command::OpenDashboard),
                    (ID_COLLECT, Command::Collect),
                    (ID_SETTINGS, Command::OpenSettings),
                    (ID_QUIT, Command::Quit),
                ];
                if let Some((_, command)) = ids.iter().find(|(id, _)| event.id == MenuId::new(*id)) {
                    run(*command);
                }
            }
        });
        std::thread::spawn(|| {
            while let Ok(event) = TrayIconEvent::receiver().recv() {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    run(Command::OpenLast);
                }
            }
        });

        tracing::info!("menu bar icon shown");
        Ok(Tray { icon: tray, update })
    }

    pub fn show(&self, shown: Shown) {
        let _ = self.icon.set_tooltip(Some(if shown.summary.is_empty() {
            aim_core::APP_NAME.to_string()
        } else {
            shown.summary.clone()
        }));
        if shown.update.is_empty() {
            self.update.set_text("Get update");
            self.update.set_enabled(false);
        } else {
            self.update.set_text(format!("Get version {}", shown.update));
            self.update.set_enabled(true);
        }
    }
}

/// macOS always has a menu bar, so the icon is always expected to be seen.
pub fn host_available() -> bool {
    true
}
