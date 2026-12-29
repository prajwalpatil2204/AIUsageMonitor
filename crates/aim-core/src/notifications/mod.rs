//! Notification / alert engine.
//!
//! Produces notification events from quota observations, integration state
//! changes and collection failures. Duplicate suppression is done with a stable
//! `dedupe_key` per event, enforced by a UNIQUE constraint in
//! `notification_history`, so the same threshold can never fire twice for the
//! same window.
//!
//! The engine itself is pure and unit-tested; delivery (Windows toast) happens
//! in the desktop layer, which also marks the notification as delivered.

mod usage;

pub use usage::usage_notifications;

use crate::db::repo::ResetEvent;
use crate::db::Database;
use crate::error::Result;
use crate::quota::{EvaluatedQuota, Forecast};
use crate::settings::NotificationSettings;
use crate::types::*;
use crate::util_time::{human_countdown, now_utc, parse_ts};
use chrono::{DateTime, DurationRound, Local, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingNotification {
    pub dedupe_key: String,
    pub provider_id: Option<String>,
    pub kind: AlertKind,
    pub threshold: Option<f64>,
    pub title: String,
    pub body: String,
}

/// One period identifier for a quota window, used to scope threshold alerts so
/// they fire once per window period (not once per poll).
fn window_period_key(q: &QuotaRecord) -> String {
    match &q.resets_at {
        Some(r) => r.clone(),
        None => q.observed_at.clone().or_else(|| Some(q.collected_at.clone())).unwrap_or_default(),
    }
}

/// Evaluates quota thresholds and produces threshold notifications.
pub fn threshold_notifications(
    quotas: &[EvaluatedQuota],
    settings: &NotificationSettings,
    provider_name: &dyn Fn(&str) -> String,
) -> Vec<PendingNotification> {
    if !settings.enabled || settings.thresholds.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for evaluated in quotas {
        let q = &evaluated.record;
        // Only real, current numbers may trigger a threshold alert.
        let Some(used) = q.clamped_used() else { continue };
        if !matches!(q.availability, Availability::Available | Availability::Stale) {
            continue;
        }
        if !matches!(q.source, QuotaSource::ProviderReported | QuotaSource::LocallyEstimated) {
            continue;
        }
        let provider = q.provider_id.as_str();
        let name = provider_name(provider);
        let period = window_period_key(q);
        // Only the highest crossed threshold: a jump from 0% to 100% is one
        // alert, not one per configured threshold.
        let crossed = settings
            .thresholds
            .iter()
            .filter(|threshold| used + f64::EPSILON >= **threshold)
            .max_by(|a, b| a.total_cmp(b));
        if let Some(threshold) = crossed {
            out.push(PendingNotification {
                dedupe_key: format!("{provider}|{}|threshold|{}|{}", q.label, threshold_key(*threshold), period),
                provider_id: Some(provider.to_string()),
                kind: AlertKind::Threshold,
                threshold: Some(*threshold),
                title: format!("{name}: {} {}% used", q.label, used.round()),
                body: format!(
                    "{}% left{}.",
                    (100.0 - used).round(),
                    q.resets_at
                        .as_deref()
                        .and_then(crate::util_time::parse_ts)
                        .map(|t| format!(", resets on {}", t.with_timezone(&chrono::Local).format("%-d %b at %-I:%M %p")))
                        .unwrap_or_default()
                ),
            });
        }
    }
    out
}

fn threshold_key(t: f64) -> String {
    if (t.fract()).abs() < f64::EPSILON {
        format!("{}", t as i64)
    } else {
        format!("{t:.1}")
    }
}

/// Below this share a limit has room, and the pace often changes until it is
/// reached. Each limit is announced once, so it must not be too early.
const RUN_OUT_MIN_USED: f64 = 50.0;
/// Running out shortly before the reset does not matter: this part of the time
/// until the reset.
const RUN_OUT_MIN_GAP_PART: i32 = 10;

/// Warns about limits that probably run out before they reset.
pub fn run_out_notifications(
    quotas: &[EvaluatedQuota],
    settings: &NotificationSettings,
    provider_name: &dyn Fn(&str) -> String,
    now: DateTime<Utc>,
) -> Vec<PendingNotification> {
    if !settings.enabled || !settings.notify_on_run_out {
        return Vec::new();
    }
    let warning = |evaluated: &EvaluatedQuota| {
        let q = &evaluated.record;
        let Some(Forecast::RunsOut { at }) = &evaluated.forecast else { return None };
        let used = q.clamped_used().filter(|used| *used >= RUN_OUT_MIN_USED)?;
        let (runs_out, resets) = (parse_ts(at)?, parse_ts(q.resets_at.as_deref()?)?);
        let gap = resets - runs_out;
        if gap < (resets - now) / RUN_OUT_MIN_GAP_PART {
            return None;
        }
        let local = runs_out.with_timezone(&Local);
        let today = local.date_naive() == now.with_timezone(&Local).date_naive();
        let time = local.format(if today { "at %-I:%M %p" } else { "on %-d %b at %-I:%M %p" });
        // Providers name the same reset with a few seconds of difference.
        let period = resets.duration_round(TimeDelta::hours(1)).unwrap_or(resets).to_rfc3339();
        let provider = q.provider_id.as_str();
        Some(PendingNotification {
            dedupe_key: format!("{provider}|{}|{}|runs-out|{period}", q.label, q.model_id.as_deref().unwrap_or_default()),
            provider_id: Some(provider.to_string()),
            kind: AlertKind::RunsOut,
            threshold: None,
            title: format!("{}: {} may run out {time}", provider_name(provider), q.label),
            body: format!(
                "{}% used. At your recent pace it runs out {} before it resets.",
                used.round(),
                human_countdown(gap.num_seconds())
            ),
        })
    };
    quotas.iter().filter_map(warning).collect()
}

/// Notifications for detected quota resets.
pub fn reset_notifications(resets: &[ResetEvent], settings: &NotificationSettings, provider_name: &dyn Fn(&str) -> String) -> Vec<PendingNotification> {
    if !settings.enabled || !settings.notify_on_reset {
        return Vec::new();
    }
    resets
        .iter()
        .map(|r| PendingNotification {
            dedupe_key: format!("{}|{}|reset|{}", r.provider_id, r.label, r.new_resets_at.clone().unwrap_or_else(now_utc)),
            provider_id: Some(r.provider_id.clone()),
            kind: AlertKind::QuotaReset,
            threshold: None,
            title: format!("{} reset", provider_name(&r.provider_id)),
            body: match r.used_before {
                Some(before) => format!("Your {} window reset (it was at {}% used).", r.label, before.round()),
                None => format!("Your {} window reset.", r.label),
            },
        })
        .collect()
}

/// Notification for a provider that stopped being available.
pub fn disconnect_notification(provider_id: &str, was_active: bool, is_available: bool, settings: &NotificationSettings, provider_name: &dyn Fn(&str) -> String) -> Option<PendingNotification> {
    if !settings.enabled || !settings.notify_on_disconnect {
        return None;
    }
    if !was_active || is_available {
        return None;
    }
    let name = provider_name(provider_id);
    Some(PendingNotification {
        dedupe_key: format!("{provider_id}|disconnected|{}", chrono::Utc::now().format("%Y-%m-%d")),
        provider_id: Some(provider_id.to_string()),
        kind: AlertKind::ProviderDisconnected,
        threshold: None,
        title: format!("{name} disconnected"),
        body: format!("TokenPulse can no longer read usage data from {name}. Existing history is kept."),
    })
}

/// Notification for a collection failure, rate-limited by the configured
/// cooldown so a permanently broken integration cannot spam the user.
pub fn failure_notification(
    db: &Database,
    provider_id: &str,
    error: &str,
    settings: &NotificationSettings,
    provider_name: &dyn Fn(&str) -> String,
) -> Option<PendingNotification> {
    if !settings.enabled || !settings.notify_on_collection_failure {
        return None;
    }
    let name = provider_name(provider_id);
    let recent = crate::db::repo::queries::recent_notifications(db, 50).ok()?;
    let cutoff = chrono::Utc::now() - chrono::Duration::minutes(settings.cooldown_minutes);
    let already = recent.iter().any(|n| {
        n.provider_id.as_deref() == Some(provider_id)
            && n.kind == "collection-failure"
            && crate::util_time::parse_ts(&n.created_at).map(|t| t > cutoff).unwrap_or(false)
    });
    if already {
        return None;
    }
    Some(PendingNotification {
        dedupe_key: format!("{provider_id}|failure|{}", chrono::Utc::now().format("%Y-%m-%dT%H")),
        provider_id: Some(provider_id.to_string()),
        kind: AlertKind::CollectionFailure,
        threshold: None,
        title: format!("{name}: collection failed"),
        body: crate::security::redact(error),
    })
}

/// Notification for stale quota data.
pub fn stale_notification(quotas: &[EvaluatedQuota], settings: &NotificationSettings, provider_name: &dyn Fn(&str) -> String) -> Vec<PendingNotification> {
    if !settings.enabled || !settings.notify_on_stale_data {
        return Vec::new();
    }
    quotas
        .iter()
        .filter(|q| q.record.availability == Availability::Stale)
        .map(|q| {
            let provider = q.record.provider_id.as_str().to_string();
            let age_min = q.observation_age_secs.or(q.collection_age_secs).unwrap_or(0) / 60;
            PendingNotification {
                dedupe_key: format!("{provider}|{}|stale|{}", q.record.label, chrono::Utc::now().format("%Y-%m-%dT%H")),
                provider_id: Some(provider.clone()),
                kind: AlertKind::StaleData,
                threshold: None,
                title: format!("{}: stale quota data", provider_name(&provider)),
                body: format!("The last reading for {} is {age_min} minutes old.", q.record.label),
            }
        })
        .collect()
}

/// Stores the pending notifications, dropping duplicates, and returns the ones
/// that are genuinely new (to be delivered to the user).
pub fn persist_new(db: &Database, pending: Vec<PendingNotification>) -> Result<Vec<PendingNotification>> {
    let mut new_ones = Vec::new();
    for n in pending {
        if crate::db::repo::record_notification(db, &n.dedupe_key, n.provider_id.as_deref(), n.kind, n.threshold, &n.title, &n.body)? {
            new_ones.push(n);
        }
    }
    Ok(new_ones)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::evaluate_record;
    use chrono::TimeZone;

    fn quota(provider: &str, label: &str, used: f64, resets: Option<&str>) -> EvaluatedQuota {
        let record = QuotaRecord {
            provider_id: ProviderId::new(provider),
            provider_name: crate::models::provider_display_name(provider),
            account_id: None,
            plan: None,
            tool_id: None,
            model_id: None,
            label: label.into(),
            window_type: WindowType::FiveHour,
            window_minutes: Some(300),
            used_percent: Some(used),
            remaining_percent: Some(100.0 - used),
            resets_at: resets.map(|s| s.to_string()),
            collected_at: "2026-12-25T11:59:00Z".into(),
            observed_at: Some("2026-12-25T11:59:00Z".into()),
            source: QuotaSource::ProviderReported,
            availability: Availability::Available,
            freshness: DataFreshness::Fresh,
            detail: None,
        };
        evaluate_record(record, Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap(), 1800)
    }

    fn names() -> impl Fn(&str) -> String {
        |p: &str| crate::models::provider_display_name(p)
    }

    #[test]
    fn one_alert_for_the_highest_crossed_threshold() {
        let settings = NotificationSettings::default();
        let q = vec![quota("anthropic", "5-hour limit", 80.0, Some("2026-12-25T14:00:00Z"))];
        let n = threshold_notifications(&q, &settings, &names());
        let thresholds: Vec<f64> = n.iter().filter_map(|x| x.threshold).collect();
        assert_eq!(thresholds, vec![75.0]);
        assert_eq!(n[0].title, "Anthropic: 5-hour limit 80% used");
        assert!(n[0].body.starts_with("20% left, resets on "), "body was: {}", n[0].body);
    }

    #[test]
    fn a_limit_that_runs_out_early_is_announced_once() {
        let settings = NotificationSettings::default();
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let warnings = |used: f64, runs_out: &str, resets: &str| {
            let mut q = quota("anthropic", "5-hour limit", used, Some(resets));
            q.forecast = Some(Forecast::RunsOut { at: runs_out.into() });
            run_out_notifications(&[q], &settings, &names(), now)
        };
        let first = warnings(60.0, "2026-12-25T13:10:00Z", "2026-12-25T14:00:00Z");
        assert_eq!(first[0].body, "60% used. At your recent pace it runs out 50m before it resets.");
        assert!(first[0].title.starts_with("Anthropic: 5-hour limit may run out "), "{}", first[0].title);
        let later = warnings(70.0, "2026-12-25T13:00:00Z", "2026-12-25T13:59:57Z");
        assert_eq!(first[0].dedupe_key, later[0].dedupe_key, "the same reset");
        assert!(warnings(40.0, "2026-12-25T13:10:00Z", "2026-12-25T14:00:00Z").is_empty(), "still enough room");
        assert!(warnings(60.0, "2026-12-25T13:55:00Z", "2026-12-25T14:00:00Z").is_empty(), "just before the reset");
    }

    #[test]
    fn a_limit_that_lasts_is_not_announced() {
        let mut q = quota("anthropic", "5-hour limit", 80.0, Some("2026-12-25T14:00:00Z"));
        q.forecast = Some(Forecast::LastsUntilReset);
        assert!(run_out_notifications(&[q], &NotificationSettings::default(), &names(), Utc::now()).is_empty());
    }

    #[test]
    fn below_first_threshold_is_silent() {
        let settings = NotificationSettings::default();
        let q = vec![quota("anthropic", "5-hour limit", 12.0, None)];
        assert!(threshold_notifications(&q, &settings, &names()).is_empty());
    }

    #[test]
    fn disabled_notifications_produce_nothing() {
        let mut settings = NotificationSettings::default();
        settings.enabled = false;
        let q = vec![quota("anthropic", "5-hour limit", 99.0, None)];
        assert!(threshold_notifications(&q, &settings, &names()).is_empty());
    }

    #[test]
    fn unavailable_quota_never_alerts() {
        let settings = NotificationSettings::default();
        let mut q = quota("cursor", "Monthly", 99.0, None);
        q.record.source = QuotaSource::Unavailable;
        assert!(threshold_notifications(&[q], &settings, &names()).is_empty());
    }

    #[test]
    fn dedupe_keys_are_stable_per_window_period() {
        let settings = NotificationSettings::default();
        let q1 = vec![quota("openai-codex", "5-hour limit", 91.0, Some("2026-12-25T14:00:00Z"))];
        let q2 = vec![quota("openai-codex", "5-hour limit", 92.0, Some("2026-12-25T14:00:00Z"))];
        let a = threshold_notifications(&q1, &settings, &names());
        let b = threshold_notifications(&q2, &settings, &names());
        assert_eq!(a[0].dedupe_key, b[0].dedupe_key, "same window period -> same key -> no duplicate");
        // new window period -> new key -> may alert again
        let q3 = vec![quota("openai-codex", "5-hour limit", 91.0, Some("2026-12-25T19:00:00Z"))];
        let c = threshold_notifications(&q3, &settings, &names());
        assert_ne!(a[0].dedupe_key, c[0].dedupe_key);
    }

    #[test]
    fn persist_new_drops_duplicates() {
        let db = Database::open_in_memory().unwrap();
        let settings = NotificationSettings::default();
        let q = vec![quota("anthropic", "Weekly", 96.0, Some("2026-12-30T00:00:00Z"))];
        let first = threshold_notifications(&q, &settings, &names());
        let stored = persist_new(&db, first.clone()).unwrap();
        assert_eq!(stored.len(), first.len());
        let again = persist_new(&db, first).unwrap();
        assert!(again.is_empty(), "second identical evaluation stores nothing new");
    }

    #[test]
    fn reset_notifications_respect_settings() {
        let resets = vec![ResetEvent {
            window_id: "w".into(),
            provider_id: "openai-codex".into(),
            label: "5-hour limit".into(),
            previous_resets_at: None,
            new_resets_at: Some("2026-12-25T15:00:00Z".into()),
            used_before: Some(88.0),
        }];
        let mut settings = NotificationSettings::default();
        assert_eq!(reset_notifications(&resets, &settings, &names()).len(), 1);
        settings.notify_on_reset = false;
        assert!(reset_notifications(&resets, &settings, &names()).is_empty());
    }

    #[test]
    fn disconnect_only_fires_on_transition() {
        let settings = NotificationSettings::default();
        assert!(disconnect_notification("anthropic", true, false, &settings, &names()).is_some());
        assert!(disconnect_notification("anthropic", true, true, &settings, &names()).is_none());
        assert!(disconnect_notification("anthropic", false, false, &settings, &names()).is_none());
    }

    #[test]
    fn failure_notifications_are_rate_limited() {
        let db = Database::open_in_memory().unwrap();
        let settings = NotificationSettings::default();
        let first = failure_notification(&db, "openrouter", "HTTP 500", &settings, &names()).unwrap();
        persist_new(&db, vec![first]).unwrap();
        assert!(
            failure_notification(&db, "openrouter", "HTTP 500 again", &settings, &names()).is_none(),
            "a second failure inside the cooldown window is suppressed"
        );
    }
}
