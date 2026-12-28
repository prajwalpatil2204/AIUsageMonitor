//! Estimates from the recent pace whether a limit runs out before it resets.
//!
//! Only percentages the provider reported are used. The result is always shown
//! as an estimate, next to the reported number and never instead of it.

use super::EvaluatedQuota;
use crate::db::repo::queries::{window_readings, QuotaReading};
use crate::db::Database;
use crate::error::Result;
use crate::types::*;
use crate::util_time::parse_ts;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Forecast {
    /// RFC3339 UTC timestamp.
    RunsOut { at: String },
    LastsUntilReset,
}

/// The pace is measured over this part of a window: a day of a weekly limit, so
/// that the night counts too.
const LOOKBACK_PART: i32 = 7;
const MIN_LOOKBACK: Duration = Duration::hours(1);
/// Part of the lookback a new window must have lasted before it says anything.
const MIN_ELAPSED_PART: i32 = 4;
/// Providers report whole percents, so a smaller rise says little about the pace.
const MIN_RISE: f64 = 2.0;
/// Providers name the same reset with a few seconds of difference.
const RESET_JITTER: Duration = Duration::minutes(10);

/// Adds the estimate to every limit that has a current, reported percentage.
pub fn add_forecasts<'a>(
    db: &Database,
    quotas: impl IntoIterator<Item = &'a mut EvaluatedQuota>,
    now: DateTime<Utc>,
) -> Result<()> {
    for quota in quotas {
        if let Some(window) = Window::of(&quota.record, now) {
            let readings = window_readings(db, &quota.record, window.start)?;
            quota.forecast = window.forecast(&readings, now);
        }
    }
    Ok(())
}

/// A limit that is running now.
struct Window {
    start: DateTime<Utc>,
    resets_at: DateTime<Utc>,
    lookback: Duration,
    used: f64,
}

impl Window {
    fn of(q: &QuotaRecord, now: DateTime<Utc>) -> Option<Window> {
        if q.availability != Availability::Available || q.source != QuotaSource::ProviderReported {
            return None;
        }
        let used = q.used_percent.filter(|used| *used < 100.0)?;
        let resets_at = q.resets_at.as_deref().and_then(parse_ts).filter(|at| *at > now)?;
        let minutes = q.window_minutes.or(match q.window_type {
            WindowType::FiveHour => Some(5 * 60),
            WindowType::Daily => Some(24 * 60),
            WindowType::Weekly => Some(7 * 24 * 60),
            WindowType::Monthly => Some(30 * 24 * 60),
            _ => None,
        })?;
        let length = Duration::try_minutes(minutes)?;
        let start = resets_at.checked_sub_signed(length)?;
        Some(Window { start, resets_at, lookback: (length / LOOKBACK_PART).max(MIN_LOOKBACK), used })
    }

    fn forecast(&self, readings: &[QuotaReading], now: DateTime<Utc>) -> Option<Forecast> {
        let from = self.start.max(now - self.lookback);
        let elapsed = now - from;
        if elapsed < self.lookback / MIN_ELAPSED_PART {
            return None;
        }
        let rise = self.used - self.used_at(from, readings, now);
        let measured = rise >= MIN_RISE;
        // Rounding can hide up to one percent.
        let rise = if measured { rise } else { rise.max(0.0) + 1.0 };
        let seconds_left = (100.0 - self.used) / rise * elapsed.num_seconds() as f64;
        if seconds_left >= (self.resets_at - now).num_seconds() as f64 {
            return Some(Forecast::LastsUntilReset);
        }
        let at = now + Duration::seconds(seconds_left as i64);
        measured.then(|| Forecast::RunsOut { at: at.to_rfc3339_opts(SecondsFormat::Secs, true) })
    }

    /// The percentage at `from`, on a straight line between the readings around
    /// it. A window starts at 0%, and nothing was used since the last reading.
    fn used_at(&self, from: DateTime<Utc>, readings: &[QuotaReading], now: DateTime<Utc>) -> f64 {
        let mut before = (self.start, 0.0);
        let known = readings
            .iter()
            .filter(|r| (r.resets_at - self.resets_at).abs() <= RESET_JITTER)
            .filter(|r| r.at > self.start && r.at < now)
            .map(|r| (r.at, r.used_percent));
        for (at, used) in known.chain([(now, self.used)]) {
            if at >= from {
                let seconds = |from: DateTime<Utc>, to: DateTime<Utc>| (to - from).num_milliseconds() as f64 / 1000.0;
                let share = seconds(before.0, from) / seconds(before.0, at);
                return before.1 + (used - before.1) * share;
            }
            before = (at, used);
        }
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo::{ensure_provider, insert_quota_snapshot};
    use crate::quota::evaluate_record;

    fn at(text: &str) -> DateTime<Utc> {
        parse_ts(&format!("2026-12-{text}:00Z")).unwrap()
    }

    /// A limit read at `observed`, with 5 hours or a week between resets.
    fn limit(weekly: bool, used: f64, resets_at: &str, observed: &str) -> QuotaRecord {
        let time = |text| at(text).to_rfc3339_opts(SecondsFormat::Secs, true);
        QuotaRecord {
            provider_id: ProviderId::new(ProviderId::CLAUDE),
            provider_name: "Claude Code".into(),
            account_id: None,
            plan: None,
            tool_id: Some(ToolId::new(ToolId::CLAUDE_CODE)),
            model_id: Some("claude-opus-5-6".into()),
            label: "Limit".into(),
            window_type: if weekly { WindowType::Weekly } else { WindowType::FiveHour },
            window_minutes: None,
            used_percent: Some(used),
            remaining_percent: Some(100.0 - used),
            resets_at: Some(time(resets_at)),
            collected_at: time(observed),
            observed_at: Some(time(observed)),
            source: QuotaSource::ProviderReported,
            availability: Availability::Available,
            freshness: DataFreshness::Fresh,
            detail: None,
        }
    }

    fn forecast(record: &QuotaRecord, readings: &[(&str, f64)], now: &str) -> Option<Forecast> {
        let window = Window::of(record, at(now))?;
        let readings: Vec<QuotaReading> = readings
            .iter()
            .map(|(time, used)| QuotaReading { at: at(time), used_percent: *used, resets_at: window.resets_at })
            .collect();
        window.forecast(&readings, at(now))
    }

    fn runs_out(time: &str) -> Option<Forecast> {
        Some(Forecast::RunsOut { at: at(time).to_rfc3339_opts(SecondsFormat::Secs, true) })
    }

    #[test]
    fn a_fast_pace_runs_out_and_a_slow_one_lasts() {
        // 20% in the last hour, and 40% are left.
        let now = limit(false, 60.0, "27T15:00", "27T12:00");
        assert_eq!(forecast(&now, &[("27T10:30", 10.0), ("27T11:00", 40.0)], "27T12:00"), runs_out("27T14:00"));
        // 5% in the last hour.
        assert_eq!(forecast(&now, &[("27T11:00", 55.0)], "27T12:00"), Some(Forecast::LastsUntilReset));
    }

    #[test]
    fn a_pause_slows_the_pace_down() {
        let readings = [("27T11:00", 40.0), ("27T11:30", 80.0)];
        let q = limit(false, 80.0, "27T15:00", "27T11:30");
        assert_eq!(forecast(&q, &readings, "27T11:30"), runs_out("27T11:50"));
        // Half an hour later the last hour holds the same 40%.
        assert_eq!(forecast(&q, &readings, "27T12:00"), runs_out("27T12:30"));
        assert_eq!(forecast(&q, &readings, "27T12:30"), Some(Forecast::LastsUntilReset));
    }

    #[test]
    fn a_new_window_starts_at_zero_and_needs_some_time() {
        let q = limit(false, 50.0, "27T15:00", "27T10:30");
        assert_eq!(forecast(&q, &[], "27T10:10"), None);
        assert_eq!(forecast(&q, &[], "27T10:30"), runs_out("27T11:00"));
    }

    #[test]
    fn a_weekly_limit_is_measured_over_a_day() {
        // 24% in a day, however fast the last hour was.
        let q = limit(true, 64.0, "30T12:00", "27T12:00");
        let readings = [("26T12:00", 40.0), ("27T11:00", 50.0)];
        assert_eq!(forecast(&q, &readings, "27T12:00"), runs_out("29T00:00"));
    }

    #[test]
    fn a_tiny_rise_never_predicts_the_end() {
        let q = limit(false, 97.0, "27T15:00", "27T12:00");
        // One percent more per hour would last exactly until the reset.
        assert_eq!(forecast(&q, &[("27T11:00", 97.0)], "27T12:00"), Some(Forecast::LastsUntilReset));
        assert_eq!(forecast(&q, &[("27T11:00", 96.0)], "27T12:00"), None);
    }

    #[test]
    fn only_a_current_reported_percentage_is_used() {
        let q = limit(false, 60.0, "27T15:00", "27T12:00");
        let changes: [fn(&mut QuotaRecord); 7] = [
            |q| q.availability = Availability::Stale,
            |q| q.availability = Availability::Reset,
            |q| q.source = QuotaSource::LocallyEstimated,
            |q| q.used_percent = None,
            |q| q.used_percent = Some(100.0),
            |q| q.resets_at = None,
            |q| q.window_minutes = Some(i64::MAX),
        ];
        assert!(forecast(&q, &[], "27T12:00").is_some());
        for (i, change) in changes.iter().enumerate() {
            let mut q = q.clone();
            change(&mut q);
            assert_eq!(forecast(&q, &[], "27T12:00"), None, "change {i}");
        }
    }

    #[test]
    fn stored_readings_of_earlier_windows_do_not_count() {
        let db = Database::open_in_memory().unwrap();
        ensure_provider(&db, ProviderId::CLAUDE, "Claude Code", "subscription").unwrap();
        for (used, resets_at, observed) in [
            (90.0, "27T10:00", "27T09:50"),
            (40.0, "27T15:00", "27T11:00"),
            (60.0, "27T15:01", "27T12:00"),
        ] {
            insert_quota_snapshot(&db, &limit(false, used, resets_at, observed)).unwrap();
        }
        let stored = crate::db::repo::queries::latest_quotas(&db).unwrap();
        let mut quotas: Vec<EvaluatedQuota> =
            stored.into_iter().map(|q| evaluate_record(q, at("27T12:00"), 1800)).collect();
        add_forecasts(&db, &mut quotas, at("27T12:00")).unwrap();
        assert_eq!(quotas.len(), 1);
        assert_eq!(quotas[0].forecast, runs_out("27T14:00"));
    }
}
