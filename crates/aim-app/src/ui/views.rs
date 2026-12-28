//! Turns aim-core data into the ready-to-show structures of the interface.

use super::gen::*;
use crate::backend::{AnalyticsResponse, ProviderDetail, ProviderInfo};
use crate::charts::{self, Plot};
use crate::format as f;
use aim_core::db::repo::queries::{
    ModelUsageRow, NotificationRow, ProviderUsageRow, SessionRow, SyncHistoryRow, TimeSeriesPoint, UsageTotals,
};
use aim_core::engine::MonitorStatus;
use aim_core::pricing::PriceRow;
use aim_core::quota::{EvaluatedQuota, Forecast, ProviderQuotaBlock, QuotaOverview};
use aim_core::types::{Availability, IntegrationState, QuotaRecord, WindowType};
use aim_core::usage::{DashboardSummary, ModelDirectoryEntry, OpenCodeOverview, SessionDetail};
use aim_core::util_time::parse_ts;
use chrono::{DateTime, Utc};
use slint::{Color, ModelRc, SharedString, VecModel};
use std::collections::{BTreeMap, HashMap};

const BLUE: Color = Color::from_rgb_u8(0x3b, 0x63, 0xf6);
const GREEN: Color = Color::from_rgb_u8(0x14, 0xb8, 0x8a);
const AMBER: Color = Color::from_rgb_u8(0xf2, 0xa3, 0x3c);
const PALETTE: [Color; 6] = [
    BLUE,
    GREEN,
    AMBER,
    Color::from_rgb_u8(0x8b, 0x5c, 0xf6),
    Color::from_rgb_u8(0x0e, 0xa5, 0xe9),
    Color::from_rgb_u8(0xec, 0x5f, 0x8f),
];

const ROWS_PER_PAGE: usize = 20;
/// Row heights in logical pixels, with and without a second line.
const TALL: f32 = 44.0;
const LOW: f32 = 34.0;

/// What every view needs besides its own data.
#[derive(Clone, Copy)]
pub struct Context {
    pub now: DateTime<Utc>,
    /// Show API-equivalent estimates next to reported costs.
    pub estimates: bool,
}

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn collect<S, T: Clone + 'static>(items: &[S], map: impl Fn(&S) -> T) -> ModelRc<T> {
    model(items.iter().map(map).collect())
}

pub fn tag(text: impl Into<SharedString>, tone: Tone) -> Tag {
    Tag { text: text.into(), tone }
}

pub fn fact(label: &str, value: impl Into<SharedString>) -> Fact {
    Fact { label: label.into(), value: value.into(), tone: Tone::Neutral }
}

fn tile(label: &str, value: impl Into<SharedString>, hint: impl Into<SharedString>) -> Tile {
    Tile { label: label.to_uppercase().into(), value: value.into(), hint: hint.into(), ..Default::default() }
}

fn with_icon(mut tile: Tile, icon: &str) -> Tile {
    tile.icon = icon.into();
    tile
}

fn or_dash(text: Option<&str>) -> &str {
    text.unwrap_or(f::DASH)
}

/// Shares of a whole for the table columns: (title, right aligned, weight).
fn columns(spec: &[(&str, bool, f32)]) -> ModelRc<Column> {
    let total: f32 = spec.iter().map(|c| c.2).sum();
    collect(spec, |(title, right, weight)| Column {
        title: title.to_uppercase().into(),
        right: *right,
        share: weight / total,
    })
}

fn text(value: impl Into<SharedString>) -> Cell {
    Cell { text: value.into(), ..Default::default() }
}

fn muted(value: impl Into<SharedString>) -> Cell {
    Cell { text: value.into(), muted: true, ..Default::default() }
}

fn titled(title: &str, sub: &str) -> Cell {
    Cell { text: title.into(), sub: sub.into(), ..Default::default() }
}

fn tagged(tags: Vec<Tag>) -> Cell {
    Cell { tags: model(tags), ..Default::default() }
}

/// The first two names, and how many more there are.
fn name_tags(names: &[String], tone: Tone) -> Cell {
    if names.is_empty() {
        return muted(f::DASH);
    }
    let mut tags: Vec<Tag> = names.iter().take(2).map(|n| tag(n.as_str(), tone)).collect();
    if names.len() > 2 {
        tags.push(tag(format!("+{}", names.len() - 2), Tone::Neutral));
    }
    tagged(tags)
}

fn row(key: impl Into<SharedString>, cells: Vec<Cell>) -> Row {
    Row { key: key.into(), selected: false, cells: model(cells) }
}

/// One page of a table. `page` is moved back when the list became shorter.
fn table<S>(
    id: &str,
    spec: &[(&str, bool, f32)],
    items: &[S],
    page: usize,
    height: f32,
    map: impl Fn(&S) -> Row,
) -> Table {
    let page = page.min(items.len().saturating_sub(1) / ROWS_PER_PAGE);
    let start = page * ROWS_PER_PAGE;
    let end = (start + ROWS_PER_PAGE).min(items.len());
    let range = if items.len() > ROWS_PER_PAGE {
        format!("{}-{} of {}", start + 1, end, f::number(items.len() as i64))
    } else {
        String::new()
    };
    Table {
        id: id.into(),
        columns: columns(spec),
        rows: collect(&items[start..end], map),
        row_height: height,
        clickable: false,
        range: range.into(),
        has_previous: page > 0,
        has_next: end < items.len(),
    }
}

fn totals_cost(t: &UsageTotals, ctx: Context) -> f::CostText {
    f::cost(t.reported_cost_usd, t.estimated_cost_usd, t.requests, t.unpriced_requests, ctx.estimates)
}

fn model_cost(m: &ModelUsageRow, ctx: Context) -> f::CostText {
    f::cost(m.reported_cost_usd, m.estimated_cost_usd, m.requests, m.unpriced_requests, ctx.estimates)
}

fn provider_cost(p: &ProviderUsageRow, ctx: Context) -> f::CostText {
    f::cost(p.reported_cost_usd, p.estimated_cost_usd, p.requests, p.unpriced_requests, ctx.estimates)
}

pub fn state_tag(state: IntegrationState) -> Tag {
    let tone = match state {
        IntegrationState::Active => Tone::Ok,
        IntegrationState::Error => Tone::Danger,
        IntegrationState::Blocked | IntegrationState::NeedsConfiguration => Tone::Warn,
        _ => Tone::Neutral,
    };
    tag(f::state_label(state), tone)
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// True when the window has a current number. After a reset the old percentage
/// is out of date, so it is not shown as if it were current.
fn is_known(q: &QuotaRecord) -> bool {
    q.used_percent.is_some() && !matches!(q.availability, Availability::Reset | Availability::Unavailable)
}

/// The estimate in a few words, when the limit runs out, and in one sentence.
fn forecast_text(q: &EvaluatedQuota, now: DateTime<Utc>) -> (String, String) {
    let runs_out = match &q.forecast {
        Some(Forecast::RunsOut { at }) => at.as_str(),
        Some(Forecast::LastsUntilReset) => {
            return (String::new(), "Estimate: at your recent pace this lasts until the reset.".into());
        }
        None => return Default::default(),
    };
    let (Some(at), Some(reset)) = (parse_ts(runs_out), q.record.resets_at.as_deref().and_then(parse_ts)) else {
        return Default::default();
    };
    let time = match q.record.window_type {
        WindowType::FiveHour | WindowType::Session => f::local_time(Some(runs_out)),
        _ => f::local_weekday_time(Some(runs_out)),
    };
    let left = f::rough_countdown((at - now).num_seconds());
    let early = f::rough_countdown((reset - at).num_seconds());
    (
        format!("may run out in {left}"),
        format!("Estimate: at your recent pace this runs out around {time}, {early} before the reset."),
    )
}

fn quota_row(q: &EvaluatedQuota, now: DateTime<Utc>) -> QuotaRow {
    let r = &q.record;
    let known = is_known(r);
    let reset = r.availability == Availability::Reset;
    let used = r.used_percent.unwrap_or(0.0);
    let resets_at = r.resets_at.as_deref();
    let countdown = f::countdown_to(resets_at, now);
    let (run_out, forecast) = if known { forecast_text(q, now) } else { Default::default() };

    let resets = if reset {
        "Waiting for a new reading".to_string()
    } else if resets_at.is_some() {
        match r.window_type {
            WindowType::Weekly | WindowType::Monthly => {
                format!("Resets {} ({countdown})", f::local_weekday_time(resets_at))
            }
            _ => format!("Resets at {} ({countdown})", f::local_time(resets_at)),
        }
    } else if known {
        "Reset time not reported".into()
    } else {
        String::new()
    };
    let mut source = f::source_label(r.source).to_string();
    if r.availability != Availability::Available {
        source = format!("{source} · {}", f::availability_label(r.availability));
    }
    if r.window_minutes.is_some() {
        source = format!("{source} · {}", f::window_label(r.window_type));
    }
    QuotaRow {
        label: r.label.as_str().into(),
        model: r.model_id.as_deref().unwrap_or_default().into(),
        used: if known { used as f32 } else { -1.0 },
        tone: match used {
            _ if !known => Tone::Neutral,
            u if u >= 90.0 => Tone::Danger,
            u if u >= 75.0 => Tone::Warn,
            _ => Tone::Ok,
        },
        tightest: q.most_restrictive,
        stale: r.availability == Availability::Stale,
        main: if reset {
            "Reset, no new reading".into()
        } else if known {
            format!("{} used", f::percent(Some(used))).into()
        } else {
            "Not available".into()
        },
        left: format!("{} left", f::percent(r.remaining_percent.or(Some(100.0 - used)))).into(),
        resets_in: if known && resets_at.is_some() { format!("resets in {countdown}").into() } else { "".into() },
        source: source.into(),
        source_tone: match r.availability {
            Availability::Available => Tone::Ok,
            Availability::Stale => Tone::Warn,
            _ => Tone::Neutral,
        },
        resets: resets.into(),
        run_out: run_out.into(),
        forecast: forecast.into(),
        detail: f::localize(r.detail.as_deref().unwrap_or_default()).into(),
    }
}

fn quota_block(b: &ProviderQuotaBlock, highlighted: bool, now: DateTime<Utc>) -> QuotaBlock {
    let title = match &b.plan {
        Some(plan) => format!("{} {plan}", b.provider_name),
        None => b.provider_name.clone(),
    };
    let current = b.quotas.iter().any(|q| is_known(&q.record));
    QuotaBlock {
        id: b.provider_id.as_str().into(),
        title: title.to_uppercase().into(),
        account: b.account_label.as_deref().unwrap_or_default().into(),
        free: match b.tightest_remaining_percent {
            Some(left) if current => format!("{} left", f::percent(Some(left))).into(),
            _ => "".into(),
        },
        note: b.availability_note.as_deref().unwrap_or_default().into(),
        highlighted,
        rows: collect(&b.quotas, |q| quota_row(q, now)),
    }
}

/// Blocks of the overlay and a message shown above them. The compact overlay
/// leaves out providers without a number, as long as at least one has one.
pub fn overlay_blocks(
    overview: &QuotaOverview,
    hidden: &[String],
    compact: bool,
    advice: bool,
    now: DateTime<Utc>,
) -> (ModelRc<QuotaBlock>, String) {
    let shown: Vec<&ProviderQuotaBlock> =
        overview.providers.iter().filter(|p| !hidden.contains(&p.provider_id)).collect();
    if shown.is_empty() {
        return (model(Vec::new()), "No limits to show. Choose the providers in Settings, Overlay.".into());
    }
    let has_number = |b: &&ProviderQuotaBlock| b.quotas.iter().any(|q| is_known(&q.record));
    let (shown, message) = if !compact {
        (shown, "")
    } else if shown.iter().any(has_number) {
        (shown.into_iter().filter(has_number).collect(), "")
    } else {
        (shown.into_iter().take(1).collect(), "No current limits available")
    };
    let message = match most_room(&shown).filter(|_| advice && message.is_empty()) {
        Some((name, left)) => format!("Most room now: {name}, {} left", f::percent(Some(left))),
        None => message.into(),
    };
    let tightest = overview.most_restrictive_provider.as_deref();
    let blocks = shown.iter().map(|b| quota_block(b, tightest == Some(&b.provider_id), now)).collect();
    (model(blocks), message)
}

/// The provider to use next: the one with the most left in its fullest limit.
/// Nothing if there is no choice.
fn most_room<'a>(blocks: &[&'a ProviderQuotaBlock]) -> Option<(&'a str, f64)> {
    let known = |b: &&'a ProviderQuotaBlock| Some((b.provider_name.as_str(), b.tightest_remaining_percent?));
    let rooms: Vec<(&str, f64)> = blocks.iter().filter_map(known).collect();
    let best = rooms.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1))?;
    (rooms.len() > 1 && best.1 >= 1.0).then_some(best)
}

/// One ring for each provider, in an order that does not change with the usage.
pub fn rings(
    overview: &QuotaOverview,
    hidden: &[String],
    tokens_today: &HashMap<String, i64>,
    now: DateTime<Utc>,
) -> Vec<Ring> {
    let mut shown: Vec<&ProviderQuotaBlock> =
        overview.providers.iter().filter(|p| !hidden.contains(&p.provider_id)).collect();
    shown.sort_by(|a, b| a.provider_name.cmp(&b.provider_name));
    shown.iter().map(|b| ring(b, tokens_today.get(&b.provider_id).copied().unwrap_or(0), now)).collect()
}

/// The fullest limit of a provider. Without a current limit the ring stays
/// empty and the tokens used today are shown instead of a percentage.
fn ring(b: &ProviderQuotaBlock, tokens_today: i64, now: DateTime<Utc>) -> Ring {
    let used = |q: &EvaluatedQuota| q.record.used_percent.unwrap_or(0.0);
    let fullest = b.quotas.iter().filter(|q| is_known(&q.record)).max_by(|x, y| used(x).total_cmp(&used(y)));
    let mut ring =
        Ring { id: b.provider_id.as_str().into(), name: b.provider_name.as_str().into(), ..Default::default() };
    let Some(quota) = fullest else {
        let tokens = f::tokens(tokens_today);
        ring.value = f::DASH.into();
        ring.sub = format!("{tokens} today").into();
        ring.label = format!("{}: no current limit, {tokens} tokens today", b.provider_name).into();
        return ring;
    };
    let row = quota_row(quota, now);
    // "100%" is too wide for the ring.
    let percent = f::percent(Some(used(quota)));
    ring.value = percent.strip_suffix('%').filter(|n| n.len() > 2).unwrap_or(&percent).into();
    ring.sub = match quota.record.resets_at.as_deref() {
        at @ Some(_) if used(quota) >= 100.0 => format!("back in {}", f::countdown_to(at, now)).into(),
        _ => row.left.clone(),
    };
    ring.arc = charts::ring(used(quota) / 100.0).into();
    ring.tone = row.tone;
    ring.stale = row.stale;
    let mut label = format!("{}: {}, {}, {}", b.provider_name, row.main, row.left, row.label);
    if !row.resets_in.is_empty() {
        label = format!("{label}, {}", row.resets_in);
    }
    if !row.run_out.is_empty() {
        label = format!("{label}, {}", row.run_out);
    }
    ring.label = label.into();
    ring
}

/// Every limit of a provider in a few words, for the info box of its ring.
pub fn hint(b: &ProviderQuotaBlock, tokens_today: Option<i64>, pace: Option<i64>, now: DateTime<Utc>) -> Vec<Fact> {
    let mut lines: Vec<Fact> = b
        .quotas
        .iter()
        .flat_map(|q| {
            let row = quota_row(q, now);
            let value = match (row.used >= 0.0, row.resets_in.is_empty()) {
                (false, _) => row.main.to_string(),
                (true, true) => row.left.to_string(),
                (true, false) => format!("{}, {}", row.left, row.resets_in),
            };
            let tone = if matches!(row.tone, Tone::Warn | Tone::Danger) { row.tone } else { Tone::Neutral };
            let run_out = (!row.run_out.is_empty())
                .then(|| Fact { tone: Tone::Warn, ..fact("At this pace", row.run_out.clone()) });
            [Some(Fact { tone, ..fact(&row.label, value) }), run_out].into_iter().flatten()
        })
        .collect();
    if let Some(tokens) = tokens_today {
        lines.push(fact("Used today", format!("{} tokens", f::tokens(tokens))));
    }
    if let Some(tokens) = pace {
        lines.push(fact("Right now", format!("{} tokens per minute", f::tokens(tokens))));
    }
    lines
}

/// One line for the tray icon, e.g. "Claude Code: 61% left (5-hour limit)".
pub fn tray_summary(overview: &QuotaOverview) -> String {
    let name = overview.providers.iter().find(|p| Some(&p.provider_id) == overview.most_restrictive_provider.as_ref());
    match (name, overview.most_restrictive_remaining_percent) {
        (Some(p), Some(left)) => format!(
            "{}: {} left ({})",
            p.provider_name,
            f::percent(Some(left)),
            overview.most_restrictive_label.as_deref().unwrap_or("limit")
        ),
        _ => aim_core::APP_NAME.into(),
    }
}

// ---------------------------------------------------------------------------
// Charts
// ---------------------------------------------------------------------------

struct Layer {
    name: String,
    color: Color,
    values: Vec<f64>,
}

fn layer(name: &str, color: Color, values: Vec<f64>) -> Layer {
    Layer { name: name.into(), color, values }
}

fn chart(plot: Plot, layers: &[Layer], labels: &[String], wanted: usize, show: impl Fn(f64) -> String) -> Chart {
    let series = layers
        .iter()
        .zip(&plot.shapes)
        .map(|(l, shape)| Series {
            name: l.name.as_str().into(),
            color: l.color,
            line: shape.line.as_str().into(),
            area: shape.area.as_str().into(),
        })
        .collect();
    let y = (0..=4)
        .map(|i| {
            let at = i as f64 / 4.0;
            Tick { at: at as f32, text: show(plot.max * at).into() }
        })
        .collect();
    let x = charts::label_positions(labels.len(), wanted)
        .into_iter()
        .map(|(i, at)| Tick { at: at as f32, text: labels[i].as_str().into() })
        .collect();
    let points = labels
        .iter()
        .enumerate()
        .map(|(i, label)| HoverPoint {
            title: label.as_str().into(),
            lines: collect(layers, |l| HoverLine {
                name: l.name.as_str().into(),
                value: show(l.values[i]).into(),
                color: l.color,
            }),
        })
        .collect();
    Chart { series: model(series), x: model(x), y: model(y), points: model(points), count: labels.len() as i32 }
}

fn labels(series: &[TimeSeriesPoint], bucket: &str) -> Vec<String> {
    series.iter().map(|p| f::bucket_label(&p.bucket, bucket)).collect()
}

fn values(series: &[TimeSeriesPoint], pick: impl Fn(&TimeSeriesPoint) -> f64) -> Vec<f64> {
    series.iter().map(pick).collect()
}

fn usage_chart(series: &[TimeSeriesPoint], bucket: &str, wanted: usize) -> Chart {
    let layers = [
        layer("Input", BLUE, values(series, |p| p.input_tokens as f64)),
        layer("Output", GREEN, values(series, |p| p.output_tokens as f64)),
        layer("Cache", AMBER, values(series, |p| (p.cache_read_tokens + p.cache_write_tokens) as f64)),
    ];
    let plot = charts::stacked(&layers.each_ref().map(|l| l.values.clone()));
    chart(plot, &layers, &labels(series, bucket), wanted, |v| f::tokens(v.round() as i64))
}

fn cost_chart(series: &[TimeSeriesPoint], bucket: &str, wanted: usize) -> Chart {
    let layers = [
        layer("Estimate", BLUE, values(series, |p| p.estimated_cost_usd)),
        layer("Reported", GREEN, values(series, |p| p.reported_cost_usd)),
    ];
    let plot = charts::lines(&layers.each_ref().map(|l| l.values.clone()), None);
    chart(plot, &layers, &labels(series, bucket), wanted, f::usd)
}

/// One line per limit. Limits are read at different moments, so between two
/// readings a line keeps its last value.
fn history_chart(records: &[QuotaRecord]) -> Chart {
    let mut readings: Vec<(&str, &str, f64)> = records
        .iter()
        .filter_map(|q| Some((q.collected_at.as_str(), q.label.as_str(), q.used_percent?)))
        .collect();
    readings.sort_by_key(|r| r.0);

    let mut limits: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    let mut moments: Vec<&str> = Vec::new();
    for (at, label, used) in readings {
        if moments.last() != Some(&at) {
            moments.push(at);
        }
        let line = limits.entry(label).or_default();
        // The first reading also fills the time before it.
        let last = line.last().copied().unwrap_or(used);
        line.resize(moments.len() - 1, last);
        line.push(used);
    }
    let layers: Vec<Layer> = limits
        .into_iter()
        .zip(PALETTE.iter().cycle())
        .map(|((label, mut line), color)| {
            line.resize(moments.len(), line.last().copied().unwrap_or(0.0));
            Layer { name: label.into(), color: *color, values: line }
        })
        .collect();
    let plot = charts::lines(&layers.iter().map(|l| l.values.clone()).collect::<Vec<_>>(), Some(100.0));
    let labels: Vec<String> = moments.iter().map(|m| f::local_date_time(Some(m))).collect();
    chart(plot, &layers, &labels, 2, |v| format!("{v:.0}%"))
}

fn bars<'a>(rows: impl Iterator<Item = (&'a str, i64)>) -> ModelRc<Bar> {
    let rows: Vec<(&str, i64)> = rows.filter(|r| r.1 > 0).take(8).collect();
    let max = rows.iter().map(|r| r.1).max().unwrap_or(1) as f32;
    model(
        rows.iter()
            .zip(PALETTE.iter().cycle())
            .map(|((name, tokens), color)| Bar {
                name: (*name).into(),
                value: f::tokens(*tokens).into(),
                share: *tokens as f32 / max,
                color: *color,
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

fn model_item(m: &ModelUsageRow, ctx: Context) -> Item {
    Item {
        key: m.model_id.as_str().into(),
        title: m.display_name.as_str().into(),
        sub: format!("{} · {}", m.provider_id, m.model_id).into(),
        value: f::tokens(m.total_tokens).into(),
        value_sub: format!("{} requests · {}", f::number(m.requests), model_cost(m, ctx).text).into(),
    }
}

pub fn dashboard(s: &DashboardSummary, q: &QuotaOverview, providers: &[ProviderInfo], status: &MonitorStatus, ctx: Context) -> DashboardView {
    let left = q.most_restrictive_remaining_percent;
    let tightest_name = q
        .providers
        .iter()
        .find(|p| Some(&p.provider_id) == q.most_restrictive_provider.as_ref())
        .map(|p| p.provider_name.as_str())
        .unwrap_or_default();
    let mut tightest = with_icon(
        tile(
            "Left in the tightest limit",
            f::percent(left),
            match &q.most_restrictive_label {
                Some(label) if left.is_some() => format!("{tightest_name} · {label}"),
                _ => "No current reading".into(),
            },
        ),
        "\u{ec4a}",
    );
    tightest.tone = match left {
        None => Tone::Neutral,
        Some(l) if l <= 10.0 => Tone::Danger,
        Some(l) if l <= 25.0 => Tone::Warn,
        Some(_) => Tone::Ok,
    };
    let room = most_room(&q.providers.iter().collect::<Vec<_>>()).map(|(name, left)| {
        let hint = format!("{name}, in its fullest limit");
        let tile = tile("Most room now", format!("{} left", f::percent(Some(left))), hint);
        with_icon(Tile { tone: Tone::Ok, ..tile }, "\u{e8e1}")
    });
    let active =
        providers.iter().filter(|p| matches!(p.state, IntegrationState::Active | IntegrationState::Idle)).count();
    let cost = totals_cost(&s.last_7_days, ctx);
    let requests = |t: &UsageTotals| format!("{} requests", f::number(t.requests));
    // Integrations that were never set up are not problems.
    let attention: Vec<String> = providers
        .iter()
        .filter(|p| matches!(p.state, IntegrationState::Error | IntegrationState::Blocked))
        .map(|p| format!("{} ({})", p.display_name, f::state_label(p.state).to_lowercase()))
        .collect();
    let next = status.next_run_at.as_deref().map(|ts| format!(" · next {}", f::relative(Some(ts), ctx.now)));

    DashboardView {
        updated: format!("Updated {}{}", f::relative(status.last_run_at.as_deref().or(s.last_collection_at.as_deref()), ctx.now), next.unwrap_or_default()).into(),
        reported: if q.any_provider_reported {
            tag("Provider-reported", Tone::Ok)
        } else {
            tag("Nothing reported yet", Tone::Warn)
        },
        blocks: collect(&q.providers, |b| {
            quota_block(b, q.most_restrictive_provider.as_ref() == Some(&b.provider_id), ctx.now)
        }),
        side: model([Some(tightest), room].into_iter().flatten().chain([
            with_icon(
                tile("Active integrations", format!("{active} of {}", providers.len()), "Checked in the background"),
                "\u{e71d}",
            ),
            with_icon(
                tile(
                    "Models tracked",
                    f::number(s.tracked_models),
                    format!("From {} providers", s.tracked_providers),
                ),
                "\u{e950}",
            ),
        ]).collect()),
        tiles: model(vec![
            tile("Tokens today", f::tokens(s.today.total_tokens), requests(&s.today)),
            tile("Tokens, 7 days", f::tokens(s.last_7_days.total_tokens), requests(&s.last_7_days)),
            tile("Cost, 7 days", cost.text, cost.hint.unwrap_or("Estimate from list prices, not your bill".into())),
            tile("Sessions, 24 hours", f::number(s.active_sessions_24h), "With activity"),
        ]),
        usage: usage_chart(&s.series_14d, "day", 7),
        show_costs: ctx.estimates,
        costs: cost_chart(&s.series_14d, "day", 3),
        models: collect(&s.top_models_7d, |m| model_item(m, ctx)),
        providers: collect(&s.providers_7d, |p| Item {
            key: p.provider_id.as_str().into(),
            title: p.display_name.as_str().into(),
            sub: format!("{} · {} requests", plural(p.model_count, "model"), f::number(p.requests)).into(),
            value: f::tokens(p.total_tokens).into(),
            value_sub: provider_cost(p, ctx).text.into(),
        }),
        attention: if attention.is_empty() {
            "".into()
        } else {
            format!("Needs attention: {}. Choose it below for details.", attention.join(", ")).into()
        },
        health: provider_cards(providers, ctx),
        disclaimer: s.cost_disclaimer.as_str().into(),
    }
}

fn plural(n: i64, word: &str) -> String {
    format!("{} {word}{}", f::number(n), if n == 1 { "" } else { "s" })
}

pub fn provider_cards(providers: &[ProviderInfo], ctx: Context) -> ModelRc<ProviderCard> {
    let ability =
        |label: &str, has: bool| Fact { label: label.into(), value: "".into(), tone: if has { Tone::Ok } else { Tone::Neutral } };
    collect(providers, |p| ProviderCard {
        id: p.provider_id.as_str().into(),
        name: p.display_name.as_str().into(),
        state: state_tag(p.state),
        plan: p.plan.as_deref().unwrap_or_default().into(),
        description: p.description.as_str().into(),
        enabled: p.enabled,
        abilities: model(vec![
            ability("Limits", p.capabilities.provider_reported_quota),
            ability("Usage", p.capabilities.local_usage_records),
            ability("Sessions", p.capabilities.session_history),
            ability("Models", p.capabilities.model_breakdown),
        ]),
        message: p.message.as_deref().unwrap_or_default().into(),
        error: p.last_error.as_deref().unwrap_or_default().into(),
        activity: f::activity(p.state, p.last_success_at.as_deref(), p.last_attempt_at.as_deref(), ctx.now).into(),
    })
}

pub fn provider(d: &ProviderDetail, snippet: &str, ctx: Context) -> ProviderView {
    let info = &d.info;
    let unconfigured = f::is_unconfigured(info.state);
    let mut facts = vec![
        Fact { tone: state_tag(info.state).tone, ..fact("Status", f::state_label(info.state)) },
        fact("Found on this computer", if info.detected { "Yes" } else { "No" }),
        fact("Plan", or_dash(info.plan.as_deref())),
        fact("Account", or_dash(info.account_label.as_deref())),
    ];
    if !unconfigured {
        facts.push(fact("Last successful read", f::relative(info.last_success_at.as_deref(), ctx.now)));
    }
    if info.state != IntegrationState::Disabled {
        facts.push(fact("Last checked", f::relative(info.last_attempt_at.as_deref(), ctx.now)));
    }

    let block = ProviderQuotaBlock {
        provider_id: info.provider_id.clone(),
        provider_name: info.display_name.clone(),
        plan: info.plan.clone(),
        account_label: info.account_label.clone(),
        quotas: d.quotas.clone(),
        tightest_remaining_percent: None,
        tightest_label: None,
        has_provider_reported_data: false,
        availability_note: None,
    };
    ProviderView {
        id: info.provider_id.as_str().into(),
        name: info.display_name.as_str().into(),
        description: info.description.as_str().into(),
        banner: match info.state {
            IntegrationState::Blocked => tag(info.message.as_deref().unwrap_or_default(), Tone::Warn),
            IntegrationState::Error => tag(info.last_error.as_deref().unwrap_or_default(), Tone::Danger),
            _ => Tag::default(),
        },
        has_quota: !d.quotas.is_empty(),
        quota: quota_block(&block, false, ctx.now),
        local: collect(&d.local_consumption, |c| Item {
            key: "".into(),
            title: c.label.as_str().into(),
            sub: c.note.as_str().into(),
            value: f::tokens(c.total_tokens).into(),
            value_sub: format!(
                "{} requests · {}",
                f::number(c.requests),
                f::cost(c.reported_cost_usd, c.estimated_cost_usd, c.requests, c.unpriced_requests, ctx.estimates).text
            )
            .into(),
        }),
        facts: model(facts),
        sources: if info.sources.is_empty() { "Nothing read yet".into() } else { info.sources.join("\n").into() },
        usage: usage_chart(&d.series, "day", 7),
        history: history_chart(&d.quota_history),
        models: collect(&d.models, |m| model_item(m, ctx)),
        configurable: info.requires_secret || !super::settings::provider_fields(info).is_empty(),
        needs_secret: info.requires_secret,
        has_secret: info.has_secret,
        docs_url: info.docs_url.as_deref().unwrap_or_default().into(),
        is_claude: info.provider_id == aim_core::types::ProviderId::CLAUDE,
        snippet: snippet.into(),
    }
}

/// Current page of each table, by table id.
pub type Pages = BTreeMap<String, usize>;

fn page(pages: &Pages, id: &str) -> usize {
    pages.get(id).copied().unwrap_or(0)
}

fn split(input: i64, output: i64, cache: i64) -> String {
    format!("{} / {} / {}", f::tokens(input), f::tokens(output), f::tokens(cache))
}

pub fn opencode(o: &OpenCodeOverview, pages: &Pages, ctx: Context) -> OpenCodeView {
    let t = &o.overall;
    OpenCodeView {
        tiles: model(vec![
            tile("Requests, all time", f::number(t.requests), ""),
            tile("Tokens, all time", f::tokens(t.total_tokens), ""),
            tile("Providers used", f::number(o.providers.len() as i64), "In the chosen period"),
            tile("Models used", f::number(o.models.len() as i64), "In the chosen period"),
        ]),
        blocks: collect(&o.provider_quotas, |b| quota_block(b, false, ctx.now)),
        quota_note: o.quota_note.as_str().into(),
        has_usage: !o.models.is_empty() || !o.sessions.is_empty(),
        shared_note: if o.shared_with_claude_code > 0 {
            format!(
                "All providers and models together. {} Claude requests of this period are also listed under Claude Code.",
                f::number(o.shared_with_claude_code)
            )
            .into()
        } else {
            "All providers and models together.".into()
        },
        totals: model(vec![
            tile("Requests", f::number(t.requests), ""),
            tile("Input", f::tokens(t.input_tokens), ""),
            tile("Output", f::tokens(t.output_tokens), ""),
            tile("Cache", f::tokens(t.cache_read_tokens + t.cache_write_tokens), ""),
        ]),
        usage: usage_chart(&o.series, "day", 8),
        providers: {
            let spec = [
                ("Provider", false, 2.4),
                ("Models", true, 0.8),
                ("Requests", true, 1.0),
                ("Tokens", true, 1.0),
                ("In / out / cache", true, 2.0),
                ("Cost", true, 1.0),
                ("Last used", true, 1.5),
            ];
            let mut t = table("oc-providers", &spec, &o.providers, page(pages, "oc-providers"), TALL, |p| {
                row(
                    p.provider_id.as_str(),
                    vec![
                        titled(&p.display_name, &p.provider_id),
                        text(f::number(p.model_count)),
                        text(f::number(p.requests)),
                        text(f::tokens(p.total_tokens)),
                        muted(split(p.input_tokens, p.output_tokens, p.cache_read_tokens + p.cache_write_tokens)),
                        text(provider_cost(p, ctx).text),
                        muted(f::local_date_time(p.last_used_at.as_deref())),
                    ],
                )
            });
            t.clickable = true;
            t
        },
        models: {
            let spec = [
                ("Model", false, 2.6),
                ("Provider", false, 1.5),
                ("Requests", true, 1.0),
                ("Tokens", true, 1.0),
                ("Cost", true, 1.0),
                ("Last used", true, 1.5),
            ];
            table("oc-models", &spec, &o.models, page(pages, "oc-models"), TALL, |m| {
                row(
                    m.model_id.as_str(),
                    vec![
                        titled(&m.display_name, &m.model_id),
                        tagged(vec![tag(m.provider_id.as_str(), Tone::Info)]),
                        text(f::number(m.requests)),
                        text(f::tokens(m.total_tokens)),
                        text(model_cost(m, ctx).text),
                        muted(f::local_date_time(m.last_used_at.as_deref())),
                    ],
                )
            })
        },
        switches: collect(&o.model_change_sessions, |s| Item {
            key: s.session_id.as_str().into(),
            title: s.project.as_deref().unwrap_or(&s.session_id).into(),
            sub: s.models.join(" → ").into(),
            value: f::local_date_time(s.last_activity_at.as_deref()).into(),
            value_sub: "".into(),
        }),
        sessions: session_table("oc-sessions", &o.sessions, page(pages, "oc-sessions"), None, ctx),
    }
}

fn session_table(id: &str, sessions: &[SessionRow], page: usize, selected: Option<&str>, ctx: Context) -> Table {
    let spec = [
        ("Session", false, 2.6),
        ("Tool", false, 1.1),
        ("Models", false, 2.2),
        ("Requests", true, 0.9),
        ("Tokens", true, 0.9),
        ("Cost", true, 0.9),
        ("Last activity", true, 1.3),
    ];
    table(id, &spec, sessions, page, TALL, |s| {
        // Claude Code sessions have no title: the start of their id tells them apart.
        let short_id = format!("Session {}", s.session_id.chars().take(8).collect::<String>());
        let project = s.project.as_deref();
        let (title, sub) = match &s.title {
            Some(title) => (title.as_str(), project.unwrap_or(&short_id)),
            None => (project.unwrap_or(&s.session_id), short_id.as_str()),
        };
        let mut row = row(
            s.session_id.as_str(),
            vec![
                titled(title, sub),
                text(s.tool_name.as_str()),
                name_tags(&s.models, Tone::Neutral),
                text(f::number(s.requests)),
                text(f::tokens(s.total_tokens)),
                text(f::cost(0.0, s.estimated_cost_usd, s.requests, s.unpriced_requests, ctx.estimates).text),
                muted(f::relative(s.last_activity_at.as_deref(), ctx.now)),
            ],
        );
        row.selected = selected == Some(&s.session_id);
        row
    })
}

pub fn models(shown: &[&ModelDirectoryEntry], pages: &Pages, ctx: Context) -> ModelsView {
    let sum = |pick: fn(&ModelDirectoryEntry) -> i64| shown.iter().map(|m| pick(m)).sum::<i64>();
    let requests = sum(|m| m.requests);
    let cost = f::cost(
        shown.iter().map(|m| m.reported_cost_usd).sum(),
        shown.iter().map(|m| m.estimated_cost_usd).sum(),
        requests,
        sum(|m| m.unpriced_requests),
        ctx.estimates,
    );
    let spec = [
        ("Model", false, 2.2),
        ("Provider", false, 1.2),
        ("Used from", false, 1.8),
        ("Requests", true, 1.05),
        ("Tokens", true, 0.95),
        ("In / out / cache", true, 2.05),
        ("Cost", true, 0.95),
        ("Last used", true, 1.6),
    ];
    ModelsView {
        tiles: model(vec![
            tile("Models", f::number(shown.len() as i64), ""),
            tile("Tokens", f::tokens(sum(|m| m.total_tokens)), ""),
            tile("Requests", f::number(requests), ""),
            tile("Cost", cost.text, cost.hint.unwrap_or("Estimated where nothing is reported".into())),
        ]),
        table: table("models", &spec, shown, page(pages, "models"), TALL, |m| {
            let cost =
                f::cost(m.reported_cost_usd, m.estimated_cost_usd, m.requests, m.unpriced_requests, ctx.estimates);
            row(
                m.model_id.as_str(),
                vec![
                    titled(&m.display_name, &m.model_id),
                    titled(&m.provider_display_name, &m.provider_id),
                    muted(m.tools.iter().map(|t| f::tool_name(t)).collect::<Vec<_>>().join(", ")),
                    text(f::number(m.requests)),
                    text(f::tokens(m.total_tokens)),
                    muted(split(m.input_tokens, m.output_tokens, m.cache_read_tokens + m.cache_write_tokens)),
                    text(cost.text),
                    muted(f::local_date_time(m.last_seen_at.as_deref())),
                ],
            )
        }),
        bars: bars(shown.iter().map(|m| (m.display_name.as_str(), m.total_tokens))),
    }
}

pub fn analytics(a: &AnalyticsResponse, bucket: &str, pages: &Pages, ctx: Context) -> AnalyticsView {
    let t = &a.totals;
    let change = if a.previous_totals.requests > 0 && t.requests > 0 {
        let before = a.previous_totals.requests as f64;
        format!("{:+.0}% against the period before", (t.requests as f64 - before) / before * 100.0)
    } else {
        String::new()
    };
    let cost = totals_cost(t, ctx);
    let spec = [
        ("Model", false, 2.6),
        ("Provider", false, 1.3),
        ("Requests", true, 1.0),
        ("Input", true, 0.9),
        ("Output", true, 0.9),
        ("Cache", true, 0.9),
        ("Total", true, 0.9),
        ("Cost", true, 1.0),
    ];
    let project_spec = [
        ("Project", false, 2.0),
        ("Most used model", false, 2.0),
        ("Requests", true, 1.0),
        ("Tokens", true, 0.9),
        ("Share", true, 0.8),
        ("Cost", true, 1.0),
        ("Last used", true, 1.3),
    ];
    AnalyticsView {
        tiles: model(vec![
            tile("Requests", f::number(t.requests), change),
            tile(
                "Tokens",
                f::tokens(t.total_tokens),
                format!("{} in · {} out", f::tokens(t.input_tokens), f::tokens(t.output_tokens)),
            ),
            tile("Cache tokens", f::tokens(t.cache_read_tokens + t.cache_write_tokens), "Read and written"),
            tile(
                "Cost",
                cost.text,
                cost.hint.unwrap_or_else(|| format!("{} of it reported by providers", f::usd(t.reported_cost_usd))),
            ),
        ]),
        per: format!("Per {bucket}").into(),
        usage: usage_chart(&a.series, bucket, 4),
        show_costs: ctx.estimates,
        costs: cost_chart(&a.series, bucket, 4),
        providers: bars(a.by_provider.iter().map(|p| (p.display_name.as_str(), p.total_tokens))),
        models: bars(a.by_model.iter().map(|m| (m.display_name.as_str(), m.total_tokens))),
        projects: table("projects", &project_spec, &a.by_project, page(pages, "projects"), TALL, |p| {
            let name = p.project.as_deref().unwrap_or("No folder saved");
            let others = match p.model_count {
                1 => String::new(),
                n => format!("and {}", plural(n as i64 - 1, "other model")),
            };
            let share = p.totals.total_tokens as f64 / t.total_tokens.max(1) as f64 * 100.0;
            row(
                name,
                vec![
                    text(name),
                    titled(&p.top_model, &others),
                    text(f::number(p.totals.requests)),
                    text(f::tokens(p.totals.total_tokens)),
                    text(f::percent(Some(share))),
                    text(totals_cost(&p.totals, ctx).text),
                    muted(f::local_date_time(p.totals.last_ts.as_deref())),
                ],
            )
        }),
        table: table("analytics", &spec, &a.by_model, page(pages, "analytics"), TALL, |m| {
            row(
                m.model_id.as_str(),
                vec![
                    titled(&m.display_name, &m.model_id),
                    text(m.provider_id.as_str()),
                    text(f::number(m.requests)),
                    text(f::tokens(m.input_tokens)),
                    text(f::tokens(m.output_tokens)),
                    text(f::tokens(m.cache_read_tokens + m.cache_write_tokens)),
                    text(f::tokens(m.total_tokens)),
                    text(model_cost(m, ctx).text),
                ],
            )
        }),
    }
}

/// Sessions read at once; older ones are left out and the page says so.
pub const SESSION_LIMIT: i64 = 500;

pub fn sessions(list: &[SessionRow], detail: Option<&SessionDetail>, pages: &Pages, ctx: Context) -> SessionsView {
    let requests = list.iter().map(|s| s.requests).sum();
    let cost = f::cost(
        0.0,
        list.iter().map(|s| s.estimated_cost_usd).sum(),
        requests,
        list.iter().map(|s| s.unpriced_requests).sum(),
        ctx.estimates,
    );
    let limited = list.len() as i64 >= SESSION_LIMIT;
    let mut table =
        session_table("sessions", list, page(pages, "sessions"), detail.map(|d| d.session_id.as_str()), ctx);
    table.clickable = true;
    let mut view = SessionsView {
        tiles: model(vec![
            tile(
                "Sessions",
                f::number(list.len() as i64),
                if limited { format!("The latest {SESSION_LIMIT}") } else { String::new() },
            ),
            tile("Requests", f::number(requests), ""),
            tile("Tokens", f::tokens(list.iter().map(|s| s.total_tokens).sum()), ""),
            tile("Cost", cost.text, cost.hint.unwrap_or("Estimate from list prices".into())),
        ]),
        table,
        ..Default::default()
    };
    if let Some(d) = detail {
        let s = d.session.as_ref();
        view.has_detail = true;
        view.detail_id = d.session_id.as_str().into();
        view.detail_facts = model(vec![
            fact("Title", or_dash(s.and_then(|s| s.title.as_deref()))),
            fact("Tool", or_dash(s.map(|s| s.tool_name.as_str()))),
            fact("Project", or_dash(s.and_then(|s| s.project.as_deref()))),
            fact("Started", f::local_date_time(s.and_then(|s| s.started_at.as_deref()))),
            fact("Last activity", f::local_date_time(s.and_then(|s| s.last_activity_at.as_deref()))),
            fact("Requests", f::number(d.totals.requests)),
            fact("Tokens", f::tokens(d.totals.total_tokens)),
            fact("Cost", totals_cost(&d.totals, ctx).text),
        ]);
        view.detail_models = collect(&d.models, |m| model_item(m, ctx));
    }
    view
}

pub fn notification_table(list: &[NotificationRow], pages: &Pages) -> Table {
    let spec = [("When", false, 1.2), ("Type", false, 1.2), ("Notification", false, 5.0), ("Shown", true, 0.7)];
    table("alerts", &spec, list, page(pages, "alerts"), TALL, |n| {
        let (label, tone) = match n.kind.as_str() {
            "threshold" => ("Limit warning", Tone::Warn),
            "runs-out" => ("May run out", Tone::Warn),
            "unusual-use" => ("Unusual use", Tone::Warn),
            "weekly-summary" => ("Weekly summary", Tone::Info),
            "quota-reset" => ("Reset", Tone::Info),
            "collection-failure" => ("Read failed", Tone::Danger),
            "provider-disconnected" => ("Disconnected", Tone::Danger),
            "stale-data" => ("Old data", Tone::Neutral),
            other => (other, Tone::Neutral),
        };
        row(
            n.dedupe_key.as_str(),
            vec![
                muted(f::local_date_time(Some(&n.created_at))),
                tagged(vec![tag(label, tone)]),
                titled(&n.title, &n.body),
                muted(if n.delivered { "Yes" } else { "No" }),
            ],
        )
    })
}

pub fn price_table(list: &[PriceRow], pages: &Pages) -> Table {
    let spec = [
        ("Model", false, 2.4),
        ("Provider", false, 1.2),
        ("Input", true, 0.8),
        ("Output", true, 0.8),
        ("Cache write", true, 1.0),
        ("Cache read", true, 1.0),
        ("Added by", false, 1.0),
        ("", true, 1.1),
    ];
    let price = |v: f64| text(f::price(v));
    table("prices", &spec, list, page(pages, "prices"), LOW, |p| {
        let user = p.source == "user";
        row(
            p.id.to_string(),
            vec![
                text(p.model_pattern.as_str()),
                muted(if p.provider_id == "*" { "any" } else { &p.provider_id }),
                price(p.input_per_mtok),
                price(p.output_per_mtok),
                price(p.cache_write_per_mtok),
                price(p.cache_read_per_mtok),
                muted(if user { "You" } else { "Built in" }),
                Cell { action: if user { "Remove".into() } else { "".into() }, ..Default::default() },
            ],
        )
    })
}

pub fn sync_table(list: &[SyncHistoryRow], pages: &Pages) -> Table {
    let spec = [
        ("Provider", false, 1.2),
        ("Reason", false, 1.2),
        ("Started", false, 1.3),
        ("Result", false, 0.8),
        ("Records", true, 0.8),
        ("Limits", true, 0.7),
        ("Duration", true, 0.9),
        ("Error", false, 2.2),
    ];
    table("syncs", &spec, list, page(pages, "syncs"), LOW, |s| {
        row(
            s.id.to_string(),
            vec![
                text(s.provider_id.as_str()),
                muted(s.trigger.as_str()),
                muted(f::local_date_time(Some(&s.started_at))),
                tagged(vec![if s.ok { tag("OK", Tone::Ok) } else { tag("Failed", Tone::Danger) }]),
                text(f::number(s.records_added)),
                text(f::number(s.quotas_added)),
                muted(s.duration_ms.map(|ms| format!("{ms} ms")).unwrap_or(f::DASH.into())),
                muted(s.error.as_deref().unwrap_or_default()),
            ],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn context() -> Context {
        Context { now: aim_core::util_time::parse_ts("2026-12-27T12:00:00Z").unwrap(), estimates: true }
    }

    fn record(label: &str, used: Option<f64>, availability: Availability, at: &str) -> QuotaRecord {
        QuotaRecord {
            provider_id: aim_core::types::ProviderId::new("anthropic"),
            provider_name: "Claude Code".into(),
            account_id: None,
            plan: Some("Max".into()),
            tool_id: None,
            model_id: None,
            label: label.into(),
            window_type: WindowType::FiveHour,
            window_minutes: Some(300),
            used_percent: used,
            remaining_percent: used.map(|u| 100.0 - u),
            resets_at: Some("2026-12-27T15:12:00Z".into()),
            collected_at: at.into(),
            observed_at: None,
            source: aim_core::types::QuotaSource::ProviderReported,
            availability,
            freshness: aim_core::types::DataFreshness::Fresh,
            detail: None,
        }
    }

    fn evaluated(record: QuotaRecord) -> EvaluatedQuota {
        EvaluatedQuota {
            record,
            seconds_to_reset: None,
            reset_countdown: None,
            observation_age_secs: None,
            collection_age_secs: None,
            most_restrictive: false,
            sort_rank: 0,
            forecast: None,
        }
    }

    #[test]
    fn a_limit_that_may_run_out_says_so() {
        let now = context().now;
        let ok = Availability::Available;
        let with = |forecast: Forecast, availability| EvaluatedQuota {
            forecast: Some(forecast),
            ..evaluated(record("5-hour limit", Some(61.0), availability, "2026-12-27T11:00:00Z"))
        };
        let runs_out = || Forecast::RunsOut { at: "2026-12-27T13:18:00Z".into() };

        let row = quota_row(&with(runs_out(), ok), now);
        assert_eq!(row.run_out, "may run out in ~1h 20m");
        assert!(row.forecast.ends_with(", ~1h 55m before the reset."), "{}", row.forecast);
        let row = quota_row(&with(Forecast::LastsUntilReset, ok), now);
        assert_eq!(row.run_out, "");
        assert_eq!(row.forecast, "Estimate: at your recent pace this lasts until the reset.");
        // The estimate belongs to the percentage before the reset.
        let row = quota_row(&with(runs_out(), Availability::Reset), now);
        assert_eq!((row.run_out.as_str(), row.forecast.as_str()), ("", ""));

        let block = ProviderQuotaBlock {
            provider_id: "claude".into(),
            provider_name: "Claude".into(),
            plan: None,
            account_label: None,
            quotas: vec![with(runs_out(), ok), evaluated(record("Weekly", Some(20.0), ok, "2026-12-27T11:00:00Z"))],
            tightest_remaining_percent: None,
            tightest_label: None,
            has_provider_reported_data: true,
            availability_note: None,
        };
        let labels: Vec<String> = hint(&block, None, None, now).iter().map(|l| l.label.to_string()).collect();
        assert_eq!(labels, ["5-hour limit", "At this pace", "Weekly"]);
        assert!(ring(&block, 0, now).label.contains("may run out in ~1h 20m"));
    }

    #[test]
    fn the_provider_with_the_most_room_needs_a_choice() {
        let block = |name: &str, left: Option<f64>| ProviderQuotaBlock {
            provider_id: name.into(),
            provider_name: name.into(),
            plan: None,
            account_label: None,
            quotas: Vec::new(),
            tightest_remaining_percent: left,
            tightest_label: None,
            has_provider_reported_data: true,
            availability_note: None,
        };
        let (claude, codex, free) = (block("Claude", Some(20.0)), block("Codex", Some(82.0)), block("OpenCode", None));
        assert_eq!(most_room(&[&claude, &codex, &free]), Some(("Codex", 82.0)));
        assert_eq!(most_room(&[&claude, &free]), None, "only one is known");
        let empty = block("Claude", Some(0.0));
        assert_eq!(most_room(&[&empty, &empty]), None, "nothing is left");
    }

    #[test]
    fn a_reset_window_never_shows_the_old_percentage() {
        let now = context().now;
        let at = "2026-12-27T11:00:00Z";
        let row = quota_row(&evaluated(record("5-hour limit", Some(39.0), Availability::Available, at)), now);
        assert_eq!((row.main.as_str(), row.left.as_str()), ("39% used", "61% left"));
        assert_eq!(row.resets_in, "resets in 3h 12m");
        let row = quota_row(&evaluated(record("5-hour limit", Some(39.0), Availability::Reset, at)), now);
        assert_eq!(row.used, -1.0);
        assert_eq!(row.main, "Reset, no new reading");
        assert_eq!(row.resets_in, "");
        let row = quota_row(&evaluated(record("5-hour limit", None, Availability::Unavailable, at)), now);
        assert_eq!(row.main, "Not available");
    }

    #[test]
    fn rings_show_the_fullest_limit_or_the_tokens_of_today() {
        let at = "2026-12-27T11:00:00Z";
        let ok = Availability::Available;
        let block = |quotas: Vec<QuotaRecord>| ProviderQuotaBlock {
            provider_id: "claude".into(),
            provider_name: "Claude".into(),
            plan: None,
            account_label: None,
            quotas: quotas.into_iter().map(evaluated).collect(),
            tightest_remaining_percent: None,
            tightest_label: None,
            has_provider_reported_data: true,
            availability_note: None,
        };
        let ring_of = |quotas| ring(&block(quotas), 1_500, context().now);

        let shown = ring_of(vec![record("Weekly", Some(17.0), ok, at), record("5-hour limit", Some(31.0), ok, at)]);
        assert_eq!((shown.value.as_str(), shown.sub.as_str()), ("31%", "69% left"));
        assert_eq!(shown.label, "Claude: 31% used, 69% left, 5-hour limit, resets in 3h 12m");
        assert!(!shown.arc.is_empty());

        let free = block(vec![record("Weekly", Some(80.0), ok, at), record("Free models", None, Availability::Unavailable, at)]);
        let lines: Vec<String> =
            hint(&free, Some(1_500), Some(12_000), context().now).iter().map(|l| format!("{}: {}", l.label, l.value)).collect();
        assert_eq!(lines[..3], ["Weekly: 20% left, resets in 3h 12m", "Free models: Not available", "Used today: 1.5K tokens"]);
        assert_eq!(lines[3..], ["Right now: 12K tokens per minute"]);

        let full = ring_of(vec![record("Free models", Some(100.0), ok, at)]);
        assert_eq!((full.value.as_str(), full.sub.as_str(), full.tone), ("100", "back in 3h 12m", Tone::Danger));

        for unknown in [
            record("Free models", None, Availability::Unavailable, at),
            record("Weekly", Some(0.0), Availability::Reset, at),
        ] {
            let empty = ring_of(vec![unknown]);
            assert_eq!((empty.value.as_str(), empty.sub.as_str(), empty.arc.as_str()), (f::DASH, "1.5K today", ""));
        }
    }

    #[test]
    fn history_keeps_one_line_per_limit() {
        let ok = Availability::Available;
        let chart = history_chart(&[
            record("Weekly", Some(12.0), ok, "2026-12-27T10:00:00Z"),
            record("5-hour", Some(40.0), ok, "2026-12-27T09:00:00Z"),
            record("5-hour", None, ok, "2026-12-27T08:00:00Z"),
            record("5-hour", Some(50.0), ok, "2026-12-27T11:00:00Z"),
        ]);
        assert_eq!(chart.count, 3);
        assert_eq!(chart.series.row_count(), 2);
        let middle: Vec<String> =
            chart.points.row_data(1).unwrap().lines.iter().map(|l| format!("{} {}", l.name, l.value)).collect();
        assert_eq!(middle, ["5-hour 40%", "Weekly 12%"]);
    }

    #[test]
    fn tables_are_split_into_pages() {
        let items: Vec<i32> = (1..=45).collect();
        let show = |page| table("t", &[("N", false, 1.0)], &items, page, LOW, |n| row(n.to_string(), vec![]));
        assert_eq!(show(0).range, "1-20 of 45");
        assert!(!show(0).has_previous && show(0).has_next);
        // A page past the end shows the last one.
        assert_eq!(show(9).range, "41-45 of 45");
        assert!(show(9).has_previous && !show(9).has_next);
        assert_eq!(table("t", &[("N", false, 1.0)], &items[..3], 0, LOW, |_| Row::default()).range, "");
    }

    #[test]
    fn long_model_lists_are_shortened() {
        let names: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let tags: Vec<String> = name_tags(&names, Tone::Info).tags.iter().map(|t| t.text.to_string()).collect();
        assert_eq!(tags, ["a", "b", "+2"]);
    }
}
