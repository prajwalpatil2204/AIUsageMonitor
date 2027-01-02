#![allow(dead_code)] // Nothing here is used on Linux yet, by design.

//! Stand-ins for the Windows-only overlay, taskbar rings and native font code.
//! The types have the same names and fields as on Windows, so the shared UI
//! compiles on Linux. Nothing here ever shows a window. The features themselves
//! are decided later (see the Linux port plan).

pub mod overlay {
    use crate::ui::types::QuotaBlock;
    use aim_core::settings::OverlaySettings;

    /// What the user does with the overlay.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Event {
        Refresh,
        ToggleCompact,
        OpenDashboard,
        Hide,
        OpenProvider(String),
    }

    /// Everything the overlay shows.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Content {
        pub blocks: Vec<QuotaBlock>,
        pub message: String,
        pub updated: String,
        pub collecting: bool,
        pub compact: bool,
        pub bars: bool,
        pub resets: bool,
        pub dark: bool,
        pub opacity: f64,
        pub scale: f64,
    }

    pub struct Overlay;

    impl Overlay {
        pub fn new(_on_event: fn(Event)) -> Result<Overlay, String> {
            Err("the overlay is not available on Linux yet".into())
        }

        pub fn show(&self, _content: Content, _settings: &OverlaySettings, _anchor: bool) {}
    }
}

pub mod rings {
    /// What the user does with the rings.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Event {
        /// The pointer rests on the ring of this provider, whose middle is this far
        /// from the start of the window, in logical pixels.
        Entered(String, f64),
        Left,
        Clicked(String),
    }
}

pub mod native {
    /// Windows picks the first installed font of the list. Linux uses its default
    /// (an empty name). macOS has no such fallback, so it names a font every Mac has.
    pub fn first_font(_names: &[&'static str]) -> &'static str {
        if cfg!(target_os = "macos") {
            "Helvetica Neue"
        } else {
            ""
        }
    }
}
