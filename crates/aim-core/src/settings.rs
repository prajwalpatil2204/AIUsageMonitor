//! Application settings: a strongly typed view over the
//! `application_settings` key/value table, with documented defaults.

use crate::error::Result;
use crate::types::Theme;
use crate::db::Database;
use serde::{Deserialize, Serialize};

/// Poll interval bounds (seconds).
pub const MIN_REFRESH_SECS: u64 = 30;
pub const MAX_REFRESH_SECS: u64 = 3600;
pub const DEFAULT_REFRESH_SECS: u64 = 120;

/// Freshness threshold after which a provider reading is flagged as stale.
pub const DEFAULT_STALE_AFTER_SECS: i64 = 30 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OverlaySettings {
    pub enabled: bool,
    pub compact: bool,
    pub always_on_top: bool,
    /// Which edge/corner of the work area the overlay anchors to.
    pub anchor: OverlayAnchor,
    /// Monitor the overlay appears on.
    pub monitor: MonitorPreference,
    pub opacity: f64,
    pub show_reset_times: bool,
    pub show_progress_bars: bool,
    /// Name the provider with the most left.
    pub show_most_room: bool,
    /// Keys that show and hide the overlay in any app.
    pub shortcut: OverlayShortcut,
    /// Provider ids hidden from the overlay and the taskbar (empty = show all).
    pub hidden_providers: Vec<String>,
    /// Overlay scale factor for high-DPI desktops (1.0 = 100%).
    pub scale: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayAnchor {
    BottomRight,
    BottomLeft,
    BottomCenter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MonitorPreference {
    Primary,
    FollowCursor,
}

/// Off at first, because these keys stop working in every other app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayShortcut {
    Off,
    CtrlAltU,
    CtrlShiftU,
    AltShiftU,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        OverlaySettings {
            enabled: true,
            compact: true,
            always_on_top: true,
            anchor: OverlayAnchor::BottomRight,
            monitor: MonitorPreference::Primary,
            opacity: 0.97,
            show_reset_times: true,
            show_progress_bars: true,
            show_most_room: true,
            shortcut: OverlayShortcut::Off,
            hidden_providers: Vec::new(),
            scale: 1.0,
        }
    }
}

/// Rings on the taskbar, one for each provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskbarSettings {
    pub enabled: bool,
    /// Provider name and what is left, next to each ring.
    pub show_names: bool,
    pub position: TaskbarPosition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskbarPosition {
    /// The free left end of a centered taskbar, otherwise next to the clock.
    Auto,
    NearClock,
}

impl Default for TaskbarSettings {
    fn default() -> Self {
        TaskbarSettings { enabled: true, show_names: true, position: TaskbarPosition::Auto }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub thresholds: Vec<f64>,
    /// Warn when a limit probably runs out before it resets.
    pub notify_on_run_out: bool,
    /// Tell when a day has far more tokens than usual.
    pub notify_on_unusual_use: bool,
    pub notify_weekly_summary: bool,
    pub notify_on_reset: bool,
    pub notify_on_disconnect: bool,
    pub notify_on_collection_failure: bool,
    pub notify_on_stale_data: bool,
    /// Minimum minutes between two notifications of the same kind for the same
    /// provider, to avoid spam when a collector keeps failing.
    pub cooldown_minutes: i64,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        NotificationSettings {
            enabled: true,
            thresholds: vec![50.0, 75.0, 90.0, 95.0],
            notify_on_run_out: true,
            notify_on_unusual_use: true,
            notify_weekly_summary: true,
            notify_on_reset: true,
            notify_on_disconnect: true,
            notify_on_collection_failure: true,
            notify_on_stale_data: false,
            cooldown_minutes: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RetentionSettings {
    /// Days of raw usage records to keep; 0 = keep forever. Historical usage is
    /// only ever deleted when the user explicitly configures retention.
    pub usage_days: i64,
    /// Days of quota snapshots to keep; 0 = keep forever.
    pub quota_days: i64,
    /// Days of sync/notification history to keep.
    pub history_days: i64,
}

impl Default for RetentionSettings {
    fn default() -> Self {
        RetentionSettings { usage_days: 0, quota_days: 365, history_days: 90 }
    }
}

/// What is behind the menu and the title bar of the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Material {
    Opaque,
    Acrylic,
    Mica,
    MicaAlt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub refresh_interval_secs: u64,
    pub stale_after_secs: i64,
    pub start_with_windows: bool,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub theme: Theme,
    pub material: Material,
    /// Ask GitHub once a day whether there is a newer version.
    pub check_for_updates: bool,
    /// Show API-equivalent cost estimates next to token usage.
    pub show_cost_estimates: bool,
    pub overlay: OverlaySettings,
    pub taskbar: TaskbarSettings,
    pub notifications: NotificationSettings,
    pub retention: RetentionSettings,
    /// Provider ids that are disabled by the user.
    pub disabled_providers: Vec<String>,
    /// Path overrides configured by the user (empty = auto-detect).
    pub claude_dir_override: Option<String>,
    pub codex_dir_override: Option<String>,
    pub opencode_dir_override: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            refresh_interval_secs: DEFAULT_REFRESH_SECS,
            stale_after_secs: DEFAULT_STALE_AFTER_SECS,
            start_with_windows: true,
            start_minimized: false,
            close_to_tray: true,
            theme: Theme::System,
            material: Material::Opaque,
            check_for_updates: true,
            show_cost_estimates: true,
            overlay: OverlaySettings::default(),
            taskbar: TaskbarSettings::default(),
            notifications: NotificationSettings::default(),
            retention: RetentionSettings::default(),
            disabled_providers: Vec::new(),
            claude_dir_override: None,
            codex_dir_override: None,
            opencode_dir_override: None,
        }
    }
}

const SETTINGS_KEY: &str = "app.settings.v1";

impl AppSettings {
    /// Loads the settings. A missing value gets its default and keeps the others;
    /// a row that cannot be read at all never prevents startup.
    pub fn load(db: &Database) -> AppSettings {
        match db.get_setting(SETTINGS_KEY) {
            Ok(Some(raw)) => serde_json::from_str::<AppSettings>(&raw)
                .map(|mut s| {
                    s.sanitize();
                    s
                })
                .unwrap_or_default(),
            _ => AppSettings::default(),
        }
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let mut sanitized = self.clone();
        sanitized.sanitize();
        let raw = serde_json::to_string(&sanitized)?;
        db.set_setting(SETTINGS_KEY, &raw)?;
        Ok(())
    }

    /// Clamps values into sane ranges so a bad config can never make the app
    /// poll every millisecond or render an invisible overlay.
    pub fn sanitize(&mut self) {
        self.refresh_interval_secs = self.refresh_interval_secs.clamp(MIN_REFRESH_SECS, MAX_REFRESH_SECS);
        self.stale_after_secs = self.stale_after_secs.clamp(60, 24 * 3600);
        self.overlay.opacity = self.overlay.opacity.clamp(0.3, 1.0);
        self.overlay.scale = self.overlay.scale.clamp(0.75, 3.0);
        self.overlay.hidden_providers.sort();
        self.overlay.hidden_providers.dedup();
        self.disabled_providers.sort();
        self.disabled_providers.dedup();
        self.notifications.thresholds.retain(|t| (1.0..=100.0).contains(t));
        self.notifications.thresholds.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        self.notifications.thresholds.dedup_by(|a, b| (*a - *b).abs() < f64::EPSILON);
        if self.notifications.thresholds.is_empty() {
            self.notifications.thresholds = vec![50.0, 75.0, 90.0, 95.0];
        }
        self.notifications.cooldown_minutes = self.notifications.cooldown_minutes.clamp(1, 24 * 60);
    }

    pub fn provider_enabled(&self, provider_id: &str) -> bool {
        !self.disabled_providers.iter().any(|p| p == provider_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn defaults_are_sane() {
        let s = AppSettings::default();
        assert!(s.refresh_interval_secs >= MIN_REFRESH_SECS);
        assert_eq!(s.notifications.thresholds, vec![50.0, 75.0, 90.0, 95.0]);
    }

    #[test]
    fn sanitize_clamps_bad_values() {
        let mut s = AppSettings::default();
        s.refresh_interval_secs = 1;
        s.overlay.opacity = 5.0;
        s.overlay.scale = 100.0;
        s.notifications.thresholds = vec![-1.0, 200.0];
        s.sanitize();
        assert_eq!(s.refresh_interval_secs, MIN_REFRESH_SECS);
        assert_eq!(s.overlay.opacity, 1.0);
        assert_eq!(s.overlay.scale, 3.0);
        assert_eq!(s.notifications.thresholds, vec![50.0, 75.0, 90.0, 95.0]);
    }

    #[test]
    fn round_trips_through_database() {
        let db = Database::open_in_memory().unwrap();
        let mut s = AppSettings::default();
        s.refresh_interval_secs = 300;
        s.theme = Theme::Dark;
        s.overlay.compact = true;
        s.save(&db).unwrap();
        let loaded = AppSettings::load(&db);
        assert_eq!(loaded.refresh_interval_secs, 300);
        assert_eq!(loaded.theme, Theme::Dark);
        assert!(loaded.overlay.compact);
    }

    #[test]
    fn corrupt_settings_fall_back_to_defaults() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting(SETTINGS_KEY, "{ this is not json").unwrap();
        let loaded = AppSettings::load(&db);
        assert_eq!(loaded.refresh_interval_secs, DEFAULT_REFRESH_SECS);
    }

    #[test]
    fn provider_enabled_respects_disabled_list() {
        let mut s = AppSettings::default();
        s.disabled_providers = vec!["cursor".into()];
        assert!(!s.provider_enabled("cursor"));
        assert!(s.provider_enabled("anthropic"));
    }

    #[test]
    fn a_missing_value_does_not_reset_the_others() {
        let db = Database::open_in_memory().unwrap();
        // "currency" was written by earlier versions and is ignored now.
        db.set_setting(
            SETTINGS_KEY,
            r#"{"refreshIntervalSecs":600,"disabledProviders":["cursor"],"currency":"USD","overlay":{"compact":false},"retention":{"usageDays":30}}"#,
        )
        .unwrap();
        let s = AppSettings::load(&db);
        assert_eq!(s.refresh_interval_secs, 600);
        assert_eq!(s.disabled_providers, ["cursor"]);
        assert!(!s.overlay.compact && s.overlay.enabled);
        assert_eq!((s.retention.usage_days, s.retention.history_days), (30, 90));
        assert_eq!(s.notifications.cooldown_minutes, 30);
    }
}
