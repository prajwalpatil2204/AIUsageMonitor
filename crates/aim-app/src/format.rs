//! Text shown to the user. Timestamps are stored as UTC and converted to local
//! time here, the only place where local time is applied.

use aim_core::types::{Availability, IntegrationState, QuotaSource, WindowType};
use aim_core::util_time::parse_ts;
use chrono::{DateTime, Local, Utc};

pub const DASH: &str = "—";

pub fn number(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        out.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Compact token counts: 950, 1.2K, 12K, 3.10M, 12.4M, 1.20B.
pub fn tokens(n: i64) -> String {
    let v = n as f64;
    match n.unsigned_abs() {
        0..=999 => n.to_string(),
        1_000..=9_999 => format!("{:.1}K", v / 1e3),
        10_000..=999_999 => format!("{:.0}K", v / 1e3),
        1_000_000..=9_999_999 => format!("{:.2}M", v / 1e6),
        10_000_000..=999_999_999 => format!("{:.1}M", v / 1e6),
        _ => format!("{:.2}B", v / 1e9),
    }
}

pub fn usd(n: f64) -> String {
    if !n.is_finite() {
        DASH.into()
    } else if n == 0.0 {
        "$0.00".into()
    } else if n < 0.01 {
        format!("${n:.4}")
    } else if n < 1000.0 {
        format!("${n:.2}")
    } else {
        format!("${}", number(n.round() as i64))
    }
}

pub fn percent(n: Option<f64>) -> String {
    n.map(|v| format!("{v:.0}%")).unwrap_or_else(|| DASH.into())
}

pub fn bytes(n: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

fn local(ts: Option<&str>, pattern: &str) -> String {
    ts.and_then(parse_ts)
        .map(|t| t.with_timezone(&Local).format(pattern).to_string())
        .unwrap_or_else(|| DASH.into())
}

/// "6:50 PM"
pub fn local_time(ts: Option<&str>) -> String {
    local(ts, "%-I:%M %p")
}

/// "Wednesday 9:30 PM"
pub fn local_weekday_time(ts: Option<&str>) -> String {
    local(ts, "%A %-I:%M %p")
}

/// "27 Dec, 6:50 PM"
pub fn local_date_time(ts: Option<&str>) -> String {
    local(ts, "%-d %b, %-I:%M %p")
}

/// "2d 4h", "3h 12m", "8m", "<1m", "now"
pub fn countdown(seconds: i64) -> String {
    if seconds <= 0 {
        return "now".into();
    }
    let (d, h, m) = (seconds / 86_400, seconds % 86_400 / 3_600, seconds % 3_600 / 60);
    match (d, h, m) {
        (0, 0, 0) => "<1m".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// An estimate must not look exact: "~1h 20m", "~5h 30m", "~1d 4h".
pub fn rough_countdown(seconds: i64) -> String {
    let step = match seconds {
        i64::MIN..=10_799 => 5 * 60,
        10_800..=86_399 => 30 * 60,
        _ => 60 * 60,
    };
    format!("~{}", countdown(((seconds + step / 2) / step * step).max(step)))
}

pub fn countdown_to(ts: Option<&str>, now: DateTime<Utc>) -> String {
    ts.and_then(parse_ts).map(|t| countdown((t - now).num_seconds())).unwrap_or_else(|| DASH.into())
}

/// "just now", "4 min ago", "2 h ago", "3 days ago"
pub fn relative(ts: Option<&str>, now: DateTime<Utc>) -> String {
    let Some(t) = ts.and_then(parse_ts) else { return "never".into() };
    let secs = (now - t).num_seconds();
    match secs {
        i64::MIN..=-1 => format!("in {}", countdown(-secs)),
        0..=44 => "just now".into(),
        45..=89 => "1 min ago".into(),
        90..=3_569 => format!("{} min ago", (secs + 30) / 60),
        3_570..=84_599 => format!("{} h ago", (secs + 1_800) / 3_600),
        _ => match (secs + 43_200) / 86_400 {
            0 | 1 => "yesterday".into(),
            days => format!("{days} days ago"),
        },
    }
}

/// Label of a local-time series bucket. The parts are read from the text and
/// never converted, so a local bucket is never shifted by the time zone.
///  - hour "2026-12-27T13" -> "27 Dec, 1 PM"
///  - day "2026-12-27" -> "27 Dec", week -> "Week of 21 Dec"
///  - month "2026-12" -> "Dec 2026"
pub fn bucket_label(bucket: &str, kind: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let part = |range: std::ops::Range<usize>| bucket.get(range).and_then(|s| s.parse::<usize>().ok());
    let Some(month) = part(5..7).and_then(|m| MONTHS.get(m.wrapping_sub(1))) else { return bucket.into() };
    if kind == "month" {
        return format!("{month} {}", &bucket[..4]);
    }
    let Some(day) = part(8..10) else { return bucket.into() };
    match (kind, part(11..13)) {
        ("hour", Some(h)) => {
            let hour12 = if h % 12 == 0 { 12 } else { h % 12 };
            format!("{day} {month}, {hour12} {}", if h < 12 { "AM" } else { "PM" })
        }
        ("week", _) => format!("Week of {day} {month}"),
        _ => format!("{day} {month}"),
    }
}

/// Replaces UTC timestamps inside a sentence with local time.
pub fn localize(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let stamp = word.trim_end_matches([',', '.', ';', ')']);
            match parse_ts(stamp).filter(|_| stamp.len() >= 19 && stamp.contains('T')) {
                Some(_) => format!("{}{}", local_date_time(Some(stamp)), &word[stamp.len()..]),
                None => word.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// "$2.50", with more decimals only where the price needs them.
pub fn price(value: f64) -> String {
    let exact = value.to_string();
    let decimals = exact.split_once('.').map_or(0, |(_, d)| d.len()).max(2);
    format!("${value:.decimals$}")
}

/// Name of the tool a request came from.
pub fn tool_name(id: &str) -> &str {
    match id {
        "claude-code" => "Claude Code",
        "codex-cli" => "Codex",
        "opencode" => "OpenCode",
        other => aim_core::providers::local::TOOLS.iter().find(|tool| tool.id == other).map_or(other, |tool| tool.name),
    }
}

pub fn source_label(source: QuotaSource) -> &'static str {
    match source {
        QuotaSource::ProviderReported => "Provider-reported",
        QuotaSource::LocallyEstimated => "Estimated",
        QuotaSource::ApiEquivalentCost => "API-equivalent estimate",
        QuotaSource::Unavailable => "Not available",
    }
}

pub fn availability_label(a: Availability) -> &'static str {
    match a {
        Availability::Available => "Live",
        Availability::Stale => "Stale",
        Availability::Reset => "Reset",
        Availability::Error => "Error",
        Availability::Unavailable => "Unavailable",
    }
}

pub fn window_label(w: WindowType) -> &'static str {
    match w {
        WindowType::FiveHour => "5-hour",
        WindowType::Session => "Session",
        WindowType::Daily => "Daily",
        WindowType::Weekly => "Weekly",
        WindowType::Monthly => "Monthly",
        WindowType::ModelSpecific => "Model",
        WindowType::ProviderSpecific => "Provider",
        WindowType::Custom => "Custom",
    }
}

pub fn state_label(s: IntegrationState) -> &'static str {
    match s {
        IntegrationState::Active => "Active",
        IntegrationState::Idle => "Idle",
        IntegrationState::NotDetected => "Not found",
        IntegrationState::Blocked => "Restricted",
        IntegrationState::Error => "Error",
        IntegrationState::Disabled => "Disabled",
        IntegrationState::NeedsConfiguration => "Needs setup",
    }
}

/// How a cost is shown, the same way everywhere.
#[derive(Debug, PartialEq)]
pub struct CostText {
    pub text: String,
    /// Extra line for tiles: unpriced requests, or estimates turned off.
    pub hint: Option<String>,
}

/// `estimated` already contains any provider-reported cost, so a mixed total is
/// the larger of the two and never their sum. "no price" is shown instead of a
/// misleading $0.00 when no request has a known price.
pub fn cost(reported: f64, estimated: f64, requests: i64, unpriced: i64, show_estimates: bool) -> CostText {
    let hint = match unpriced {
        i64::MIN..=0 => None,
        1 => Some("1 request has no known price".to_string()),
        n => Some(format!("{} requests have no known price", number(n))),
    };
    if !show_estimates {
        return if reported > 0.0 {
            CostText { text: usd(reported), hint }
        } else {
            CostText { text: DASH.into(), hint: Some("Cost estimates are turned off in Settings".into()) }
        };
    }
    if reported <= 0.0 && estimated <= 0.0 && requests > 0 && unpriced >= requests {
        return CostText { text: "no price".into(), hint: None };
    }
    CostText { text: usd(estimated.max(reported)), hint }
}

/// "Last read 4 min ago". For integrations that never delivered data it says
/// "Last checked", which does not imply a successful read. A provider that is
/// switched off is not looked at at all.
pub fn activity(state: IntegrationState, success: Option<&str>, attempt: Option<&str>, now: DateTime<Utc>) -> String {
    if state == IntegrationState::Disabled {
        return "Not checked while switched off".into();
    }
    if is_unconfigured(state) {
        return match attempt.or(success) {
            Some(ts) => format!("Last checked {}", relative(Some(ts), now)),
            None => "Not checked yet".into(),
        };
    }
    match success {
        Some(ts) => format!("Last read {}", relative(Some(ts), now)),
        None => "Not read yet".into(),
    }
}

pub fn is_unconfigured(state: IntegrationState) -> bool {
    matches!(state, IntegrationState::NotDetected | IntegrationState::NeedsConfiguration | IntegrationState::Disabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        parse_ts("2026-12-27T12:00:00Z").unwrap()
    }

    #[test]
    fn numbers_and_tokens() {
        assert_eq!(number(0), "0");
        assert_eq!(number(1_234_567), "1,234,567");
        assert_eq!(number(-1_000), "-1,000");
        assert_eq!(tokens(950), "950");
        assert_eq!(tokens(1_250), "1.2K");
        assert_eq!(tokens(12_400), "12K");
        assert_eq!(tokens(3_100_000), "3.10M");
        assert_eq!(tokens(365_800_000), "365.8M");
        assert_eq!(tokens(1_200_000_000), "1.20B");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn money() {
        assert_eq!(usd(0.0), "$0.00");
        assert_eq!(usd(0.0012), "$0.0012");
        assert_eq!(usd(38.014), "$38.01");
        assert_eq!(usd(12_345.6), "$12,346");
    }

    #[test]
    fn estimates_are_rounded() {
        assert_eq!(rough_countdown(0), "~5m");
        assert_eq!(rough_countdown(4_700), "~1h 20m");
        assert_eq!(rough_countdown(19_000), "~5h 30m");
        assert_eq!(rough_countdown(101_000), "~1d 4h");
    }

    #[test]
    fn countdowns_and_relative_times() {
        assert_eq!(countdown(2 * 86_400 + 4 * 3_600), "2d 4h");
        assert_eq!(countdown(3 * 3_600 + 12 * 60), "3h 12m");
        assert_eq!(countdown(8 * 60), "8m");
        assert_eq!(countdown(20), "<1m");
        assert_eq!(countdown(-5), "now");
        assert_eq!(countdown_to(Some("2026-12-27T13:30:00Z"), now()), "1h 30m");
        assert_eq!(relative(Some("2026-12-27T11:59:50Z"), now()), "just now");
        assert_eq!(relative(Some("2026-12-27T11:56:00Z"), now()), "4 min ago");
        assert_eq!(relative(Some("2026-12-27T10:00:00Z"), now()), "2 h ago");
        assert_eq!(relative(Some("2026-12-26T11:00:00Z"), now()), "yesterday");
        assert_eq!(relative(Some("2026-12-24T12:00:00Z"), now()), "3 days ago");
        assert_eq!(relative(Some("2026-12-27T12:02:00Z"), now()), "in 2m");
        assert_eq!(relative(None, now()), "never");
    }

    #[test]
    fn bucket_labels_are_never_shifted() {
        assert_eq!(bucket_label("2026-12-27T13", "hour"), "27 Dec, 1 PM");
        assert_eq!(bucket_label("2026-12-27T00", "hour"), "27 Dec, 12 AM");
        assert_eq!(bucket_label("2026-12-07", "day"), "7 Dec");
        assert_eq!(bucket_label("2026-12-21", "week"), "Week of 21 Dec");
        assert_eq!(bucket_label("2026-12", "month"), "Dec 2026");
        assert_eq!(bucket_label("odd", "day"), "odd");
    }

    #[test]
    fn details_show_local_time() {
        let local = local_date_time(Some("2026-11-10T11:24:00Z"));
        assert_eq!(localize("read at 2026-11-10T11:24:00Z, waiting"), format!("read at {local}, waiting"));
        assert_eq!(localize("Tier T2 used"), "Tier T2 used");
    }

    #[test]
    fn prices_keep_their_decimals() {
        assert_eq!(price(3.0), "$3.00");
        assert_eq!(price(0.8), "$0.80");
        assert_eq!(price(0.075), "$0.075");
    }

    #[test]
    fn cost_rules() {
        assert_eq!(cost(0.0, 0.0, 5, 5, true).text, "no price");
        assert_eq!(cost(0.0, 0.0, 0, 0, true).text, "$0.00");
        // The estimate already includes the reported cost: never added up.
        assert_eq!(cost(2.0, 5.0, 3, 0, true).text, "$5.00");
        assert_eq!(cost(2.0, 5.0, 3, 0, false).text, "$2.00");
        assert_eq!(cost(0.0, 5.0, 3, 0, false).text, DASH);
        assert_eq!(cost(0.0, 5.0, 3, 1, true).hint.as_deref(), Some("1 request has no known price"));
    }

    #[test]
    fn activity_never_implies_a_read_that_did_not_happen() {
        let ts = Some("2026-12-27T11:56:00Z");
        assert_eq!(activity(IntegrationState::Active, ts, ts, now()), "Last read 4 min ago");
        assert_eq!(activity(IntegrationState::NotDetected, None, ts, now()), "Last checked 4 min ago");
        assert_eq!(activity(IntegrationState::Error, None, ts, now()), "Not read yet");
        assert_eq!(activity(IntegrationState::Disabled, ts, ts, now()), "Not checked while switched off");
    }
}
