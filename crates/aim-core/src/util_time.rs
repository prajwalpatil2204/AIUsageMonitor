//! Time helpers. All timestamps inside the application are stored as RFC3339
//! strings in UTC; conversion to the user's local timezone happens only at the
//! very edge (the interface).

use chrono::{DateTime, NaiveDate, SecondsFormat, TimeZone, Utc};

/// Current time as an RFC3339 UTC string with second precision.
pub fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Parses RFC3339 / ISO-8601 timestamps, accepting a few common variations.
pub fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = DateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S%.f%z") {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(Utc.from_utc_datetime(&naive));
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return Some(Utc.from_utc_datetime(&naive));
    }
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).map(|n| Utc.from_utc_datetime(&n));
    }
    None
}

/// Unix seconds (as used by Codex `resets_at`) to RFC3339 UTC.
pub fn from_unix_secs(secs: i64) -> Option<String> {
    Utc.timestamp_opt(secs, 0)
        .single()
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Unix milliseconds (as used by OpenCode) to RFC3339 UTC.
pub fn from_unix_millis(ms: i64) -> Option<String> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Normalises any accepted input into an RFC3339 UTC string.
pub fn normalize_ts(s: &str) -> Option<String> {
    parse_ts(s).map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Age of a timestamp in seconds (positive = in the past).
pub fn age_secs(ts: &str, now: DateTime<Utc>) -> Option<i64> {
    parse_ts(ts).map(|t| (now - t).num_seconds())
}

/// True when a reset timestamp has already passed.
pub fn reset_has_passed(resets_at: &str, now: DateTime<Utc>) -> bool {
    match parse_ts(resets_at) {
        Some(t) => t <= now,
        None => false,
    }
}

/// Remaining seconds until `resets_at` (0 when in the past, None when unknown).
pub fn seconds_until(resets_at: &str, now: DateTime<Utc>) -> Option<i64> {
    parse_ts(resets_at).map(|t| (t - now).num_seconds().max(0))
}

/// Formats a duration in seconds as a compact human countdown, e.g. `2d 4h`,
/// `3h 12m`, `8m`, `<1m`.
pub fn human_countdown(seconds: i64) -> String {
    if seconds <= 0 {
        return "now".to_string();
    }
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3600;
    let mins = (seconds % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        "<1m".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_and_variants() {
        assert!(parse_ts("2026-12-25T10:00:00Z").is_some());
        assert!(parse_ts("2026-12-25T10:00:00.123Z").is_some());
        assert!(parse_ts("2026-12-25T10:00:00+05:30").is_some());
        assert!(parse_ts("2026-12-25 10:00:00").is_some());
        assert!(parse_ts("2026-12-25").is_some());
        assert!(parse_ts("").is_none());
        assert!(parse_ts("not a date").is_none());
    }

    #[test]
    fn normalizes_to_utc() {
        assert_eq!(normalize_ts("2026-12-25T15:30:00+05:30").unwrap(), "2026-12-25T10:00:00Z");
    }

    #[test]
    fn converts_unix_times() {
        assert_eq!(from_unix_secs(0).unwrap(), "1970-01-01T00:00:00Z");
        assert_eq!(from_unix_millis(1_700_000_000_000).unwrap(), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn reset_detection() {
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        assert!(reset_has_passed("2026-12-25T11:00:00Z", now));
        assert!(!reset_has_passed("2026-12-25T13:00:00Z", now));
        assert_eq!(seconds_until("2026-12-25T13:00:00Z", now), Some(3600));
        assert_eq!(seconds_until("2026-12-25T10:00:00Z", now), Some(0));
    }

    #[test]
    fn countdown() {
        assert_eq!(human_countdown(0), "now");
        assert_eq!(human_countdown(30), "<1m");
        assert_eq!(human_countdown(600), "10m");
        assert_eq!(human_countdown(3 * 3600 + 12 * 60), "3h 12m");
        assert_eq!(human_countdown(2 * 86_400 + 4 * 3600), "2d 4h");
    }
}
