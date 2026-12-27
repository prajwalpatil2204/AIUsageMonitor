//! Cursor integration.
//!
//! **What is officially available:** Cursor publishes a documented **Admin API**
//! for teams/enterprises (`https://api.cursor.com`, Basic auth with an API key
//! as the username): `POST /teams/spend` and `POST /teams/filtered-usage-events`
//! return per-member spend, model usage, token counts and charged cents. That
//! path is implemented here and yields provider-reported numbers.
//!
//! **What is not available:** for *individual* Cursor plans there is no public
//! API for the included-usage allowance or its remaining percentage — that data
//! only exists behind the authenticated web dashboard. This integration does
//! **not** scrape private endpoints and does **not** invent a percentage: when
//! Cursor is detected locally but no Admin API key is configured, it reports the
//! integration as detected-but-blocked with the exact reason.

use crate::providers::common::http::basic_auth;
use crate::providers::{CollectContext, ProviderAdapter};
use crate::quota::unavailable_quota;
use crate::types::*;
use chrono::SecondsFormat;
use serde_json::Value;

pub const PROVIDER_ID: &str = ProviderId::CURSOR;
pub const TOOL_ID: &str = ToolId::CURSOR;
pub const DISPLAY_NAME: &str = "Cursor";

const API_BASE: &str = "https://api.cursor.com";

#[derive(Default)]
pub struct CursorAdapter;

impl ProviderAdapter for CursorAdapter {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }
    fn display_name(&self) -> &'static str {
        DISPLAY_NAME
    }
    fn tool_id(&self) -> &'static str {
        TOOL_ID
    }
    fn requires_credentials(&self) -> bool {
        true
    }
    fn description(&self) -> &'static str {
        "Uses Cursor's documented Admin API (teams/enterprise) for spend and per-request token \
         usage. Individual Cursor plans have no public usage API, so personal plan quota is reported \
         as unavailable rather than guessed."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: false,
            local_usage_records: true,
            session_history: false,
            model_breakdown: true,
            cost_estimates: true,
            requires_credentials: true,
            requires_network: true,
        }
    }
    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult {
        collect(ctx)
    }
}

/// Parses `/teams/filtered-usage-events` into usage records.
pub fn parse_usage_events(raw: &str) -> Vec<UsageRecord> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(raw) else { return out };
    let events = v
        .get("usageEvents")
        .and_then(|e| e.as_array())
        .or_else(|| v.get("events").and_then(|e| e.as_array()))
        .or_else(|| v.get("data").and_then(|e| e.as_array()));
    let Some(events) = events else { return out };
    for e in events {
        let model = e
            .get("model")
            .and_then(|m| m.as_str())
            .or_else(|| e.get("modelName").and_then(|m| m.as_str()))
            .unwrap_or("")
            .to_string();
        if model.is_empty() {
            continue;
        }
        // Milliseconds since 1970, sent as text or as a number. An event without a
        // time cannot be recognised on the next read, so it is left out.
        let Some((sent_at, ts)) = e.get("timestamp").and_then(|t| {
            let text = t.as_str().map(str::to_string).or_else(|| t.as_i64().map(|n| n.to_string()))?;
            let ts = match text.parse::<i64>() {
                Ok(ms) => crate::util_time::from_unix_millis(ms),
                Err(_) => crate::util_time::normalize_ts(&text),
            }?;
            Some((text, ts))
        }) else {
            continue;
        };
        let usage = e.get("tokenUsage");
        let get = |k: &str| usage.and_then(|u| u.get(k)).and_then(|x| x.as_i64()).unwrap_or(0);
        let charged_cents = e.get("chargedCents").and_then(|c| c.as_f64());
        let tokens = TokenCounts {
            input: get("inputTokens"),
            output: get("outputTokens"),
            cache_read: get("cacheReadTokens"),
            cache_write: get("cacheWriteTokens"),
            reasoning: 0,
        };
        if tokens.is_empty() && charged_cents.is_none() {
            continue;
        }
        let user = e.get("userEmail").and_then(|u| u.as_str()).unwrap_or("");
        // Built from what the event says, never from its place in the list.
        let identity = if tokens.is_empty() {
            format!("{user}:{sent_at}")
        } else {
            format!("{}:{}:{}:{}", tokens.input, tokens.output, tokens.cache_read, tokens.cache_write)
        };
        out.push(UsageRecord {
            dedupe_key: format!("cursor:{ts}:{model}:{identity}"),
            tool_id: ToolId::new(TOOL_ID),
            provider_id: ProviderId::new(PROVIDER_ID),
            model_id: model.clone(),
            model_display_name: crate::models::friendly_display_name(PROVIDER_ID, &model),
            session_id: None,
            request_id: e.get("id").and_then(|x| x.as_str()).map(|s| s.to_string()),
            project: None,
            timestamp: ts,
            tokens,
            reported_cost_usd: charged_cents.map(|c| c / 100.0),
            estimated_cost_usd: charged_cents.map(|c| c / 100.0),
            via_tool_id: None,
            cost_source: if charged_cents.is_some() { QuotaSource::ProviderReported } else { QuotaSource::Unavailable },
        });
    }
    out
}

/// Parses `/teams/spend` into (spend_cents, limit_cents) when present.
pub fn parse_spend(raw: &str) -> Option<(f64, Option<f64>)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let members = v.get("teamMemberSpend").and_then(|m| m.as_array())?;
    let mut total = 0.0;
    let mut limit: Option<f64> = None;
    for m in members {
        total += m.get("spendCents").and_then(|x| x.as_f64()).unwrap_or(0.0);
        if let Some(l) = m.get("spendLimitCents").and_then(|x| x.as_f64()) {
            limit = Some(limit.unwrap_or(0.0) + l);
        }
    }
    Some((total, limit))
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = CursorAdapter.capabilities();
    let now = ctx.now;
    let local_dirs = ctx.env.cursor_dirs();
    let sources: Vec<String> = local_dirs.iter().map(|p| p.display().to_string()).chain(std::iter::once(format!("{API_BASE}/teams/spend"))).collect();
    let installed = local_dirs.iter().any(|d| d.is_dir());

    let api_key = ctx.secrets.get(&crate::security::secret_ref_for(PROVIDER_ID)).ok().flatten();

    let Some(api_key) = api_key else {
        if !installed {
            return CollectionResult {
                provider_id: PROVIDER_ID.to_string(),
                display_name: DISPLAY_NAME.to_string(),
                tool_id: TOOL_ID.to_string(),
                detected: false,
                sources,
                state: Some(IntegrationState::NotDetected),
                message: Some("Cursor not found on this machine".into()),
                capabilities: caps,
                ..Default::default()
            };
        }
        // Installed but no official API access: say exactly what is blocked.
        return CollectionResult {
            provider_id: PROVIDER_ID.to_string(),
            display_name: DISPLAY_NAME.to_string(),
            tool_id: TOOL_ID.to_string(),
            detected: true,
            sources,
            state: Some(IntegrationState::Blocked),
            message: Some(
                "Cursor is installed, but Cursor publishes no usage API for individual plans — the included-usage percentage exists only behind the logged-in dashboard. If you have a team/enterprise Admin API key, add it in Providers → Cursor → Details to import real spend and token usage."
                    .into(),
            ),
            capabilities: caps,
            quotas: vec![unavailable_quota(
                PROVIDER_ID,
                DISPLAY_NAME,
                Some(TOOL_ID),
                "Monthly included usage",
                WindowType::Monthly,
                "Cursor does not expose individual plan quota through any official API. AI Usage Monitor does not scrape the dashboard and does not estimate a percentage.",
                now,
            )],
            ..Default::default()
        };
    };

    let mut result = CollectionResult {
        provider_id: PROVIDER_ID.to_string(),
        display_name: DISPLAY_NAME.to_string(),
        tool_id: TOOL_ID.to_string(),
        detected: true,
        sources,
        capabilities: caps,
        ..Default::default()
    };

    let auth = basic_auth(&api_key, "");
    let headers = [("Authorization", auth.as_str()), ("Accept", "application/json")];
    let start_ms = (now - chrono::Duration::days(7)).timestamp_millis();

    let body = format!(
        "{{\"startDate\":{start_ms},\"endDate\":{},\"pageSize\":500}}",
        now.timestamp_millis()
    );
    match ctx.http.post_json(&format!("{API_BASE}/teams/filtered-usage-events"), &headers, &body) {
        Ok(resp) if resp.is_success() => {
            result.usage = parse_usage_events(&resp.body);
            result.state = Some(IntegrationState::Active);
            result.message = Some(format!("Imported {} Cursor usage event(s) from the Admin API", result.usage.len()));
        }
        Ok(resp) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!(
                "Cursor Admin API returned HTTP {} — the key must be a team Admin API key",
                resp.status
            ));
            result.message = result.error.clone();
            return result;
        }
        Err(e) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("Could not reach the Cursor Admin API: {e}"));
            result.message = result.error.clone();
            return result;
        }
    }

    if let Ok(resp) = ctx.http.post_json(&format!("{API_BASE}/teams/spend"), &headers, "{}") {
        if resp.is_success() {
            if let Some((spend_cents, limit_cents)) = parse_spend(&resp.body) {
                let detail = match limit_cents {
                    Some(limit) if limit > 0.0 => format!(
                        "Team spend reported by Cursor: ${:.2} of a configured ${:.2} member limit",
                        spend_cents / 100.0,
                        limit / 100.0
                    ),
                    _ => format!("Team spend reported by Cursor: ${:.2}", spend_cents / 100.0),
                };
                let (used_pct, remaining_pct, source, availability) = match limit_cents {
                    Some(limit) if limit > 0.0 => {
                        let pct = ((spend_cents / limit) * 100.0).clamp(0.0, 100.0);
                        (Some(pct), Some((100.0 - pct).clamp(0.0, 100.0)), QuotaSource::LocallyEstimated, Availability::Available)
                    }
                    _ => (None, None, QuotaSource::ProviderReported, Availability::Unavailable),
                };
                result.quotas.push(QuotaRecord {
                    provider_id: ProviderId::new(PROVIDER_ID),
                    provider_name: DISPLAY_NAME.to_string(),
                    account_id: None,
                    plan: Some("Cursor Teams (Admin API)".into()),
                    tool_id: Some(ToolId::new(TOOL_ID)),
                    model_id: None,
                    label: "Team spending limit".into(),
                    window_type: WindowType::Monthly,
                    window_minutes: None,
                    used_percent: used_pct,
                    remaining_percent: remaining_pct,
                    resets_at: None,
                    collected_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
                    observed_at: Some(now.to_rfc3339_opts(SecondsFormat::Secs, true)),
                    source,
                    availability,
                    freshness: DataFreshness::Fresh,
                    detail: Some(detail),
                });
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{HostOs, PathEnv};
    use crate::providers::common::http::MockHttpClient;
    use crate::security::{MemorySecretStore, SecretStore};
    use crate::settings::AppSettings;
    use chrono::TimeZone;
    use std::collections::BTreeMap;

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap()
    }

    #[test]
    fn parses_filtered_usage_events() {
        let raw = r#"{"usageEvents":[{"timestamp":1798156800000,"model":"claude-sonnet-4-5","userEmail":"a@example.com","tokenUsage":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":50,"cacheWriteTokens":10},"chargedCents":3.5}]}"#;
        let events = parse_usage_events(raw);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].model_id, "claude-sonnet-4-5");
        assert_eq!(events[0].tokens.input, 100);
        assert_eq!(events[0].tokens.cache_read, 50);
        assert_eq!(events[0].reported_cost_usd, Some(0.035));
    }

    #[test]
    fn parses_team_spend() {
        let raw = r#"{"teamMemberSpend":[{"spendCents":1250,"spendLimitCents":5000},{"spendCents":750,"spendLimitCents":5000}]}"#;
        assert_eq!(parse_spend(raw), Some((2000.0, Some(10000.0))));
        let no_limit = r#"{"teamMemberSpend":[{"spendCents":1250}]}"#;
        assert_eq!(parse_spend(no_limit), Some((1250.0, None)));
    }

    #[test]
    fn individual_plans_are_reported_as_blocked_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".config").join("Cursor")).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = CursorAdapter.collect(&ctx);
        assert!(out.detected);
        assert_eq!(out.state, Some(IntegrationState::Blocked));
        assert!(out.message.as_deref().unwrap().contains("no usage API for individual plans"));
        assert!(out.quotas.iter().all(|q| q.used_percent.is_none()));
        assert_eq!(http.request_count(), 0);
    }

    #[test]
    fn absent_cursor_is_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = CursorAdapter.collect(&ctx);
        assert!(!out.detected);
        assert_eq!(out.state, Some(IntegrationState::NotDetected));
    }

    #[test]
    fn admin_api_key_imports_usage() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new()
            .with_json("https://api.cursor.com/teams/filtered-usage-events", 200, r#"{"usageEvents":[{"timestamp":1798156800000,"model":"gpt-5","tokenUsage":{"inputTokens":10,"outputTokens":5},"chargedCents":1}]}"#)
            .with_json("https://api.cursor.com/teams/spend", 200, r#"{"teamMemberSpend":[{"spendCents":1000,"spendLimitCents":4000}]}"#);
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for("cursor"), "key-123").unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = CursorAdapter.collect(&ctx);
        assert_eq!(out.usage.len(), 1);
        let q = out.quotas.iter().find(|q| q.label == "Team spending limit").unwrap();
        assert_eq!(q.used_percent, Some(25.0));
        assert_eq!(q.source, QuotaSource::LocallyEstimated);
    }

    #[test]
    fn an_event_keeps_its_key_when_the_list_changes() {
        // Cursor sends the time as text.
        let a = r#"{"timestamp":"1798156800123","model":"gpt-5","tokenUsage":{"inputTokens":10,"outputTokens":5}}"#;
        let b = r#"{"timestamp":"1798156900000","model":"gpt-5","userEmail":"a@example.com","chargedCents":4}"#;
        let undated = r#"{"model":"gpt-5","tokenUsage":{"inputTokens":1}}"#;
        let keys = |events: &[&str]| -> Vec<String> {
            parse_usage_events(&format!(r#"{{"usageEvents":[{}]}}"#, events.join(",")))
                .into_iter()
                .map(|r| r.dedupe_key)
                .collect()
        };
        let first = keys(&[a, undated]);
        assert_eq!(first, ["cursor:2026-12-25T00:00:00Z:gpt-5:10:5:0:0"]);
        assert_eq!(keys(&[b, a])[1], first[0]);
        assert_eq!(keys(&[b, a])[0], keys(&[b])[0]);
    }
}
