//! Everything on the screen besides the dashboard: tray icon, overlay, rings on
//! the taskbar and the box with the limits of one ring.
//!
//! These are plain windows. Calling Windows can deliver other messages first,
//! also to the dashboard, which must not happen while GPUI is busy. So the
//! functions here only run between its tasks, see `later`.

use super::post;
use super::types::{Fact, Ring};
#[cfg(windows)]
use crate::overlay::Overlay;
use crate::overlay;
#[cfg(windows)]
use crate::rings::{Hint, Rings};
#[cfg(windows)]
use crate::taskbar;
use crate::tray::{Shown, Tray};
#[cfg(windows)]
use crate::win;
use aim_core::settings::{OverlaySettings, TaskbarSettings};
use gpui::App;
use std::cell::RefCell;

#[derive(Default)]
pub struct Panels {
    tray: Option<Tray>,
    // The overlay, the taskbar rings and their hint are Windows features for now.
    #[cfg(windows)]
    overlay: Option<Overlay>,
    #[cfg(windows)]
    rings: Option<Rings>,
    /// What the rings show, to make them again after the taskbar restarted.
    #[cfg(windows)]
    ring_list: Vec<Ring>,
    #[cfg(windows)]
    ring_settings: TaskbarSettings,
    /// The taskbar the rings were made for.
    #[cfg(windows)]
    bar: Option<isize>,
    #[cfg(windows)]
    hint: Option<Hint>,
}

thread_local! {
    static PANELS: RefCell<Panels> = RefCell::default();
}

/// Runs `action` as soon as GPUI is not in use, in the order of the calls.
pub fn later(cx: &App, action: impl FnOnce(&mut Panels) + 'static) {
    cx.spawn(async move |_| run(action)).detach();
}

/// Only for code that does not run inside GPUI.
pub fn run(action: impl FnOnce(&mut Panels)) {
    PANELS.with(|panels| {
        // Windows may call back while a panel is changed. What is wanted then is
        // done by the next check.
        if let Ok(mut panels) = panels.try_borrow_mut() {
            action(&mut panels);
        }
    });
}

impl Panels {
    pub fn show_tray(&mut self, shown: Shown) {
        if self.tray.is_none() {
            match Tray::new(|command| post(move |ui, cx| ui.on_tray(command, cx))) {
                Ok(tray) => self.tray = Some(tray),
                Err(e) => return tracing::error!(error = %e, "tray icon not shown"),
            }
        }
        if let Some(tray) = &self.tray {
            tray.show(shown);
        }
    }

    /// `anchor` moves the overlay back to its configured place. Without content
    /// it is removed.
    #[cfg(windows)]
    pub fn show_overlay(&mut self, content: Option<overlay::Content>, settings: &OverlaySettings, anchor: bool) {
        let Some(content) = content else {
            self.overlay = None;
            return;
        };
        let created = self.overlay.is_none();
        if created {
            match Overlay::new(|event| post(move |ui, cx| ui.on_overlay(event, cx))) {
                Ok(overlay) => self.overlay = Some(overlay),
                Err(e) => return tracing::error!(error = %e, "overlay not created"),
            }
        }
        if let Some(overlay) = &self.overlay {
            overlay.show(content, settings, created || anchor);
        }
    }

    /// An empty list removes the rings.
    #[cfg(windows)]
    pub fn show_rings(&mut self, list: Vec<Ring>, settings: TaskbarSettings) {
        (self.ring_list, self.ring_settings) = (list, settings);
        if self.ring_list.is_empty() {
            self.rings = None;
            self.bar = None;
            self.hint = None;
            return taskbar::watch(false, super::request_place_rings);
        }
        match &self.rings {
            Some(rings) => rings.set_rings(self.ring_list.clone()),
            None => {
                self.make_rings();
                taskbar::watch(true, super::request_place_rings);
            }
        }
        self.place_rings();
    }

    #[cfg(windows)]
    fn make_rings(&mut self) {
        self.hint = None;
        self.bar = None;
        // The old window goes first, so that there are never two.
        self.rings = None;
        match Rings::new(|event| post(move |ui, cx| ui.on_ring(event, cx))) {
            Ok(rings) => {
                rings.set_rings(self.ring_list.clone());
                self.rings = Some(rings);
            }
            Err(e) => tracing::error!(error = %e, "taskbar rings not created"),
        }
    }

    /// Keeps the rings on the taskbar. Cheap when nothing changed.
    #[cfg(windows)]
    pub fn place_rings(&mut self) {
        if self.ring_list.is_empty() {
            return;
        }
        // The taskbar takes the window along when it closes.
        if !self.rings.as_ref().is_some_and(|rings| taskbar::exists(rings.hwnd())) {
            self.make_rings();
        }
        let bar = taskbar::visible();
        if let Some(bar) = &bar {
            if self.bar.is_some_and(|id| id != bar.id()) {
                // The old window may have been left in the layer of a lifted taskbar.
                self.make_rings();
            }
            self.bar = Some(bar.id());
        }
        let Some(rings) = &self.rings else { return };
        let hwnd = rings.hwnd();
        let place = bar.and_then(|bar| {
            let (full, short) = rings.lengths(bar.vertical, bar.small, bar.factor);
            let with_names = self.ring_settings.show_names && !bar.vertical;
            let (start, names) = bar.find_room(with_names.then_some(full), short, self.ring_settings.position)?;
            Some((bar, start, names, if names { full } else { short }))
        });
        let Some((bar, start, names, length)) = place else {
            self.hint = None;
            return taskbar::hide(hwnd);
        };
        rings.set_colors(win::taskbar_is_dark(), win::taskbar_has_accent_color());
        rings.show(names, bar.size(length));
        bar.show(hwnd, start, length);
    }

    /// Shows the limits of a ring. `center` is the middle of the ring in logical
    /// pixels from the start of the first one.
    #[cfg(windows)]
    pub fn show_hint(&mut self, name: &str, lines: &[Fact], dark: bool, center: f64) {
        let (Some(rings), Some(bar)) = (&self.rings, taskbar::visible()) else { return };
        if self.hint.is_none() {
            match Hint::new() {
                Ok(hint) => self.hint = Some(hint),
                Err(e) => return tracing::error!(error = %e, "info box not created"),
            }
        }
        if let Some(hint) = &self.hint {
            if let Some(size) = hint.draw(name, lines, dark, bar.factor) {
                bar.show_hint(hint.hwnd(), rings.hwnd(), center, size);
            }
        }
    }

    #[cfg(windows)]
    pub fn hide_hint(&mut self) {
        self.hint = None;
    }

    /// Removes everything, so that no icon stays behind when the app ends.
    pub fn close(&mut self) {
        *self = Panels::default();
    }
}

/// On Linux these features are not there yet; the shared code still calls them.
#[cfg(unix)]
impl Panels {
    pub fn show_overlay(&mut self, _content: Option<overlay::Content>, _settings: &OverlaySettings, _anchor: bool) {}

    pub fn show_rings(&mut self, _list: Vec<Ring>, _settings: TaskbarSettings) {}

    pub fn place_rings(&mut self) {}

    pub fn show_hint(&mut self, _name: &str, _lines: &[Fact], _dark: bool, _center: f64) {}

    pub fn hide_hint(&mut self) {}
}
