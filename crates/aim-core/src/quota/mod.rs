//! Quota monitoring engine.
//!
//! This subsystem is deliberately separate from token tracking and cost
//! calculation. It answers exactly one question: *what do we actually know
//! about a subscription/usage window right now?*
//!
//! Three rules are enforced here and covered by tests:
//! 1. A percentage is only ever produced from provider-reported data, or from a
//!    documented provider-specific calculation over provider-reported limits
//!    (e.g. OpenRouter's credit limit vs. reported usage). **Tokens are never
//!    converted into a subscription percentage.**
//! 2. Every record carries its [`QuotaSource`] so the UI can distinguish
//!    provider-reported quota, locally estimated consumption, API-equivalent
//!    cost estimates, and unavailable information.
//! 3. Stale readings are flagged, and windows whose reset time has passed are
//!    reported as reset instead of showing a stale number.

use crate::db::repo::queries::{usage_totals, UsageFilter};
use crate::db::Database;
use crate::error::Result;
use crate::types::*;
use crate::util_time::{age_secs, human_countdown, parse_ts, reset_has_passed, seconds_until};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

/// A quota window after evaluation against the current time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluatedQuota {
    #[serde(flatten)]
    pub record: QuotaRecord,
    /// Seconds until the window resets (None when unknown).
    pub seconds_to_reset: Option<i64>,
    /// Human countdown such as `2h 14m`.
    pub reset_countdown: Option<String>,
    /// Age of the underlying provider reading in seconds.
    pub observation_age_secs: Option<i64>,
    /// Age of our collection in seconds.
    pub collection_age_secs: Option<i64>,
    /// True when this is the most constraining window for its provider.
    pub most_restrictive: bool,
    /// Rank used to sort windows inside a provider block (lower = first).
    pub sort_rank: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuotaBlock {
    pub provider_id: String,
    pub provider_name: String,
    pub plan: Option<String>,
    pub account_label: Option<String>,
    pub quotas: Vec<EvaluatedQuota>,
    /// Lowest remaining percentage across windows with a real number.
    pub tightest_remaining_percent: Option<f64>,
    pub tightest_label: Option<String>,
    /// True when any window is provider-reported.
    pub has_provider_reported_data: bool,
    pub availability_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaOverview {
    pub generated_at: String,
    pub providers: Vec<ProviderQuotaBlock>,
    /// Provider id of the single most restrictive window overall.
    pub most_restrictive_provider: Option<String>,
    pub most_restrictive_label: Option<String>,
    pub most_restrictive_remaining_percent: Option<f64>,
    pub any_stale: bool,
    pub any_provider_reported: bool,
}

/// Normalises a raw observation: clamps percentages, derives the missing side
/// of the percentage pair, and classifies availability/freshness.
pub fn normalize_observation(mut q: QuotaRecord, now: DateTime<Utc>, stale_after_secs: i64) -> QuotaRecord {
    if let Some(used) = q.used_percent {
        let used = used.clamp(0.0, 100.0);
        q.used_percent = Some(used);
        q.remaining_percent = Some((100.0 - used).clamp(0.0, 100.0));
    } else if let Some(remaining) = q.remaining_percent {
        let remaining = remaining.clamp(0.0, 100.0);
        q.remaining_percent = Some(remaining);
        q.used_percent = Some((100.0 - remaining).clamp(0.0, 100.0));
    }

    // Only a source that legitimately carries a number may have one.
    if matches!(q.source, QuotaSource::Unavailable) {
        q.used_percent = None;
        q.remaining_percent = None;
        q.availability = Availability::Unavailable;
    }

    if q.availability == Availability::Available && q.used_percent.is_none() {
        q.availability = Availability::Unavailable;
    }

    // A window whose reset time has passed has rolled over: the old percentage
    // is no longer true, so we report the reset instead of a stale number.
    if let Some(resets_at) = q.resets_at.clone() {
        if q.used_percent.is_some() && reset_has_passed(&resets_at, now) {
            q.used_percent = Some(0.0);
            q.remaining_percent = Some(100.0);
            q.availability = Availability::Reset;
            q.resets_at = None;
            q.detail = Some(match q.detail.take() {
                Some(d) => format!("{d} · window reset at {resets_at}, awaiting a new reading"),
                None => format!("Window reset at {resets_at}, awaiting a new reading"),
            });
        }
    }

    // Freshness is about the age of the underlying provider reading when the
    // provider told us one, otherwise about our own collection time.
    let reference = q.observed_at.clone().unwrap_or_else(|| q.collected_at.clone());
    q.freshness = match age_secs(&reference, now) {
        Some(age) if age <= stale_after_secs => DataFreshness::Fresh,
        Some(_) => DataFreshness::Stale,
        None => DataFreshness::Unknown,
    };
    if q.availability == Availability::Available && q.freshness == DataFreshness::Stale {
        q.availability = Availability::Stale;
    }
    q
}

/// Freshness/availability evaluation of already-stored records.
pub fn evaluate_record(q: QuotaRecord, now: DateTime<Utc>, stale_after_secs: i64) -> EvaluatedQuota {
    let record = normalize_observation(q, now, stale_after_secs);
    let seconds_to_reset = record.resets_at.as_deref().and_then(|r| seconds_until(r, now));
    let reset_countdown = seconds_to_reset.map(human_countdown);
    let observation_age_secs = record.observed_at.as_deref().and_then(|t| age_secs(t, now));
    let collection_age_secs = age_secs(&record.collected_at, now);
    let sort_rank = match record.window_type {
        WindowType::FiveHour => 0,
        WindowType::Session => 1,
        WindowType::Daily => 2,
        WindowType::Weekly => 3,
        WindowType::Monthly => 4,
        WindowType::ModelSpecific => 5,
        WindowType::ProviderSpecific => 6,
        WindowType::Custom => 7,
    };
    EvaluatedQuota {
        record,
        seconds_to_reset,
        reset_countdown,
        observation_age_secs,
        collection_age_secs,
        most_restrictive: false,
        sort_rank,
    }
}

/// Builds the overlay/dashboard view out of stored quota records.
pub fn build_overview(records: Vec<QuotaRecord>, now: DateTime<Utc>, stale_after_secs: i64) -> QuotaOverview {
    let mut evaluated: Vec<EvaluatedQuota> = records
        .into_iter()
        .map(|r| evaluate_record(r, now, stale_after_secs))
        .collect();

    // Group by provider, preserving a stable order.
    let mut provider_order: Vec<String> = Vec::new();
    let mut by_provider: std::collections::HashMap<String, Vec<EvaluatedQuota>> = std::collections::HashMap::new();
    for q in evaluated.drain(..) {
        let pid = q.record.provider_id.as_str().to_string();
        if !provider_order.contains(&pid) {
            provider_order.push(pid.clone());
        }
        by_provider.entry(pid).or_default().push(q);
    }

    // Stable block order: providers with current real numbers first, then
    // providers that only have reset, provider-reported windows, then the rest.
    let mut blocks: Vec<(u8, ProviderQuotaBlock)> = Vec::new();
    let mut global_tightest: Option<(String, String, f64)> = None;

    for pid in provider_order {
        let mut quotas = by_provider.remove(&pid).unwrap_or_default();
        quotas.sort_by_key(|q| (q.sort_rank, q.record.label.clone()));

        // Highlight the most restrictive window of this provider: the one with
        // the *lowest remaining* percentage among windows that have a current
        // real number. A reset window is a placeholder (0% used) until a fresh
        // reading arrives, so it must never become the headline.
        let mut tightest: Option<(usize, f64)> = None;
        for (i, q) in quotas.iter().enumerate() {
            if q.record.availability == Availability::Reset {
                continue;
            }
            if let (Some(_), Some(remaining)) = (q.record.clamped_used(), q.record.remaining_percent) {
                if tightest.map(|(_, best)| remaining < best).unwrap_or(true) {
                    tightest = Some((i, remaining));
                }
            }
        }
        if let Some((idx, remaining)) = tightest {
            quotas[idx].most_restrictive = true;
            if let Some(existing) = &global_tightest {
                if remaining < existing.2 {
                    global_tightest =
                        Some((pid.clone(), quotas[idx].record.label.clone(), remaining));
                }
            } else {
                global_tightest = Some((pid.clone(), quotas[idx].record.label.clone(), remaining));
            }
        }

        let provider_name = quotas
            .first()
            .map(|q| q.record.provider_name.clone())
            .unwrap_or_else(|| crate::models::provider_display_name(&pid));
        let plan = quotas.iter().find_map(|q| q.record.plan.clone());
        let account_label = quotas.iter().find_map(|q| q.record.account_id.clone());
        let has_provider_reported = quotas.iter().any(|q| q.record.source == QuotaSource::ProviderReported && q.record.has_value());
        let tightest_remaining = tightest.map(|(_, r)| r);
        let tightest_label = tightest.map(|(i, _)| quotas[i].record.label.clone());

        // Only explain the block when no individual quota carries its own detail;
        // repeating a generic note next to a specific one contradicts it.
        let any_detail = quotas
            .iter()
            .any(|q| q.record.detail.as_deref().map(|d| !d.trim().is_empty()).unwrap_or(false));
        let availability_note = if any_detail {
            None
        } else if quotas.is_empty() {
            Some("No quota windows recorded yet".to_string())
        } else if !has_provider_reported && quotas.iter().all(|q| !q.record.has_value()) {
            Some("This provider does not report subscription quota to local tools".to_string())
        } else {
            None
        };

        let order_category = if tightest.is_some() {
            0u8
        } else if quotas
            .iter()
            .any(|q| q.record.availability == Availability::Reset && q.record.source == QuotaSource::ProviderReported)
        {
            1
        } else {
            2
        };

        blocks.push((
            order_category,
            ProviderQuotaBlock {
                provider_id: pid,
                provider_name,
                plan,
                account_label,
                quotas,
                tightest_remaining_percent: tightest_remaining,
                tightest_label,
                has_provider_reported_data: has_provider_reported,
                availability_note,
            },
        ));
    }

    // `sort_by_key` is stable, so providers within a category keep the order
    // they were first recorded in.
    blocks.sort_by_key(|(category, _)| *category);

    let any_stale = blocks
        .iter()
        .flat_map(|(_, b)| &b.quotas)
        .any(|q| q.record.availability == Availability::Stale);
    let any_provider_reported = blocks.iter().any(|(_, b)| b.has_provider_reported_data);

    QuotaOverview {
        generated_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        providers: blocks.into_iter().map(|(_, block)| block).collect(),
        most_restrictive_provider: global_tightest.as_ref().map(|t| t.0.clone()),
        most_restrictive_label: global_tightest.as_ref().map(|t| t.1.clone()),
        most_restrictive_remaining_percent: global_tightest.as_ref().map(|t| t.2),
        any_stale,
        any_provider_reported,
    }
}

/// Local (non-quota) consumption over a rolling window. This is *token usage*
/// and API-equivalent cost — never a subscription percentage.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalConsumption {
    pub provider_id: String,
    pub label: String,
    pub window_type: WindowType,
    pub window_start: String,
    pub window_end: String,
    pub window_minutes: i64,
    pub requests: i64,
    pub total_tokens: i64,
    pub estimated_cost_usd: f64,
    pub reported_cost_usd: f64,
    /// Requests without a known price, so the UI says so instead of $0.00.
    pub unpriced_requests: i64,
    /// Always `LocallyEstimated`: this is measured local consumption, not quota.
    pub source: QuotaSource,
    pub note: String,
}

/// Computes rolling-window consumption from stored usage records.
///
/// This is what the UI shows when a provider does **not** expose a subscription
/// quota: "you consumed N tokens in the last 5 hours", clearly labelled as local
/// measurement rather than quota.
pub fn local_consumption(db: &Database, provider_id: &str, now: DateTime<Utc>) -> Result<Vec<LocalConsumption>> {
    let windows = [
        (WindowType::FiveHour, "Last 5 hours", 300i64),
        (WindowType::Weekly, "Last 7 days", 10_080i64),
        (WindowType::Monthly, "Last 30 days", 43_200i64),
    ];
    let mut out = Vec::new();
    for (wt, label, minutes) in windows {
        let start = now - Duration::minutes(minutes);
        let (provider_filter, tool_filter) = if provider_id.is_empty() {
            (None, None)
        } else {
            crate::providers::usage_scope(provider_id)
        };
        let filter = UsageFilter {
            from: Some(start.to_rfc3339_opts(SecondsFormat::Secs, true)),
            provider_id: provider_filter,
            tool_id: tool_filter,
            ..Default::default()
        };
        let totals = usage_totals(db, &filter)?;
        out.push(LocalConsumption {
            provider_id: provider_id.to_string(),
            label: label.to_string(),
            window_type: wt,
            window_start: start.to_rfc3339_opts(SecondsFormat::Secs, true),
            window_end: now.to_rfc3339_opts(SecondsFormat::Secs, true),
            window_minutes: minutes,
            requests: totals.requests,
            total_tokens: totals.total_tokens,
            estimated_cost_usd: totals.estimated_cost_usd,
            reported_cost_usd: totals.reported_cost_usd,
            unpriced_requests: totals.unpriced_requests,
            source: QuotaSource::LocallyEstimated,
            note: "Measured from local usage records — this is consumption, not a subscription quota".into(),
        });
    }
    Ok(out)
}

/// True when a window type can be attributed to a specific model.
///
/// Requirement: where quota cannot be attributed to an individual model, the UI
/// must show provider-level quota instead. Only model-scoped windows reported
/// by a provider are treated as model attributable.
pub fn quota_is_model_attributable(q: &QuotaRecord) -> bool {
    q.model_id.is_some() && matches!(q.window_type, WindowType::ModelSpecific)
}

/// Percentage used in the current five-hour block for a provider, when the
/// provider did **not** report it. Returns `None` unless a validated,
/// provider-specific calculation exists — which today it does not for
/// subscription plans, so this deliberately returns `None` and callers show
/// "not available" instead of a fabricated number.
pub fn locally_estimated_quota_percent(_provider_id: &str, _window: WindowType) -> Option<f64> {
    None
}

/// Human description of a source, used in the UI tooltip and in exports.
pub fn describe_source(source: QuotaSource) -> &'static str {
    match source {
        QuotaSource::ProviderReported => "Reported by the provider",
        QuotaSource::LocallyEstimated => "Estimated locally from provider-reported limits",
        QuotaSource::ApiEquivalentCost => "API-equivalent cost estimate (not your subscription bill)",
        QuotaSource::Unavailable => "Not available from this provider",
    }
}

/// Convenience: builds an "unavailable" record so the UI can render an explicit
/// empty state instead of hiding a provider.
pub fn unavailable_quota(
    provider_id: &str,
    provider_name: &str,
    tool_id: Option<&str>,
    label: &str,
    window_type: WindowType,
    detail: &str,
    now: DateTime<Utc>,
) -> QuotaRecord {
    QuotaRecord {
        provider_id: ProviderId::new(provider_id),
        provider_name: provider_name.to_string(),
        account_id: None,
        plan: None,
        tool_id: tool_id.map(ToolId::new),
        model_id: None,
        label: label.to_string(),
        window_type,
        window_minutes: None,
        used_percent: None,
        remaining_percent: None,
        resets_at: None,
        collected_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        observed_at: None,
        source: QuotaSource::Unavailable,
        availability: Availability::Unavailable,
        freshness: DataFreshness::Unknown,
        detail: Some(detail.to_string()),
    }
}

/// Helper used by collectors: constructs a provider-reported quota record.
#[allow(clippy::too_many_arguments)]
pub fn provider_reported_quota(
    provider_id: &str,
    provider_name: &str,
    tool_id: Option<&str>,
    plan: Option<&str>,
    label: &str,
    window_type: WindowType,
    window_minutes: Option<i64>,
    used_percent: f64,
    resets_at: Option<String>,
    observed_at: Option<String>,
    detail: Option<String>,
    now: DateTime<Utc>,
) -> QuotaRecord {
    let used = used_percent.clamp(0.0, 100.0);
    QuotaRecord {
        provider_id: ProviderId::new(provider_id),
        provider_name: provider_name.to_string(),
        account_id: None,
        plan: plan.map(|p| p.to_string()),
        tool_id: tool_id.map(ToolId::new),
        model_id: None,
        label: label.to_string(),
        window_type,
        window_minutes,
        used_percent: Some(used),
        remaining_percent: Some((100.0 - used).clamp(0.0, 100.0)),
        resets_at,
        collected_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        observed_at,
        source: QuotaSource::ProviderReported,
        availability: Availability::Available,
        freshness: DataFreshness::Fresh,
        detail,
    }
}

/// Parses a percentage that may be reported as `42`, `42.0` or `"42%"`.
pub fn parse_percent(value: &str) -> Option<f64> {
    let trimmed = value.trim().trim_end_matches('%').trim();
    trimmed.parse::<f64>().ok().map(|v| v.clamp(0.0, 100.0))
}

/// Parses a timestamp that may be unix seconds, millis or RFC3339.
pub fn parse_any_time(value: &str) -> Option<String> {
    if let Ok(n) = value.trim().parse::<i64>() {
        // Heuristic: values above year 2286 in seconds are milliseconds.
        return if n > 100_000_000_000 {
            crate::util_time::from_unix_millis(n)
        } else {
            crate::util_time::from_unix_secs(n)
        };
    }
    parse_ts(value).map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap()
    }

    fn quota(provider: &str, label: &str, wt: WindowType, used: Option<f64>, resets: Option<&str>) -> QuotaRecord {
        QuotaRecord {
            provider_id: ProviderId::new(provider),
            provider_name: crate::models::provider_display_name(provider),
            account_id: None,
            plan: Some("Pro".into()),
            tool_id: None,
            model_id: None,
            label: label.into(),
            window_type: wt,
            window_minutes: None,
            used_percent: used,
            remaining_percent: used.map(|u| 100.0 - u),
            resets_at: resets.map(|s| s.to_string()),
            collected_at: "2026-12-25T11:59:00Z".into(),
            observed_at: Some("2026-12-25T11:59:00Z".into()),
            source: if used.is_some() { QuotaSource::ProviderReported } else { QuotaSource::Unavailable },
            availability: if used.is_some() { Availability::Available } else { Availability::Unavailable },
            freshness: DataFreshness::Fresh,
            detail: None,
        }
    }

    #[test]
    fn derives_missing_side_of_percentage() {
        let mut q = quota("anthropic", "5-hour limit", WindowType::FiveHour, Some(11.0), None);
        q.remaining_percent = None;
        let n = normalize_observation(q, now(), 1800);
        assert_eq!(n.used_percent, Some(11.0));
        assert_eq!(n.remaining_percent, Some(89.0));
    }

    #[test]
    fn clamps_out_of_range_percentages() {
        let q = quota("anthropic", "x", WindowType::Weekly, Some(140.0), None);
        let n = normalize_observation(q, now(), 1800);
        assert_eq!(n.used_percent, Some(100.0));
        assert_eq!(n.remaining_percent, Some(0.0));
    }

    #[test]
    fn passed_reset_time_reports_reset_not_stale_number() {
        let q = quota("openai-codex", "5-hour limit", WindowType::FiveHour, Some(87.0), Some("2026-12-25T11:00:00Z"));
        let n = normalize_observation(q, now(), 1800);
        assert_eq!(n.availability, Availability::Reset);
        assert_eq!(n.used_percent, Some(0.0));
        assert!(n.resets_at.is_none());
        assert!(n.detail.unwrap().contains("awaiting a new reading"));
    }

    #[test]
    fn future_reset_time_is_kept() {
        let q = quota("openai-codex", "5-hour limit", WindowType::FiveHour, Some(87.0), Some("2026-12-25T13:00:00Z"));
        let e = evaluate_record(q, now(), 1800);
        assert_eq!(e.record.availability, Availability::Available);
        assert_eq!(e.seconds_to_reset, Some(3600));
        assert_eq!(e.reset_countdown.as_deref(), Some("1h 0m"));
    }

    #[test]
    fn stale_readings_are_flagged() {
        let mut q = quota("openai-codex", "Weekly limit", WindowType::Weekly, Some(40.0), None);
        q.observed_at = Some("2026-12-25T08:00:00Z".into());
        let n = normalize_observation(q, now(), 1800);
        assert_eq!(n.freshness, DataFreshness::Stale);
        assert_eq!(n.availability, Availability::Stale);
    }

    #[test]
    fn unavailable_source_never_carries_a_number() {
        let mut q = quota("cursor", "Monthly", WindowType::Monthly, Some(50.0), None);
        q.source = QuotaSource::Unavailable;
        let n = normalize_observation(q, now(), 1800);
        assert!(n.used_percent.is_none());
        assert_eq!(n.availability, Availability::Unavailable);
    }

    #[test]
    fn overview_groups_and_flags_most_restrictive() {
        let records = vec![
            quota("anthropic", "5-hour limit", WindowType::FiveHour, Some(11.0), Some("2026-12-25T13:50:00Z")),
            quota("anthropic", "Weekly · all models", WindowType::Weekly, Some(2.0), Some("2026-12-30T16:00:00Z")),
            quota("openai-codex", "5-hour limit", WindowType::FiveHour, Some(92.0), Some("2026-12-25T14:00:00Z")),
        ];
        let ov = build_overview(records, now(), 1800);
        assert_eq!(ov.providers.len(), 2);
        let anthropic = ov.providers.iter().find(|p| p.provider_id == "anthropic").unwrap();
        assert_eq!(anthropic.tightest_remaining_percent, Some(89.0));
        assert!(anthropic.quotas.iter().any(|q| q.most_restrictive && q.record.label == "5-hour limit"));
        assert_eq!(ov.most_restrictive_provider.as_deref(), Some("openai-codex"));
        assert_eq!(ov.most_restrictive_remaining_percent, Some(8.0));
        assert!(ov.any_provider_reported);
    }

    #[test]
    fn reset_windows_are_not_treated_as_headline_remaining() {
        let records = vec![
            // Unavailable provider: no numbers, no detail of its own.
            quota("cursor", "Monthly", WindowType::Monthly, None, None),
            // Reset window: normalize_observation turns it into 0% used / 100% remaining.
            quota(
                "openai-codex",
                "5-hour limit",
                WindowType::FiveHour,
                Some(87.0),
                Some("2026-12-25T11:00:00Z"),
            ),
            // Provider with a real current number.
            quota("anthropic", "Weekly", WindowType::Weekly, Some(40.0), Some("2026-12-30T16:00:00Z")),
        ];
        let ov = build_overview(records, now(), 1800);

        // Real numbers first, then reset-only, then unavailable.
        let order: Vec<&str> = ov.providers.iter().map(|p| p.provider_id.as_str()).collect();
        assert_eq!(order, vec!["anthropic", "openai-codex", "cursor"]);

        let reset = ov.providers.iter().find(|p| p.provider_id == "openai-codex").unwrap();
        assert_eq!(reset.quotas[0].record.availability, Availability::Reset);
        assert_eq!(reset.tightest_remaining_percent, None);
        assert!(reset.quotas.iter().all(|q| !q.most_restrictive));
        // The reset window carries its own detail, so the generic note is suppressed.
        assert!(reset.availability_note.is_none());

        assert_eq!(ov.most_restrictive_provider.as_deref(), Some("anthropic"));
        assert_eq!(ov.most_restrictive_remaining_percent, Some(60.0));

        // The unavailable block has no detail of its own: it gets the generic note.
        let cursor = ov.providers.iter().find(|p| p.provider_id == "cursor").unwrap();
        assert!(cursor.availability_note.is_some());
    }

    #[test]
    fn reset_only_overview_has_no_headline_number() {
        let records = vec![quota(
            "openai-codex",
            "5-hour limit",
            WindowType::FiveHour,
            Some(87.0),
            Some("2026-12-25T11:00:00Z"),
        )];
        let ov = build_overview(records, now(), 1800);
        assert!(ov.most_restrictive_provider.is_none());
        assert!(ov.most_restrictive_remaining_percent.is_none());
        assert_eq!(ov.providers[0].tightest_remaining_percent, None);
    }

    #[test]
    fn locally_estimated_quota_percent_is_never_invented() {
        assert_eq!(locally_estimated_quota_percent("anthropic", WindowType::FiveHour), None);
        assert_eq!(locally_estimated_quota_percent("openai-codex", WindowType::Weekly), None);
    }

    #[test]
    fn model_attribution_requires_model_specific_window() {
        let mut q = quota("anthropic", "Opus", WindowType::ModelSpecific, Some(10.0), None);
        assert!(!quota_is_model_attributable(&q), "no model id yet");
        q.model_id = Some("claude-opus-4-5".into());
        assert!(quota_is_model_attributable(&q));
        let provider_level = quota("anthropic", "Weekly", WindowType::Weekly, Some(10.0), None);
        assert!(!quota_is_model_attributable(&provider_level));
    }

    #[test]
    fn percent_and_time_parsers() {
        assert_eq!(parse_percent("42%"), Some(42.0));
        assert_eq!(parse_percent(" 42.5 "), Some(42.5));
        assert_eq!(parse_percent("abc"), None);
        assert_eq!(parse_percent("250"), Some(100.0));
        assert_eq!(parse_any_time("1791495755").as_deref(), crate::util_time::from_unix_secs(1791495755).as_deref());
        assert_eq!(parse_any_time("2026-12-25T10:00:00Z").as_deref(), Some("2026-12-25T10:00:00Z"));
    }

    #[test]
    fn local_consumption_reports_tokens_not_percentages() {
        let db = Database::open_in_memory().unwrap();
        let out = local_consumption(&db, "anthropic", now()).unwrap();
        assert_eq!(out.len(), 3);
        for c in out {
            assert_eq!(c.source, QuotaSource::LocallyEstimated);
            assert!(c.note.contains("not a subscription quota"));
        }
    }
}
