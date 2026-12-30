//! Settings page: the rows of every section and what changing them does. Rows
//! and changes are matched by id, both in this file.

use super::types::*;
use super::views::{self, fact, Pages};
use crate::backend::{Diagnostics, ProviderInfo};
use crate::format as f;
use crate::win;
use aim_core::db::repo::queries::{AlertConfigRow, SyncHistoryRow};
use aim_core::engine::MonitorStatus;
use aim_core::pricing::PriceRow;
use aim_core::settings::{AppSettings, Material, MonitorPreference, OverlayAnchor, OverlayShortcut, TaskbarPosition};
use aim_core::types::{AlertKind, Theme};

pub const SECTIONS: [&str; 7] =
    ["General", "Overlay", "Notifications", "Providers and data", "Database", "Pricing", "About"];
pub const DATABASE: usize = 4;
pub const PRICING: usize = 5;
pub const ABOUT: usize = 6;

const THEMES: [(Theme, &str); 3] =
    [(Theme::System, "Same as Windows"), (Theme::Light, "Light"), (Theme::Dark, "Dark")];
/// Those that need a newer Windows come last.
const MATERIALS: [(Material, &str); 4] = [
    (Material::Opaque, "Opaque"),
    (Material::Acrylic, "Acrylic"),
    (Material::Mica, "Mica"),
    (Material::MicaAlt, "Mica Alt"),
];
const ANCHORS: [(OverlayAnchor, &str); 3] = [
    (OverlayAnchor::BottomRight, "Bottom right, near the clock"),
    (OverlayAnchor::BottomLeft, "Bottom left"),
    (OverlayAnchor::BottomCenter, "Bottom center"),
];
const MONITORS: [(MonitorPreference, &str); 2] =
    [(MonitorPreference::Primary, "Main monitor"), (MonitorPreference::FollowCursor, "Monitor with the pointer")];

const SHORTCUTS: [(OverlayShortcut, &str); 4] = [
    (OverlayShortcut::Off, "None"),
    (OverlayShortcut::CtrlAltU, "Ctrl + Alt + U"),
    (OverlayShortcut::CtrlShiftU, "Ctrl + Shift + U"),
    (OverlayShortcut::AltShiftU, "Alt + Shift + U"),
];

const RING_POSITIONS: [(TaskbarPosition, &str); 2] =
    [(TaskbarPosition::Auto, "Automatic, where there is room"), (TaskbarPosition::NearClock, "Next to the clock")];

/// Data the sections need besides the settings themselves.
#[derive(Default)]
pub struct Extra {
    pub providers: Vec<ProviderInfo>,
    pub autostart: bool,
    pub diagnostics: Option<Diagnostics>,
    pub prices: Vec<PriceRow>,
    pub syncs: Vec<SyncHistoryRow>,
}

#[derive(Debug, Clone)]
pub enum Change {
    On(bool),
    Value(i32),
    Text(String),
    Choice(usize),
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

fn toggle(id: &str, label: &str, description: &str, on: bool) -> SettingRow {
    SettingRow {
        id: id.into(),
        kind: RowKind::Toggle,
        label: label.into(),
        description: description.into(),
        on,
        ..Default::default()
    }
}

fn number(id: &str, label: &str, description: &str, value: i64, range: (i32, i32, i32), suffix: &str) -> SettingRow {
    SettingRow {
        id: id.into(),
        kind: RowKind::Number,
        label: label.into(),
        description: description.into(),
        value: value as i32,
        minimum: range.0,
        maximum: range.1,
        step: range.2,
        suffix: suffix.into(),
        ..Default::default()
    }
}

fn text(id: &str, label: &str, description: &str, value: &str, placeholder: &str) -> SettingRow {
    SettingRow {
        id: id.into(),
        kind: RowKind::Text,
        label: label.into(),
        description: description.into(),
        text: value.into(),
        placeholder: placeholder.into(),
        ..Default::default()
    }
}

fn choice<T: PartialEq>(id: &str, label: &str, options: &[(T, &str)], current: T) -> SettingRow {
    SettingRow {
        id: id.into(),
        kind: RowKind::Choice,
        label: label.into(),
        options: options.iter().map(|o| o.1.into()).collect(),
        index: options.iter().position(|o| o.0 == current).unwrap_or(0),
        ..Default::default()
    }
}

fn card(title: &str, subtitle: &str, rows: Vec<SettingRow>) -> SettingCard {
    SettingCard { title: title.into(), subtitle: subtitle.into(), rows, ..Default::default() }
}

fn buttons(list: &[(&str, &str)]) -> Vec<Item> {
    list.iter().map(|(key, title)| Item { key: (*key).into(), title: (*title).into(), ..Default::default() }).collect()
}

pub fn section(index: usize, s: &AppSettings, status: &MonitorStatus, extra: &Extra, pages: &Pages) -> SettingsView {
    let (left, right) = match index {
        0 => general(s, extra),
        1 => overlay(s, extra),
        2 => notifications(s),
        3 => data_sources(s, extra),
        DATABASE => database(s, extra),
        ABOUT => about(status, extra),
        _ => Default::default(),
    };
    let mut view = SettingsView { left, right, ..Default::default() };
    if index == PRICING {
        view.table_title = "Prices".into();
        view.table_note =
            "US dollars per million tokens, used only for cost estimates. A model without a price shows \"no price\".".into();
        view.table = views::price_table(&extra.prices, pages);
    } else if index == ABOUT {
        view.table_title = "Recent collections".into();
        view.table_note = "Only collections that found something new or failed are listed.".into();
        view.table = views::sync_table(&extra.syncs, pages);
    }
    view
}

type Columns = (Vec<SettingCard>, Vec<SettingCard>);

/// Offers what this version of Windows has.
fn material(current: Material) -> SettingRow {
    let count = MATERIALS.iter().take_while(|m| win::has_material(m.0)).count();
    let description = if win::transparency_is_on() {
        "What is behind the menu and the title bar."
    } else {
        "Opaque for now, because transparency effects are off in Windows."
    };
    SettingRow { description: description.into(), ..choice("material", "Theme style", &MATERIALS[..count], current) }
}

fn general(s: &AppSettings, extra: &Extra) -> Columns {
    let monitoring = card(
        "Monitoring",
        "",
        vec![
            number("refresh", "Check every", "How often your AI tools are read.", s.refresh_interval_secs as i64, (30, 3600, 30), "seconds"),
            number("stale", "Mark a reading as old after", "Old readings stay visible, but are marked.", s.stale_after_secs / 60, (1, 1440, 5), "minutes"),
            toggle("costs", "Show cost estimates", "Calculated from list prices, and always marked as estimates.", s.show_cost_estimates),
        ],
    );
    let window = card(
        "Startup and window",
        "",
        vec![
            toggle("autostart", "Start with Windows", "Starts in the tray when you sign in.", extra.autostart),
            toggle("start-minimized", "Start in the tray", "The dashboard stays closed until you open it.", s.start_minimized),
            toggle("close-to-tray", "Keep running when the window is closed", "Exit from the tray menu.", s.close_to_tray),
            choice("theme", "Theme", &THEMES, s.theme),
            material(s.material),
        ],
    );
    let updates = card(
        "Updates",
        "",
        vec![toggle(
            "updates",
            "Tell me about new versions",
            "Asks GitHub once a day. Nothing about your usage is sent, and nothing is installed by itself.",
            s.check_for_updates,
        )],
    );
    (vec![monitoring, updates], vec![window])
}

fn overlay(s: &AppSettings, extra: &Extra) -> Columns {
    let o = &s.overlay;
    let percent = |v: f64| (v * 100.0).round() as i64;
    let panel = card(
        "Overlay",
        "A small panel above the taskbar.",
        vec![
            toggle("overlay", "Show the overlay", "", o.enabled),
            choice("shortcut", "Keys to show or hide it", &SHORTCUTS, o.shortcut),
            toggle("compact", "Compact", "One line for each limit.", o.compact),
            toggle("topmost", "Keep above other windows", "", o.always_on_top),
            choice("anchor", "Position", &ANCHORS, o.anchor),
            choice("monitor", "Monitor", &MONITORS, o.monitor),
            number("opacity", "Opacity", "", percent(o.opacity), (30, 100, 5), "%"),
            number("scale", "Size", "", percent(o.scale), (75, 300, 25), "%"),
        ],
    );
    let rings = card(
        "Taskbar rings",
        "One ring for each provider, in the free room of the taskbar. They never cover a button.",
        vec![
            toggle("rings", "Show the rings", "", s.taskbar.enabled),
            toggle("ring-names", "Show names", "Left out when the taskbar has no room for them.", s.taskbar.show_names),
            choice("ring-position", "Position", &RING_POSITIONS, s.taskbar.position),
        ],
    );
    let look = vec![
        toggle("resets", "Show reset times", "", o.show_reset_times),
        toggle("bars", "Show bars", "", o.show_progress_bars),
        toggle("most-room", "Show which provider has the most left", "With two or more limits.", o.show_most_room),
    ];
    let shown = extra
        .providers
        .iter()
        .map(|p| {
            let on = !o.hidden_providers.contains(&p.provider_id);
            toggle(&format!("show:{}", p.provider_id), &p.display_name, "", on)
        })
        .collect();
    let content = card("Overlay content", "", look);
    (vec![rings, panel], vec![content, card("Providers", "Shown in the overlay and as rings.", shown)])
}

fn notifications(s: &AppSettings) -> Columns {
    let n = &s.notifications;
    let rows = vec![
        toggle("notify", "Show Windows notifications", "", n.enabled),
        number("cooldown", "Wait before repeating an error", "", n.cooldown_minutes, (1, 1440, 5), "minutes"),
    ];
    let mut main = card("Notifications", "", rows);
    main.note = "Choose which events are announced on the Alerts page.".into();
    let mut how = card("No repeated alerts", "", Vec::new());
    how.note = "A warning is announced once for each limit and period, however often your tools are read. After the limit resets, it can be announced again.".into();
    (vec![main], vec![how])
}

fn data_sources(s: &AppSettings, extra: &Extra) -> Columns {
    let rows = extra
        .providers
        .iter()
        .map(|p| {
            toggle(&format!("provider:{}", p.provider_id), &p.display_name, &p.description, s.provider_enabled(&p.provider_id))
        })
        .collect();
    let folder = |id: &str, label: &str, value: &Option<String>| {
        text(id, label, "", value.as_deref().unwrap_or_default(), "Found automatically")
    };
    let folders = vec![
        folder("claude-dir", "Claude Code folder", &s.claude_dir_override),
        folder("codex-dir", "Codex folder", &s.codex_dir_override),
        folder("opencode-dir", "OpenCode data folder", &s.opencode_dir_override),
    ];
    let mut ask = card(
        "For your AI tools",
        "They can ask TokenPulse how much of each limit is left, and plan their work.",
        Vec::new(),
    );
    ask.buttons = buttons(&[("copy-mcp-claude", "Copy for Claude Code"), ("copy-mcp-json", "Copy for other tools")]);
    ask.note = "Claude Code: paste the command into a terminal. Other tools: paste the text into their MCP settings. They can read your limits, token counts and project names, and change nothing.".into();
    (
        vec![card("Integrations", "Turning one off stops reading it. Its history is kept.", rows)],
        vec![card("Folders", "Only read, never changed.", folders), ask],
    )
}

fn database(s: &AppSettings, extra: &Extra) -> Columns {
    let mut main = card("Database", "Everything stays on this computer. Nothing is uploaded.", Vec::new());
    if let Some(d) = &extra.diagnostics {
        main.facts = vec![
            fact("File", d.database_path.as_str()),
            fact("Size", f::bytes(d.database_size_bytes)),
            fact("Check", if d.integrity_check == "ok" { "No errors found" } else { d.integrity_check.as_str() }),
        ];
    }
    main.buttons = buttons(&[("backup", "Back up now"), ("restore", "Restore a backup"), ("open-folder", "Open folder")]);
    let mut export = card("Export", "", Vec::new());
    export.buttons = buttons(&[("export-json", "Export JSON"), ("export-csv", "Export CSV")]);

    let days = |id: &str, label: &str, value: i64| number(id, label, "", value, (0, 3650, 30), "days");
    let mut keep = card(
        "Keep history",
        "Older data is deleted once a day. 0 keeps it forever.",
        vec![
            days("keep-usage", "Usage", s.retention.usage_days),
            days("keep-quota", "Limit readings", s.retention.quota_days),
            days("keep-history", "Collections and notifications", s.retention.history_days),
        ],
    );
    keep.note = "Uninstalling the app does not delete the database.".into();
    (vec![main, export], vec![keep])
}

fn about(status: &MonitorStatus, extra: &Extra) -> Columns {
    let mut app = card("This installation", "", Vec::new());
    app.buttons = buttons(&[("open-log", "Open log file")]);
    let Some(d) = &extra.diagnostics else { return (vec![app], Vec::new()) };
    app.facts = vec![
        fact("Version", d.app_version.as_str()),
        fact("Database version", d.schema_version.to_string()),
        fact("Key storage", d.secret_store.as_str()),
        fact("Data folder", d.app_data_dir.as_str()),
        fact("Log file", d.log_path.as_deref().unwrap_or(f::DASH)),
        fact("Last collection", f::local_date_time(status.last_run_at.as_deref())),
        fact("Duration", status.last_run_duration_ms.map(|ms| format!("{ms} ms")).unwrap_or(f::DASH.into())),
        fact("Last error", status.last_error.as_deref().unwrap_or("None")),
    ];
    let mut folders = card("Folders looked for", "", Vec::new());
    folders.facts = d
        .probes
        .iter()
        .map(|p| Fact {
            label: p.label.as_str().into(),
            value: if p.exists { p.path.as_str().into() } else { format!("Not found: {}", p.path) },
            tone: Tone::Neutral,
        })
        .collect();
    let mut stored = card("Stored records", "", Vec::new());
    stored.facts = d.table_counts.iter().map(|t| fact(&t.table, f::number(t.count))).collect();
    (vec![app, folders], vec![stored])
}

/// Rows of the Alerts page: (limit warnings, other events).
pub fn alert_rows(rules: &[AlertConfigRow]) -> (Vec<SettingRow>, Vec<SettingRow>) {
    let id = |r: &AlertConfigRow| format!("alert:{}", r.id);
    let mut thresholds: Vec<&AlertConfigRow> =
        rules.iter().filter(|r| r.kind == AlertKind::Threshold.as_str()).collect();
    thresholds.sort_by(|a, b| a.threshold.unwrap_or(0.0).total_cmp(&b.threshold.unwrap_or(0.0)));
    let warnings = thresholds
        .into_iter()
        .map(|r| SettingRow {
            removable: true,
            ..toggle(&id(r), &format!("{} used", f::percent(r.threshold)), "", r.enabled)
        })
        .collect();
    let events = rules
        .iter()
        .filter_map(|r| {
            let (label, description) = match AlertKind::parse(&r.kind) {
                AlertKind::Threshold => return None,
                AlertKind::RunsOut => ("A limit may run out before it resets", "Estimated from your recent pace."),
                AlertKind::UnusualUse => ("Far more tokens than usual", "Compared with your last two weeks."),
                AlertKind::WeeklySummary => ("Summary of last week", "On Monday morning."),
                AlertKind::QuotaReset => ("A limit resets", "You can use the full amount again."),
                AlertKind::ProviderDisconnected => ("A tool cannot be read any more", ""),
                AlertKind::CollectionFailure => ("Reading a tool fails", ""),
                AlertKind::StaleData => ("A reading gets old", "The provider has not reported for a while."),
            };
            Some(toggle(&id(r), label, description, r.enabled))
        })
        .collect();
    (warnings, events)
}

/// Fields a provider can be configured with, as "config:<key>" rows.
pub fn provider_fields(info: &ProviderInfo) -> Vec<SettingRow> {
    const AUTO: &str = "Found automatically";
    let fields: &[(&str, &str, &str, &str)] = match info.provider_id.as_str() {
        "anthropic" => &[("claudeDir", "Claude Code folder", "Leave empty unless you moved it.", AUTO)],
        "openai-codex" => &[("codexDir", "Codex folder", "Leave empty unless you moved it.", AUTO)],
        "opencode" => &[("opencodeDir", "OpenCode data folder", "Leave empty unless you moved it.", AUTO)],
        "github-copilot" => &[
            ("username", "GitHub user name", "For a plan billed to you.", "octocat"),
            ("organization", "Organization", "For a plan billed to an organization.", ""),
            ("includedPremiumRequests", "Included requests per month", "GitHub does not report this. It is needed for a percentage.", "300"),
            ("includedCreditsUsd", "Included credits per month (USD)", "Used instead of the number of requests.", "10"),
        ],
        "windsurf" => &[("usageUrl", "Usage address", "Only if your organization gave you one.", "")],
        "custom-openai" => &[("baseUrl", "Address", "Of any OpenAI-compatible service.", "https://api.example.com/v1")],
        _ => &[],
    };
    fields
        .iter()
        .map(|(key, label, help, placeholder)| {
            let value = info.config.get(*key).map(String::as_str).unwrap_or_default();
            text(&format!("config:{key}"), label, help, value, placeholder)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Changes
// ---------------------------------------------------------------------------

fn set_listed(list: &mut Vec<String>, id: &str, listed: bool) {
    list.retain(|p| p != id);
    if listed {
        list.push(id.to_string());
    }
}

/// Applies one change. Returns false when the id is not a stored setting.
pub fn apply(s: &mut AppSettings, id: &str, change: &Change) -> bool {
    use Change::{Choice, On, Text, Value};
    let folder = |t: &String| Some(t.trim().to_string()).filter(|t| !t.is_empty());
    match (id, change) {
        ("refresh", Value(v)) => s.refresh_interval_secs = (*v).max(0) as u64,
        ("stale", Value(v)) => s.stale_after_secs = *v as i64 * 60,
        ("costs", On(on)) => s.show_cost_estimates = *on,
        ("updates", On(on)) => s.check_for_updates = *on,
        ("start-minimized", On(on)) => s.start_minimized = *on,
        ("close-to-tray", On(on)) => s.close_to_tray = *on,
        ("theme", Choice(i)) => s.theme = THEMES[*i].0,
        ("material", Choice(i)) => s.material = MATERIALS[*i].0,
        ("overlay", On(on)) => s.overlay.enabled = *on,
        ("shortcut", Choice(i)) => s.overlay.shortcut = SHORTCUTS[*i].0,
        ("compact", On(on)) => s.overlay.compact = *on,
        ("topmost", On(on)) => s.overlay.always_on_top = *on,
        ("anchor", Choice(i)) => s.overlay.anchor = ANCHORS[*i].0,
        ("monitor", Choice(i)) => s.overlay.monitor = MONITORS[*i].0,
        ("opacity", Value(v)) => s.overlay.opacity = *v as f64 / 100.0,
        ("scale", Value(v)) => s.overlay.scale = *v as f64 / 100.0,
        ("resets", On(on)) => s.overlay.show_reset_times = *on,
        ("bars", On(on)) => s.overlay.show_progress_bars = *on,
        ("most-room", On(on)) => s.overlay.show_most_room = *on,
        ("rings", On(on)) => s.taskbar.enabled = *on,
        ("ring-names", On(on)) => s.taskbar.show_names = *on,
        ("ring-position", Choice(i)) => s.taskbar.position = RING_POSITIONS[*i].0,
        ("notify", On(on)) => s.notifications.enabled = *on,
        ("cooldown", Value(v)) => s.notifications.cooldown_minutes = *v as i64,
        ("claude-dir", Text(t)) => s.claude_dir_override = folder(t),
        ("codex-dir", Text(t)) => s.codex_dir_override = folder(t),
        ("opencode-dir", Text(t)) => s.opencode_dir_override = folder(t),
        ("keep-usage", Value(v)) => s.retention.usage_days = *v as i64,
        ("keep-quota", Value(v)) => s.retention.quota_days = *v as i64,
        ("keep-history", Value(v)) => s.retention.history_days = *v as i64,
        (id, On(on)) => match id.split_once(':') {
            Some(("show", provider)) => set_listed(&mut s.overlay.hidden_providers, provider, !on),
            Some(("provider", provider)) => set_listed(&mut s.disabled_providers, provider, !on),
            _ => return false,
        },
        _ => return false,
    }
    s.sanitize();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Changing any row to a new value must be understood by `apply`, except
    /// "autostart", which lives in the Windows registry.
    #[test]
    fn every_row_can_be_changed() {
        let defaults = AppSettings::default();
        let extra = Extra { providers: vec![provider("cursor")], ..Default::default() };
        let status = MonitorStatus {
            running: true,
            collecting: false,
            last_run_at: None,
            last_run_duration_ms: None,
            last_error: None,
            refresh_interval_secs: 120,
            next_run_at: None,
            providers_active: 0,
            providers_total: 0,
            schema_version: 4,
            database_path: None,
            collecting_providers: Vec::new(),
        };
        let mut seen = 0;
        for index in 0..=ABOUT {
            let view = section(index, &defaults, &status, &extra, &Pages::new());
            for row in view.left.iter().chain(view.right.iter()).flat_map(|c| &c.rows) {
                let change = match row.kind {
                    RowKind::Toggle => Change::On(!row.on),
                    RowKind::Number if row.value == row.minimum => Change::Value(row.maximum),
                    RowKind::Number => Change::Value(row.minimum),
                    RowKind::Text => Change::Text("C:\\data".into()),
                    RowKind::Choice => Change::Choice(row.options.len() - 1),
                };
                let mut changed = defaults.clone();
                let applied = apply(&mut changed, &row.id, &change);
                assert_eq!(applied, row.id != "autostart", "{}", row.id);
                if applied {
                    let json = |s: &AppSettings| serde_json::to_string(s).unwrap();
                    assert_ne!(json(&changed), json(&defaults), "{} changed nothing", row.id);
                }
                seen += 1;
            }
        }
        assert!(seen > 20, "only {seen} rows");
    }

    #[test]
    fn providers_can_be_switched_off_and_on() {
        let mut s = AppSettings::default();
        assert!(apply(&mut s, "provider:cursor", &Change::On(false)));
        assert!(!s.provider_enabled("cursor"));
        assert!(apply(&mut s, "provider:cursor", &Change::On(true)));
        assert!(s.provider_enabled("cursor"));
        assert!(!apply(&mut s, "alert:threshold-50", &Change::On(true)));
    }

    fn provider(id: &str) -> ProviderInfo {
        ProviderInfo {
            provider_id: id.into(),
            display_name: id.into(),
            enabled: true,
            detected: true,
            state: aim_core::types::IntegrationState::Active,
            plan: None,
            account_label: None,
            sources: Vec::new(),
            message: None,
            last_success_at: None,
            last_attempt_at: None,
            last_error: None,
            capabilities: Default::default(),
            description: String::new(),
            requires_secret: false,
            has_secret: false,
            config: Default::default(),
            docs_url: None,
        }
    }
}
