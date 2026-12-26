//! OpenRouter integration.
//!
//! **Provider-reported data (official REST API, no scraping):**
//! * `GET https://openrouter.ai/api/v1/key` → `{data: {label, usage, limit,
//!   is_free_tier, rate_limit}}` — the credit usage and optional credit limit of
//!   the API key you configure.
//! * `GET https://openrouter.ai/api/v1/credits` → `{data: {total_credits,
//!   total_usage}}` — account credit balance.
//!
//! The used percentage is computed as `usage / limit` **only when OpenRouter
//! itself reports a numeric limit** for the key. That is a documented,
//! provider-specific calculation over provider-reported numbers, so the record
//! is labelled `locally-estimated` with the exact amounts in its detail. When no
//! limit is reported we say so instead of inventing a quota.
//!
//! OpenRouter's API does not expose per-request token history for an arbitrary
//! key, so token-level OpenRouter usage comes from the tools that used it
//! (OpenCode's collector attributes every OpenRouter model correctly).

use crate::providers::{blocked, CollectContext, ProviderAdapter};
use crate::quota::{unavailable_quota};
use crate::types::*;
use crate::providers::common::http::bearer;
use serde_json::Value;

pub const PROVIDER_ID: &str = ProviderId::OPENROUTER;
pub const TOOL_ID: &str = ToolId::OPENROUTER;
pub const DISPLAY_NAME: &str = "OpenRouter";

const API_BASE: &str = "https://openrouter.ai/api/v1";

#[derive(Default)]
pub struct OpenRouterAdapter;

impl ProviderAdapter for OpenRouterAdapter {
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
        "Uses the official OpenRouter API to read your key's credit usage and credit limit. \
         Requires an API key (stored encrypted with DPAPI). OpenRouter does not expose \
         subscription plan quotas or per-request history through this endpoint."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: true,
            local_usage_records: false,
            session_history: false,
            model_breakdown: false,
            cost_estimates: true,
            requires_credentials: true,
            requires_network: true,
        }
    }
    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult {
        collect(ctx)
    }
}

/// Parsed `/key` response.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyInfo {
    pub label: Option<String>,
    pub usage: Option<f64>,
    pub limit: Option<f64>,
    pub limit_remaining: Option<f64>,
    pub is_free_tier: Option<bool>,
    pub rate_limit_request: Option<i64>,
    pub rate_limit_interval: Option<String>,
}

pub fn parse_key_response(raw: &str) -> Option<KeyInfo> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let data = v.get("data")?;
    let num = |key: &str| -> Option<f64> {
        data.get(key).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse::<f64>().ok())))
    };
    Some(KeyInfo {
        label: data.get("label").and_then(|x| x.as_str()).map(|s| s.to_string()),
        usage: num("usage"),
        limit: num("limit"),
        limit_remaining: num("limit_remaining"),
        is_free_tier: data.get("is_free_tier").and_then(|x| x.as_bool()),
        rate_limit_request: data.get("rate_limit").and_then(|r| r.get("request")).and_then(|x| x.as_i64()),
        rate_limit_interval: data
            .get("rate_limit")
            .and_then(|r| r.get("interval"))
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
    })
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreditInfo {
    pub total_credits: Option<f64>,
    pub total_usage: Option<f64>,
}

pub fn parse_credits_response(raw: &str) -> Option<CreditInfo> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let data = v.get("data")?;
    let num = |key: &str| -> Option<f64> { data.get(key).and_then(|x| x.as_f64()) };
    Some(CreditInfo { total_credits: num("total_credits"), total_usage: num("total_usage") })
}

fn money(v: f64) -> String {
    format!("${v:.2}")
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = OpenRouterAdapter.capabilities();
    let sources = vec![format!("{API_BASE}/key"), format!("{API_BASE}/credits")];
    let now = ctx.now;

    let Some(api_key) = ctx.secrets.get(&crate::security::secret_ref_for(PROVIDER_ID)).ok().flatten() else {
        let mut r = blocked(
            PROVIDER_ID,
            DISPLAY_NAME,
            TOOL_ID,
            sources,
            "Add an OpenRouter API key in Settings → Providers → OpenRouter to read your credit usage and limit. The key is stored encrypted with Windows DPAPI and never written to the database or logs.",
            caps,
        );
        r.state = Some(IntegrationState::NeedsConfiguration);
        return r;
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

    let auth = bearer(&api_key);
    let headers = [("Authorization", auth.as_str()), ("Accept", "application/json")];

    let key_resp = ctx.http.get(&format!("{API_BASE}/key"), &headers);
    let info;
    match key_resp {
        Ok(resp) if resp.is_success() => info = parse_key_response(&resp.body),
        Ok(resp) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!(
                "OpenRouter returned HTTP {} for /key — check that the API key is valid",
                resp.status
            ));
            result.message = result.error.clone();
            return result;
        }
        Err(e) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("Could not reach OpenRouter: {e}"));
            result.message = result.error.clone();
            return result;
        }
    }

    let credits = ctx
        .http
        .get(&format!("{API_BASE}/credits"), &headers)
        .ok()
        .filter(|r| r.is_success())
        .and_then(|r| parse_credits_response(&r.body));

    if let Some(info) = &info {
        result.account_label = info.label.clone();
        result.plan = info.is_free_tier.map(|f| if f { "Free tier".to_string() } else { "Paid (pay as you go)".to_string() });

        match (info.limit, info.usage) {
            (Some(limit), Some(usage)) if limit > 0.0 => {
                let used_percent = ((usage / limit) * 100.0).clamp(0.0, 100.0);
                result.quotas.push(QuotaRecord {
                    provider_id: ProviderId::new(PROVIDER_ID),
                    provider_name: DISPLAY_NAME.to_string(),
                    account_id: info.label.clone(),
                    plan: result.plan.clone(),
                    tool_id: Some(ToolId::new(TOOL_ID)),
                    model_id: None,
                    label: "Key credit limit".to_string(),
                    window_type: WindowType::ProviderSpecific,
                    window_minutes: None,
                    used_percent: Some(used_percent),
                    remaining_percent: Some((100.0 - used_percent).clamp(0.0, 100.0)),
                    resets_at: None,
                    collected_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    observed_at: Some(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                    // provider reported both numbers; the percentage itself is our
                    // arithmetic on those numbers, and is labelled accordingly
                    source: QuotaSource::LocallyEstimated,
                    availability: Availability::Available,
                    freshness: DataFreshness::Fresh,
                    detail: Some(format!(
                        "{} used of the {} limit OpenRouter reports for this key ({} remaining)",
                        money(usage),
                        money(limit),
                        money((limit - usage).max(0.0))
                    )),
                });
            }
            _ => {
                let usage_text = info.usage.map(money).unwrap_or_else(|| "unknown".into());
                result.quotas.push(unavailable_quota(
                    PROVIDER_ID,
                    DISPLAY_NAME,
                    Some(TOOL_ID),
                    "Key credit limit",
                    WindowType::ProviderSpecific,
                    &format!(
                        "This OpenRouter key has no credit limit set (reported usage so far: {usage_text}). OpenRouter reports no subscription quota for pay-as-you-go keys."
                    ),
                    now,
                ));
            }
        }

        if let (Some(reqs), Some(interval)) = (info.rate_limit_request, info.rate_limit_interval.clone()) {
            result.message = Some(format!("Rate limit: {reqs} requests per {interval}"));
        }
    }

    if let Some(c) = &credits {
        if let (Some(total), Some(used)) = (c.total_credits, c.total_usage) {
            let remaining = (total - used).max(0.0);
            result.quotas.push(QuotaRecord {
                provider_id: ProviderId::new(PROVIDER_ID),
                provider_name: DISPLAY_NAME.to_string(),
                account_id: None,
                plan: None,
                tool_id: Some(ToolId::new(TOOL_ID)),
                model_id: None,
                label: "Account credits".to_string(),
                window_type: WindowType::Monthly,
                window_minutes: None,
                used_percent: if total > 0.0 { Some(((used / total) * 100.0).clamp(0.0, 100.0)) } else { None },
                remaining_percent: if total > 0.0 { Some((100.0 - (used / total) * 100.0).clamp(0.0, 100.0)) } else { None },
                resets_at: None,
                collected_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                observed_at: Some(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                source: if total > 0.0 { QuotaSource::LocallyEstimated } else { QuotaSource::Unavailable },
                availability: if total > 0.0 { Availability::Available } else { Availability::Unavailable },
                freshness: DataFreshness::Fresh,
                detail: Some(format!(
                    "{} of credits used, {} remaining (reported by OpenRouter)",
                    money(used),
                    money(remaining)
                )),
            });
        }
    }

    result.state = Some(IntegrationState::Active);
    if result.message.is_none() {
        result.message = Some("Connected to the OpenRouter API".into());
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
    fn parses_key_response() {
        let raw = r#"{"data":{"label":"sk-or-v1-abc","usage":12.5,"limit":50,"is_free_tier":false,"rate_limit":{"request":200,"interval":"10s"}}}"#;
        let k = parse_key_response(raw).unwrap();
        assert_eq!(k.usage, Some(12.5));
        assert_eq!(k.limit, Some(50.0));
        assert_eq!(k.is_free_tier, Some(false));
        assert_eq!(k.rate_limit_request, Some(200));
        assert_eq!(k.rate_limit_interval.as_deref(), Some("10s"));
    }

    #[test]
    fn null_limit_is_handled() {
        let raw = r#"{"data":{"label":"k","usage":3.21,"limit":null,"is_free_tier":false}}"#;
        let k = parse_key_response(raw).unwrap();
        assert_eq!(k.limit, None);
        assert_eq!(k.usage, Some(3.21));
    }

    #[test]
    fn requires_configuration_without_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenRouterAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::NeedsConfiguration));
        assert!(out.quotas.is_empty());
        assert_eq!(http.request_count(), 0, "no network call without credentials");
    }

    #[test]
    fn computes_credit_percentage_only_from_reported_limit_and_usage() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new()
            .with_json("https://openrouter.ai/api/v1/key", 200, r#"{"data":{"label":"my-key","usage":12.5,"limit":50,"is_free_tier":false}}"#)
            .with_json("https://openrouter.ai/api/v1/credits", 200, r#"{"data":{"total_credits":100,"total_usage":25}}"#);
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for("openrouter"), "sk-or-test").unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenRouterAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::Active));
        assert_eq!(out.account_label.as_deref(), Some("my-key"));
        let key_quota = out.quotas.iter().find(|q| q.label == "Key credit limit").unwrap();
        assert_eq!(key_quota.used_percent, Some(25.0));
        assert_eq!(key_quota.source, QuotaSource::LocallyEstimated);
        assert!(key_quota.detail.as_deref().unwrap().contains("$12.50"));
        let credits = out.quotas.iter().find(|q| q.label == "Account credits").unwrap();
        assert_eq!(credits.used_percent, Some(25.0));
    }

    #[test]
    fn no_limit_reports_unavailable_not_a_fake_percentage() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new()
            .with_json("https://openrouter.ai/api/v1/key", 200, r#"{"data":{"label":"k","usage":3.0,"limit":null,"is_free_tier":false}}"#);
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for("openrouter"), "sk-or-test").unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenRouterAdapter.collect(&ctx);
        let q = out.quotas.iter().find(|q| q.label == "Key credit limit").unwrap();
        assert_eq!(q.source, QuotaSource::Unavailable);
        assert!(q.used_percent.is_none());
        assert!(q.detail.as_deref().unwrap().contains("no credit limit"));
    }

    #[test]
    fn http_error_is_reported_not_swallowed() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new().with_json("https://openrouter.ai/api/v1/key", 401, r#"{"error":"unauthorized"}"#);
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for("openrouter"), "bad-key").unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenRouterAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::Error));
        assert!(out.error.as_deref().unwrap().contains("401"));
    }
}
