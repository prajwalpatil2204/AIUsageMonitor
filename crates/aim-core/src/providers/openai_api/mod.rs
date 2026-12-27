//! OpenAI platform API integration + custom OpenAI-compatible endpoints.
//!
//! **OpenAI API (official Usage/Costs API, requires an *admin* API key):**
//! * `GET /v1/organization/usage/completions?start_time=…&bucket_width=1d` —
//!   provider-reported token usage per model per day. These become real usage
//!   records (aggregated per day and model), attributed to `openai-api`.
//! * `GET /v1/organization/costs?start_time=…&bucket_width=1d` — provider-
//!   reported spend in USD.
//!
//! OpenAI does **not** expose subscription/ChatGPT plan quota through this API,
//! and rate-limit quotas are returned only as response headers of live calls,
//! so no quota percentage is claimed here — the record is explicitly
//! "unavailable" with the reason.
//!
//! **Custom OpenAI-compatible endpoints (P2):** a generic adapter for any
//! self-hosted or third-party OpenAI-compatible server. It probes the
//! documented-style usage endpoints and reports exactly what it finds; if the
//! endpoint exposes nothing, that is reported honestly.

use crate::providers::common::http::bearer;
use crate::providers::{CollectContext, ProviderAdapter};
use crate::quota::unavailable_quota;
use crate::types::*;
use chrono::SecondsFormat;
use serde_json::Value;

pub const PROVIDER_ID: &str = ProviderId::OPENAI_API;
pub const TOOL_ID: &str = ToolId::OPENAI_API;
pub const DISPLAY_NAME: &str = "OpenAI API";

const API_BASE: &str = "https://api.openai.com/v1";

#[derive(Default)]
pub struct OpenAiApiAdapter;

impl ProviderAdapter for OpenAiApiAdapter {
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
        "Reads organisation usage and costs from the official OpenAI Usage/Costs API using an admin \
         API key. Subscription (ChatGPT/Codex plan) quota is not exposed by this API and is not \
         claimed; Codex plan limits come from the Codex integration instead."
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

#[derive(Debug, Clone, PartialEq)]
pub struct UsageBucket {
    pub start_time: i64,
    pub end_time: i64,
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub input_cached_tokens: i64,
    pub num_requests: i64,
}

/// Parses `/v1/organization/usage/completions`.
pub fn parse_usage_response(raw: &str) -> Vec<UsageBucket> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(raw) else { return out };
    let Some(data) = v.get("data").and_then(|d| d.as_array()) else { return out };
    for bucket in data {
        let start = bucket.get("start_time").and_then(|x| x.as_i64()).unwrap_or(0);
        let end = bucket.get("end_time").and_then(|x| x.as_i64()).unwrap_or(start);
        let Some(results) = bucket.get("results").and_then(|r| r.as_array()) else { continue };
        for r in results {
            let get = |k: &str| r.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
            out.push(UsageBucket {
                start_time: start,
                end_time: end,
                model: r.get("model").and_then(|m| m.as_str()).map(|s| s.to_string()),
                input_tokens: get("input_tokens"),
                output_tokens: get("output_tokens"),
                input_cached_tokens: get("input_cached_tokens"),
                num_requests: get("num_requests"),
            });
        }
    }
    out
}

/// Parses `/v1/organization/costs` into (start_time, usd) pairs.
pub fn parse_costs_response(raw: &str) -> Vec<(i64, f64)> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(raw) else { return out };
    let Some(data) = v.get("data").and_then(|d| d.as_array()) else { return out };
    for bucket in data {
        let start = bucket.get("start_time").and_then(|x| x.as_i64()).unwrap_or(0);
        let Some(results) = bucket.get("results").and_then(|r| r.as_array()) else { continue };
        for r in results {
            let value = r
                .get("amount")
                .and_then(|a| a.get("value"))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0);
            out.push((start, value));
        }
    }
    out
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = OpenAiApiAdapter.capabilities();
    let now = ctx.now;
    let sources = vec![format!("{API_BASE}/organization/usage/completions"), format!("{API_BASE}/organization/costs")];

    let Some(api_key) = ctx.secrets.get(&crate::security::secret_ref_for(PROVIDER_ID)).ok().flatten() else {
        return CollectionResult {
            provider_id: PROVIDER_ID.to_string(),
            display_name: DISPLAY_NAME.to_string(),
            tool_id: TOOL_ID.to_string(),
            detected: false,
            sources,
            state: Some(IntegrationState::NeedsConfiguration),
            message: Some(
                "Add an OpenAI admin API key in Providers → OpenAI API → Details to import organisation token usage and costs. Regular project keys cannot read organisation usage."
                    .into(),
            ),
            capabilities: caps,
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

    let start = (now - chrono::Duration::days(30)).timestamp();
    let auth = bearer(&api_key);
    let headers = [("Authorization", auth.as_str()), ("Accept", "application/json")];

    let usage_url = format!("{API_BASE}/organization/usage/completions?start_time={start}&bucket_width=1d&group_by=model&limit=31");
    match ctx.http.get(&usage_url, &headers) {
        Ok(resp) if resp.is_success() => {
            let buckets = parse_usage_response(&resp.body);
            let mut models: std::collections::HashMap<String, DiscoveredModel> = std::collections::HashMap::new();
            for b in &buckets {
                let model_id = b.model.clone().unwrap_or_else(|| "unknown".to_string());
                if model_id == "unknown" && b.input_tokens == 0 && b.output_tokens == 0 {
                    continue;
                }
                let ts = crate::util_time::from_unix_secs(b.start_time).unwrap_or_else(crate::util_time::now_utc);
                let display = crate::models::friendly_display_name("openai", &model_id);
                models.entry(model_id.clone()).or_insert_with(|| DiscoveredModel {
                    provider_id: ProviderId::new("openai"),
                    model_id: model_id.clone(),
                    display_name: display.clone(),
                    first_seen_at: Some(ts.clone()),
                    last_seen_at: Some(ts.clone()),
                });
                if b.input_tokens + b.output_tokens + b.input_cached_tokens == 0 {
                    continue;
                }
                result.usage.push(UsageRecord {
                    // The totals of the current day keep growing, so they are
                    // not part of the key: a later read updates the same row.
                    dedupe_key: format!("openai-api:{}:{model_id}", b.start_time),
                    tool_id: ToolId::new(TOOL_ID),
                    provider_id: ProviderId::new("openai"),
                    model_id: model_id.clone(),
                    model_display_name: display,
                    session_id: None,
                    request_id: None,
                    project: None,
                    timestamp: ts,
                    tokens: TokenCounts {
                        input: (b.input_tokens - b.input_cached_tokens).max(0),
                        output: b.output_tokens,
                        cache_read: b.input_cached_tokens,
                        cache_write: 0,
                        reasoning: 0,
                    },
                    reported_cost_usd: None,
                    estimated_cost_usd: None,
                    via_tool_id: None,
                    cost_source: QuotaSource::Unavailable,
                });
            }
            result.models = models.into_values().collect();
            result.state = Some(IntegrationState::Active);
            result.message = Some(format!("Imported {} daily usage bucket(s) from the OpenAI Usage API", buckets.len()));
        }
        Ok(resp) => {
            let hint = if resp.status == 401 || resp.status == 403 {
                "the key must be an organisation admin key with Usage permissions"
            } else {
                "the Usage API rejected the request"
            };
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("OpenAI Usage API returned HTTP {} — {hint}", resp.status));
            result.message = result.error.clone();
            return result;
        }
        Err(e) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("Could not reach the OpenAI Usage API: {e}"));
            result.message = result.error.clone();
            return result;
        }
    }

    // Costs (optional — failure here does not invalidate usage collection).
    let costs_url = format!("{API_BASE}/organization/costs?start_time={start}&bucket_width=1d&limit=31");
    if let Ok(resp) = ctx.http.get(&costs_url, &headers) {
        if resp.is_success() {
            let costs = parse_costs_response(&resp.body);
            let total: f64 = costs.iter().map(|(_, v)| *v).sum();
            result.quotas.push(QuotaRecord {
                provider_id: ProviderId::new(PROVIDER_ID),
                provider_name: DISPLAY_NAME.to_string(),
                account_id: None,
                plan: Some("OpenAI API (pay as you go)".into()),
                tool_id: Some(ToolId::new(TOOL_ID)),
                model_id: None,
                label: "Spend (last 30 days)".into(),
                window_type: WindowType::Monthly,
                window_minutes: Some(43_200),
                used_percent: None,
                remaining_percent: None,
                resets_at: None,
                collected_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
                observed_at: Some(now.to_rfc3339_opts(SecondsFormat::Secs, true)),
                source: QuotaSource::ProviderReported,
                availability: Availability::Unavailable,
                freshness: DataFreshness::Fresh,
                detail: Some(format!(
                    "OpenAI reports ${total:.2} of API spend over the last 30 days. This is spend, not a subscription quota — the Usage API exposes no plan limit."
                )),
            });
        }
    }

    result.quotas.push(unavailable_quota(
        PROVIDER_ID,
        DISPLAY_NAME,
        Some(TOOL_ID),
        "Rate limit / plan quota",
        WindowType::ProviderSpecific,
        "The OpenAI Usage API does not return subscription or rate-limit quotas. Codex plan limits (5-hour / weekly) are shown by the OpenAI Codex integration from the limits OpenAI sends to Codex.",
        now,
    ));
    result
}

// ---------------------------------------------------------------------------
// Custom OpenAI-compatible endpoint (P2)
// ---------------------------------------------------------------------------

pub const CUSTOM_DISPLAY_NAME: &str = "Custom OpenAI-compatible endpoint";
pub const CUSTOM_TOOL_ID: &str = ToolId::CUSTOM;

#[derive(Default)]
pub struct CustomEndpointAdapter;

impl ProviderAdapter for CustomEndpointAdapter {
    fn id(&self) -> &'static str {
        ProviderId::CUSTOM
    }
    fn display_name(&self) -> &'static str {
        CUSTOM_DISPLAY_NAME
    }
    fn tool_id(&self) -> &'static str {
        CUSTOM_TOOL_ID
    }
    fn requires_credentials(&self) -> bool {
        false
    }
    fn description(&self) -> &'static str {
        "Adapter for any OpenAI-compatible endpoint (self-hosted gateways, Groq, Together, \
         LM Studio, vLLM, …). Configure the base URL and, if required, an API key. The adapter \
         probes standard usage endpoints and reports exactly what the server returns; if the server \
         exposes no usage information, that is stated plainly."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: false,
            local_usage_records: false,
            session_history: false,
            model_breakdown: false,
            cost_estimates: true,
            requires_credentials: false,
            requires_network: true,
        }
    }
    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult {
        collect_custom(ctx)
    }
}

fn collect_custom(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = CustomEndpointAdapter.capabilities();
    let now = ctx.now;
    let base = ctx.config.get("baseUrl").map(|s| s.trim_end_matches('/').to_string());
    let Some(base) = base else {
        return CollectionResult {
            provider_id: ProviderId::CUSTOM.to_string(),
            display_name: CUSTOM_DISPLAY_NAME.to_string(),
            tool_id: CUSTOM_TOOL_ID.to_string(),
            detected: false,
            state: Some(IntegrationState::NeedsConfiguration),
            message: Some("Set a base URL (for example https://api.example.com/v1) in Providers → Custom endpoint → Details.".into()),
            capabilities: caps,
            ..Default::default()
        };
    };
    let sources = vec![format!("{base}/usage"), format!("{base}/models")];
    let mut result = CollectionResult {
        provider_id: ProviderId::CUSTOM.to_string(),
        display_name: CUSTOM_DISPLAY_NAME.to_string(),
        tool_id: CUSTOM_TOOL_ID.to_string(),
        detected: true,
        sources,
        capabilities: caps,
        ..Default::default()
    };

    let mut headers: Vec<(String, String)> = vec![("Accept".into(), "application/json".into())];
    if let Ok(Some(key)) = ctx.secrets.get(&crate::security::secret_ref_for(ProviderId::CUSTOM)) {
        headers.push(("Authorization".into(), bearer(&key)));
    }
    let header_refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

    // Probe 1: /usage (implemented by several OpenAI-compatible gateways)
    match ctx.http.get(&format!("{base}/usage"), &header_refs) {
        Ok(resp) if resp.is_success() => {
            if let Ok(v) = serde_json::from_str::<Value>(&resp.body) {
                let used = v.get("usage").and_then(|u| u.as_f64());
                let limit = v.get("limit").and_then(|u| u.as_f64());
                match (used, limit) {
                    (Some(used), Some(limit)) if limit > 0.0 => {
                        let pct = ((used / limit) * 100.0).clamp(0.0, 100.0);
                        result.quotas.push(QuotaRecord {
                            provider_id: ProviderId::new(ProviderId::CUSTOM),
                            provider_name: CUSTOM_DISPLAY_NAME.to_string(),
                            account_id: Some(base.clone()),
                            plan: None,
                            tool_id: Some(ToolId::new(CUSTOM_TOOL_ID)),
                            model_id: None,
                            label: "Endpoint usage".into(),
                            window_type: WindowType::Custom,
                            window_minutes: None,
                            used_percent: Some(pct),
                            remaining_percent: Some((100.0 - pct).clamp(0.0, 100.0)),
                            resets_at: v.get("resets_at").and_then(|r| r.as_str()).and_then(crate::util_time::normalize_ts),
                            collected_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
                            observed_at: Some(now.to_rfc3339_opts(SecondsFormat::Secs, true)),
                            source: QuotaSource::LocallyEstimated,
                            availability: Availability::Available,
                            freshness: DataFreshness::Fresh,
                            detail: Some(format!(
                                "Computed from the endpoint's own /usage response ({used} of {limit} reported by the server)"
                            )),
                        });
                    }
                    _ => {
                        result.message = Some("The endpoint answered /usage but without numeric usage/limit fields".into());
                    }
                }
            }
            result.state = Some(IntegrationState::Active);
        }
        Ok(resp) => {
            result.state = Some(IntegrationState::Blocked);
            result.message = Some(format!(
                "{base} responded with HTTP {} to /usage. This endpoint does not expose usage information; AI Usage Monitor will not estimate one.",
                resp.status
            ));
            result.quotas.push(unavailable_quota(
                ProviderId::CUSTOM,
                CUSTOM_DISPLAY_NAME,
                Some(CUSTOM_TOOL_ID),
                "Endpoint usage",
                WindowType::Custom,
                "This OpenAI-compatible endpoint does not expose a usage endpoint, so no usage or quota can be read from it.",
                now,
            ));
        }
        Err(e) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("Could not reach {base}: {e}"));
            result.message = result.error.clone();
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
    fn parses_usage_buckets() {
        let raw = r#"{"object":"page","data":[{"object":"bucket","start_time":1798156800,"end_time":1798243200,"results":[{"object":"organization.usage.completions.result","model":"gpt-5","input_tokens":1000,"output_tokens":200,"input_cached_tokens":400,"num_requests":12}]}]}"#;
        let buckets = parse_usage_response(raw);
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].model.as_deref(), Some("gpt-5"));
        assert_eq!(buckets[0].input_tokens, 1000);
        assert_eq!(buckets[0].num_requests, 12);
    }

    #[test]
    fn parses_costs() {
        let raw = r#"{"data":[{"start_time":1798156800,"results":[{"amount":{"value":12.5,"currency":"usd"}}]}]}"#;
        let costs = parse_costs_response(raw);
        assert_eq!(costs, vec![(1798156800, 12.5)]);
    }

    #[test]
    fn needs_configuration_without_key() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenAiApiAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::NeedsConfiguration));
        assert_eq!(http.request_count(), 0);
    }

    #[test]
    fn imports_daily_usage_buckets_as_records() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let usage_body = r#"{"data":[{"start_time":1798156800,"end_time":1798243200,"results":[{"model":"gpt-5","input_tokens":1000,"output_tokens":200,"input_cached_tokens":400,"num_requests":12},{"model":"gpt-5-mini","input_tokens":50,"output_tokens":10,"input_cached_tokens":0,"num_requests":1}]}]}"#;
        let http = MockHttpClient::new()
            .with_json("https://api.openai.com/v1/organization/usage/completions", 200, usage_body)
            .with_json("https://api.openai.com/v1/organization/costs", 200, r#"{"data":[{"start_time":1798156800,"results":[{"amount":{"value":3.5,"currency":"usd"}}]}]}"#);
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for("openai-api"), "sk-admin").unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenAiApiAdapter.collect(&ctx);
        assert_eq!(out.usage.len(), 2);
        assert!(out.usage.iter().all(|u| u.tool_id.as_str() == "openai-api"));
        assert!(out.usage.iter().any(|u| u.model_id == "gpt-5"));
        // cached input is split out of the reported input total
        let gpt5 = out.usage.iter().find(|u| u.model_id == "gpt-5").unwrap();
        assert_eq!(gpt5.tokens.input, 600);
        assert_eq!(gpt5.tokens.cache_read, 400);
        assert_eq!(out.models.len(), 2);
        // no fabricated plan quota
        assert!(out.quotas.iter().any(|q| q.source == QuotaSource::Unavailable));
    }

    #[test]
    fn non_admin_key_error_is_explained() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new().with_json("https://api.openai.com/v1/organization/usage/completions", 403, "{}");
        let secrets = MemorySecretStore::new();
        secrets.set(&crate::security::secret_ref_for("openai-api"), "sk-user").unwrap();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = OpenAiApiAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::Error));
        assert!(out.error.as_deref().unwrap().contains("admin"));
    }

    #[test]
    fn custom_endpoint_needs_a_base_url() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config: Default::default(), http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = CustomEndpointAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::NeedsConfiguration));
    }

    #[test]
    fn custom_endpoint_reports_usage_when_the_server_provides_it() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new().with_json("https://gw.example.com/v1/usage", 200, r#"{"usage":25,"limit":100}"#);
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let config = crate::providers::ProviderConfig::default().with("baseUrl", "https://gw.example.com/v1/");
        let ctx = CollectContext { env: &env, settings: &settings, config, http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = CustomEndpointAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::Active));
        assert_eq!(out.quotas[0].used_percent, Some(25.0));
        assert_eq!(out.quotas[0].source, QuotaSource::LocallyEstimated);
    }

    #[test]
    fn custom_endpoint_without_usage_support_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new().with_json("https://gw.example.com/v1/usage", 404, "not found");
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let config = crate::providers::ProviderConfig::default().with("baseUrl", "https://gw.example.com/v1");
        let ctx = CollectContext { env: &env, settings: &settings, config, http: &http, secrets: &secrets, now: now(), cursors: &cursors };
        let out = CustomEndpointAdapter.collect(&ctx);
        assert_eq!(out.state, Some(IntegrationState::Blocked));
        assert!(out.message.as_deref().unwrap().contains("does not expose"));
    }
}
