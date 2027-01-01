//! The tray icon on Linux: a StatusNotifierItem. KDE shows it out of the box;
//! GNOME needs the AppIndicator extension. The menu matches the Windows one,
//! except for the overlay and the taskbar rings, which are Windows features.

use ksni::blocking::TrayMethods as _;
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// A click on the icon itself.
    OpenLast,
    OpenDashboard,
    OpenSettings,
    #[allow(dead_code)]
    ToggleOverlay,
    #[allow(dead_code)]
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

struct Icon {
    shown: Shown,
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "tokenpulse".into()
    }

    fn title(&self) -> String {
        aim_core::APP_NAME.into()
    }

    fn icon_name(&self) -> String {
        "tokenpulse".into()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: aim_core::APP_NAME.into(),
            description: self.shown.summary.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        run(Command::OpenLast);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: String, command: Command| -> MenuItem<Self> {
            StandardItem { label, activate: Box::new(move |_| run(command)), ..Default::default() }.into()
        };
        let mut menu = Vec::new();
        if !self.shown.update.is_empty() {
            menu.push(item(format!("Get version {}", self.shown.update), Command::GetUpdate));
        }
        menu.push(item("Open dashboard".into(), Command::OpenDashboard));
        menu.push(item("Collect now".into(), Command::Collect));
        menu.push(item("Settings".into(), Command::OpenSettings));
        menu.push(MenuItem::Separator);
        menu.push(
            CheckmarkItem {
                label: "Start with the desktop".into(),
                checked: self.shown.autostart,
                activate: Box::new(|_| run(Command::ToggleAutostart)),
                ..Default::default()
            }
            .into(),
        );
        menu.push(MenuItem::Separator);
        menu.push(item("Exit".into(), Command::Quit));
        menu
    }
}

pub struct Tray {
    handle: ksni::blocking::Handle<Icon>,
}

impl Tray {
    /// Shows the icon. Fails when the desktop has no tray (StatusNotifierItem).
    pub fn new(on_command: fn(Command)) -> Result<Tray, String> {
        *ON_COMMAND.lock().map_err(|_| "tray state is unavailable".to_string())? = Some(on_command);
        let handle = Icon { shown: Shown::default() }.spawn().map_err(|e| e.to_string())?;
        Ok(Tray { handle })
    }

    pub fn show(&self, shown: Shown) {
        self.handle.update(|icon| icon.shown = shown);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.handle.shutdown();
    }
}

/// Whether the desktop has a tray host. KDE has one; GNOME needs the AppIndicator
/// extension. Without one, the icon cannot be seen, so the app says so when its
/// window closes.
pub fn host_available() -> bool {
    let check = || -> zbus::Result<bool> {
        let connection = zbus::blocking::Connection::session()?;
        let reply = connection.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &"org.kde.StatusNotifierWatcher",
        )?;
        reply.body().deserialize::<bool>()
    };
    // If the bus cannot be asked, assume there is a host: no message is shown then.
    check().unwrap_or(true)
}
