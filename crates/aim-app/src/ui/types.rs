//! Data the pages show. Every text is ready to show; the interface only lays
//! it out.

use crate::charts::Step;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Neutral,
    Ok,
    Warn,
    Danger,
    Info,
}

/// Colors that tell the parts of a chart apart. The theme decides their shade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hue {
    #[default]
    Blue,
    Green,
    Amber,
    Violet,
    Sky,
    Pink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Dashboard,
    Providers,
    Provider,
    Opencode,
    Models,
    Analytics,
    Sessions,
    Alerts,
    Settings,
}

#[derive(Debug, Clone, Default)]
pub struct Fact {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Default)]
pub struct Tile {
    pub label: String,
    pub value: String,
    pub hint: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub key: String,
    pub title: String,
    pub sub: String,
    pub value: String,
    pub value_sub: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuotaRow {
    pub label: String,
    pub model: String,
    /// 0 to 100, or -1 when there is no current reading.
    pub used: f32,
    pub tone: Tone,
    pub tightest: bool,
    pub stale: bool,
    /// "39% used" / "Reset, no new reading" / "Not available"
    pub main: String,
    /// "61% left"
    pub left: String,
    /// "resets in 3h 12m"
    pub resets_in: String,
    pub source: String,
    pub source_tone: Tone,
    pub resets: String,
    /// "may run out in ~1h 20m", empty when that is not expected.
    pub run_out: String,
    /// The estimate in one sentence.
    pub forecast: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuotaBlock {
    pub id: String,
    pub title: String,
    pub account: String,
    pub free: String,
    pub note: String,
    pub highlighted: bool,
    pub rows: Vec<QuotaRow>,
}

/// One provider on the taskbar.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ring {
    pub id: String,
    pub name: String,
    /// Percent used, or a dash when there is no current limit.
    pub value: String,
    /// "69% left" or "1.2M today"
    pub sub: String,
    /// Used part of the ring, from 0 to 1. 0 also when there is no limit.
    pub used: f32,
    pub tone: Tone,
    pub stale: bool,
    /// Everything in one sentence, for screen readers.
    pub label: String,
}

#[derive(Debug, Clone, Default)]
pub struct Series {
    pub name: String,
    pub hue: Hue,
    pub line: Vec<Step>,
    pub area: Vec<Step>,
}

#[derive(Debug, Clone, Default)]
pub struct Tick {
    pub at: f32,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct HoverLine {
    pub name: String,
    pub value: String,
    pub hue: Hue,
}

#[derive(Debug, Clone, Default)]
pub struct HoverPoint {
    pub title: String,
    pub lines: Vec<HoverLine>,
}

#[derive(Debug, Clone, Default)]
pub struct Chart {
    /// Every point has a slot of its own, instead of a place on a line.
    pub bars: bool,
    pub series: Vec<Series>,
    pub x: Vec<Tick>,
    pub y: Vec<Tick>,
    pub points: Vec<HoverPoint>,
}

#[derive(Debug, Clone, Default)]
pub struct Bar {
    pub name: String,
    pub value: String,
    pub share: f32,
    pub hue: Hue,
}

#[derive(Debug, Clone, Default)]
pub struct Column {
    pub title: String,
    pub right: bool,
    pub share: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Tag {
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub text: String,
    pub sub: String,
    pub tags: Vec<Tag>,
    pub muted: bool,
    /// Text of a button in the cell, if there is one.
    pub action: String,
}

#[derive(Debug, Clone, Default)]
pub struct Row {
    pub key: String,
    pub selected: bool,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    pub id: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub row_height: f32,
    pub clickable: bool,
    /// "1-20 of 340", empty when everything fits on one page.
    pub range: String,
    pub has_previous: bool,
    pub has_next: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowKind {
    #[default]
    Toggle,
    Number,
    Text,
    Choice,
}

#[derive(Debug, Clone, Default)]
pub struct SettingRow {
    pub id: String,
    pub kind: RowKind,
    pub label: String,
    pub description: String,
    pub on: bool,
    pub value: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub step: i32,
    pub suffix: String,
    pub text: String,
    pub placeholder: String,
    pub options: Vec<String>,
    pub index: usize,
    /// Shows a Remove button next to the switch.
    pub removable: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SettingCard {
    pub title: String,
    pub subtitle: String,
    pub facts: Vec<Fact>,
    pub rows: Vec<SettingRow>,
    /// key = action id, title = button text
    pub buttons: Vec<Item>,
    pub note: String,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderCard {
    pub id: String,
    pub name: String,
    pub state: Tag,
    pub plan: String,
    pub description: String,
    pub enabled: bool,
    pub abilities: Vec<Fact>,
    pub message: String,
    pub error: String,
    pub activity: String,
}

// ---------------------------------------------------------------- pages

#[derive(Debug, Clone, Default)]
pub struct DashboardView {
    pub updated: String,
    pub reported: Tag,
    /// The provider with the most left, if there is a choice.
    pub advice: String,
    pub blocks: Vec<QuotaBlock>,
    pub tiles: Vec<Tile>,
    pub usage: Chart,
    pub show_costs: bool,
    pub costs: Chart,
    pub models: Vec<Item>,
    pub providers: Vec<Item>,
    pub attention: String,
    pub health: Vec<ProviderCard>,
    /// How many tools are not in the list.
    pub others: String,
    pub disclaimer: String,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderView {
    pub name: String,
    pub description: String,
    pub banner: Tag,
    pub has_quota: bool,
    pub quota: QuotaBlock,
    pub local: Vec<Item>,
    pub facts: Vec<Fact>,
    pub sources: String,
    pub usage: Chart,
    pub history: Chart,
    pub models: Vec<Item>,
    pub fields: Vec<SettingRow>,
    pub needs_secret: bool,
    pub has_secret: bool,
    pub docs_url: String,
    pub is_claude: bool,
    pub snippet: String,
}

#[derive(Debug, Clone, Default)]
pub struct OpenCodeView {
    pub tiles: Vec<Tile>,
    pub blocks: Vec<QuotaBlock>,
    pub quota_note: String,
    pub has_usage: bool,
    pub shared_note: String,
    pub totals: Vec<Tile>,
    pub usage: Chart,
    pub providers: Table,
    pub models: Table,
    pub switches: Vec<Item>,
    pub sessions: Table,
}

#[derive(Debug, Clone, Default)]
pub struct ModelsView {
    pub tiles: Vec<Tile>,
    pub table: Table,
    pub bars: Vec<Bar>,
    /// The model chosen in the table, shown beside it.
    pub has_detail: bool,
    pub detail_title: String,
    pub detail_sub: String,
    pub detail_facts: Vec<Fact>,
}

#[derive(Debug, Clone, Default)]
pub struct AnalyticsView {
    pub tiles: Vec<Tile>,
    pub per: String,
    pub usage: Chart,
    pub show_costs: bool,
    pub costs: Chart,
    pub providers: Vec<Bar>,
    pub models: Vec<Bar>,
    pub projects: Table,
    pub table: Table,
}

#[derive(Debug, Clone, Default)]
pub struct SessionsView {
    pub tiles: Vec<Tile>,
    pub table: Table,
    pub has_detail: bool,
    pub detail_id: String,
    pub detail_facts: Vec<Fact>,
    pub detail_models: Vec<Item>,
}

#[derive(Debug, Clone, Default)]
pub struct AlertsView {
    pub thresholds: Vec<SettingRow>,
    pub events: Vec<SettingRow>,
    pub history: Table,
}

#[derive(Debug, Clone, Default)]
pub struct SettingsView {
    pub left: Vec<SettingCard>,
    pub right: Vec<SettingCard>,
    pub table_title: String,
    pub table_note: String,
    pub table: Table,
}
