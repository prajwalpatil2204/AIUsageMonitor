//! Alerts about how much was used: an unusual day, and a summary of last week.

use super::PendingNotification;
use crate::db::repo::queries::{self, UsageFilter};
use crate::db::Database;
use crate::error::Result;
use crate::settings::NotificationSettings;
use crate::types::AlertKind;
use crate::usage::short_tokens;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveTime, SecondsFormat, TimeDelta, TimeZone, Timelike, Utc};

/// A day is unusual when it has this many times the tokens of a usual day.
const UNUSUAL_FACTOR: i64 = 3;
const COMPARED_DAYS: u64 = 14;
/// With fewer days of use there is no "usual" yet.
const MIN_ACTIVE_DAYS: usize = 5;
/// The summary comes on Monday morning, or a little later if the PC was off.
const SUMMARY_HOUR: u32 = 9;
const SUMMARY_DAYS: u32 = 3;

pub fn usage_notifications(
    db: &Database,
    settings: &NotificationSettings,
    now: DateTime<Local>,
) -> Result<Vec<PendingNotification>> {
    let mut out = Vec::new();
    if settings.enabled && settings.notify_on_unusual_use {
        out.extend(unusual_day(db, now)?);
    }
    if settings.enabled && settings.notify_weekly_summary {
        out.extend(last_week(db, now)?);
    }
    Ok(out)
}

/// Start of a local day, as saved with the usage.
fn midnight(day: NaiveDate) -> DateTime<Utc> {
    let naive = day.and_time(NaiveTime::MIN);
    Local.from_local_datetime(&naive).earliest().map_or_else(|| naive.and_utc(), |local| local.with_timezone(&Utc))
}

fn iso(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn note(kind: AlertKind, day: NaiveDate, title: String, body: String) -> PendingNotification {
    PendingNotification {
        dedupe_key: format!("{}|{day}", kind.as_str()),
        provider_id: None,
        kind,
        threshold: None,
        title,
        body,
    }
}

/// Tokens of a usual day, if `today` is far above it and above every other day.
fn usual_if_exceeded(today: i64, mut earlier: Vec<i64>) -> Option<i64> {
    earlier.retain(|tokens| *tokens > 0);
    earlier.sort_unstable();
    if earlier.len() < MIN_ACTIVE_DAYS {
        return None;
    }
    let (usual, most) = (earlier[earlier.len() / 2], *earlier.last()?);
    (today > most && today / UNUSUAL_FACTOR >= usual).then_some(usual)
}

fn unusual_day(db: &Database, now: DateTime<Local>) -> Result<Option<PendingNotification>> {
    let today = now.date_naive();
    let filter = UsageFilter { from: Some(iso(midnight(today - Days::new(COMPARED_DAYS)))), ..Default::default() };
    let name = today.to_string();
    let (current, earlier): (Vec<_>, Vec<_>) =
        queries::usage_series(db, &filter, "day")?.into_iter().partition(|day| day.bucket == name);
    let used: i64 = current.iter().map(|day| day.total_tokens).sum();
    Ok(usual_if_exceeded(used, earlier.iter().map(|day| day.total_tokens).collect()).map(|usual| {
        let body = format!("{} so far. A usual day has about {}.", short_tokens(used), short_tokens(usual));
        note(AlertKind::UnusualUse, today, "Far more tokens than usual today".into(), body)
    }))
}

fn last_week(db: &Database, now: DateTime<Local>) -> Result<Option<PendingNotification>> {
    let days_in = now.weekday().num_days_from_monday();
    if days_in >= SUMMARY_DAYS || now.hour() < SUMMARY_HOUR {
        return Ok(None);
    }
    let monday = now.date_naive() - Days::new(days_in.into());
    let week_until = |end: NaiveDate| UsageFilter {
        from: Some(iso(midnight(end - Days::new(7)))),
        to: Some(iso(midnight(end) - TimeDelta::seconds(1))),
        ..Default::default()
    };
    let week = week_until(monday);
    let used = queries::usage_totals(db, &week)?;
    if used.total_tokens == 0 {
        return Ok(None);
    }
    let mut body = format!("{} request{}.", used.requests, if used.requests == 1 { "" } else { "s" });
    if let Some(model) = queries::usage_by_model(db, &week)?.first() {
        let share = model.total_tokens as f64 / used.total_tokens as f64 * 100.0;
        body.push_str(&format!(" Most used: {} ({share:.0}%).", model.display_name));
    }
    let before = queries::usage_totals(db, &week_until(monday - Days::new(7)))?.total_tokens;
    if before > 0 {
        let change = (used.total_tokens - before) as f64 / before as f64 * 100.0;
        let word = if change < 0.0 { "less" } else { "more" };
        body.push_str(&format!(" {:.0}% {word} than the week before.", change.abs()));
    }
    let title = format!("Last week: {} tokens", short_tokens(used.total_tokens));
    Ok(Some(note(AlertKind::WeeklySummary, monday, title, body)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo;
    use crate::types::*;

    /// A Monday morning.
    fn monday() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 28, 10, 0, 0).unwrap()
    }

    /// Requests of the given number of days ago, with their tokens.
    fn database(used: &[(u64, i64)]) -> Database {
        let db = Database::open_in_memory().unwrap();
        repo::ensure_provider(&db, "anthropic", "Anthropic", "subscription").unwrap();
        for (days_ago, tokens) in used {
            let record = UsageRecord {
                dedupe_key: format!("day-{days_ago}"),
                tool_id: ToolId::new("claude-code"),
                provider_id: ProviderId::new("anthropic"),
                model_id: "claude-opus-4-5".into(),
                model_display_name: "Claude Opus 4.5".into(),
                session_id: None,
                request_id: None,
                project: None,
                timestamp: iso((monday() - Days::new(*days_ago)).with_timezone(&Utc)),
                tokens: TokenCounts { input: *tokens, ..Default::default() },
                reported_cost_usd: None,
                estimated_cost_usd: None,
                via_tool_id: None,
                cost_source: QuotaSource::ApiEquivalentCost,
            };
            repo::insert_usage_record_counted(&db, &record).unwrap();
        }
        db
    }

    #[test]
    fn a_day_far_above_the_others_is_unusual() {
        assert_eq!(usual_if_exceeded(300, vec![100, 0, 90, 110, 100, 120]), Some(100));
        assert_eq!(usual_if_exceeded(299, vec![100, 90, 110, 100, 120]), None, "not far enough");
        assert_eq!(usual_if_exceeded(300, vec![100, 90, 110, 100, 400]), None, "there was a bigger day");
        assert_eq!(usual_if_exceeded(300, vec![100, 0, 0, 100, 100, 100]), None, "too few days");

        let mut used: Vec<(u64, i64)> = (1..=6).map(|day| (day, 2_000)).collect();
        used.push((0, 9_000));
        let alert = unusual_day(&database(&used), monday()).unwrap().unwrap();
        assert_eq!(alert.body, "9.0K so far. A usual day has about 2.0K.");
        assert_eq!(alert.dedupe_key, "unusual-use|2026-12-28");
    }

    #[test]
    fn the_last_week_is_summed_up_once() {
        let db = database(&[(0, 50), (1, 2_000), (7, 1_000), (8, 1_500), (15, 9_000)]);
        let alert = last_week(&db, monday()).unwrap().unwrap();
        assert_eq!(alert.title, "Last week: 3.0K tokens");
        assert!(alert.body.starts_with("2 requests. Most used: "), "{}", alert.body);
        assert!(alert.body.ends_with(" (100%). 100% more than the week before."), "{}", alert.body);
        let tuesday = last_week(&db, monday() + Days::new(1)).unwrap().unwrap();
        assert_eq!(tuesday.dedupe_key, alert.dedupe_key, "the same week");
        assert!(last_week(&db, monday() + Days::new(3)).unwrap().is_none(), "too late in the week");
        assert!(last_week(&db, monday() - TimeDelta::hours(2)).unwrap().is_none(), "too early in the morning");
        assert!(last_week(&database(&[(0, 50)]), monday()).unwrap().is_none(), "nothing was used");
    }

    #[test]
    fn both_can_be_switched_off() {
        let db = database(&[(1, 2_000)]);
        let mut settings = NotificationSettings::default();
        assert_eq!(usage_notifications(&db, &settings, monday()).unwrap().len(), 1);
        settings.notify_weekly_summary = false;
        assert!(usage_notifications(&db, &settings, monday()).unwrap().is_empty());
    }
}