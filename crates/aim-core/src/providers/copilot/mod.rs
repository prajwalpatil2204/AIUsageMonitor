//! GitHub Copilot integration.
//!
//! **Official interface used:** the GitHub REST billing usage API
//! (`GET /users/{username}/settings/billing/premium_request/usage`, or the
//! `/organizations/{org}/…` variant), authenticated with a personal access
//! token. It returns provider-reported `usageItems` per product/SKU/model with
//! `grossQuantity`, `netQuantity`, `grossAmount` and `netAmount`.
//!
//! **Honesty about quota:** GitHub reports *usage* through this endpoint but
//! does not return the included monthly allowance of your plan. The used
//! percentage is therefore only shown when you enter your plan's included
//! allowance in Providers → GitHub Copilot → Details (a documented,
//! user-supplied plan parameter over provider-reported usage, labelled
//! `locally-estimated`). Without it, real usage figures are shown and the
//! percentage is reported as unavailable.

use crate::providers::common::http::bearer;
use crate::providers::{CollectContext, ProviderAdapter};
use crate::types::*;
use chrono::SecondsFormat;
use serde_json::Value;

pub const PROVIDER_ID: &str = ProviderId::COPILOT;
pub const TOOL_ID: &str = ToolId::COPILOT;
pub const DISPLAY_NAME: &str = "GitHub Copilot";

const API_BASE: &str = "https://api.github.com";
const API_VERSION: &str = "2026-03-10";

#[derive(Default)]
pub struct CopilotAdapter;

impl ProviderAdapter for CopilotAdapter {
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
        "Reads provider-reported premium-request / AI-credit usage from GitHub's billing usage API \
         using a personal access token. The included monthly allowance of your plan is not returned \
         by GitHub, so a percentage is only shown once you enter that allowance yourself."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: true,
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
pub struct CopilotUsageItem {
    pub product: String,
    pub sku: String,
    pub model: Option<String>,
    pub unit_type: Option<String>,
    pub gross_quantity: f64,
    pub net_quantity: f64,
    pub net_amount: f64,
}

pub fn parse_usage_items(raw: &str) -> Vec<CopilotUsageItem> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(raw) else { return out };
    let Some(items) = v.get("usageItems").and_then(|i| i.as_array()) else { return out };
    for item in items {
        let num = |k: &str| item.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
        out.push(CopilotUsageItem {
            product: item.get("product").and_then(|x| x.as_str()).unwrap_or("Copilot").to_string(),
            sku: item.get("sku").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            model: item.get("model").and_then(|x| x.as_str()).map(|s| s.to_string()),
            unit_type: item.get("unitType").and_then(|x| x.as_str()).map(|s| s.to_string()),
            gross_quantity: num("grossQuantity"),
            net_quantity: num("netQuantity"),
            net_amount: num("netAmount"),
        });
    }
    out
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = CopilotAdapter.capabilities();
    let now = ctx.now;
    let username = ctx.config.get("username").map(|s| s.to_string());
    let org = ctx.config.get("organization").map(|s| s.to_string());
    let allowance_requests: Option<f64> = ctx.config.get("includedPremiumRequests").and_then(|s| s.parse::<f64>().ok());
    let allowance_credits: Option<f64> = ctx.config.get("includedCreditsUsd").and_then(|s| s.parse::<f64>().ok());

    let path = match (&org, &username) {
        (Some(o), _) => format!("/organizations/{o}/settings/billing/premium_request/usage"),
        (None, Some(u)) => format!("/users/{u}/settings/billing/premium_request/usage"),
        (None, None) => String::new(),
    };
    let sources = vec![format!("{API_BASE}{path}")];

    let token = ctx.secrets.get(&crate::security::secret_ref_for(PROVIDER_ID)).ok().flatten();
    let Some(token) = token else {
        return CollectionResult {
            provider_id: PROVIDER_ID.to_string(),
            display_name: DISPLAY_NAME.to_string(),
            tool_id: TOOL_ID.to_string(),
            detected: false,
            sources,
            state: Some(IntegrationState::NeedsConfiguration),
            message: Some(
                "Add a GitHub personal access token (billing read access) and your GitHub username in Providers → GitHub Copilot → Details to import provider-reported Copilot usage."
                    .into(),
            ),
            capabilities: caps,
            ..Default::default()
        };
    };
    if path.is_empty() {
        return CollectionResult {
            provider_id: PROVIDER_ID.to_string(),
            display_name: DISPLAY_NAME.to_string(),
            tool_id: TOOL_ID.to_string(),
            detected: true,
            sources,
            state: Some(IntegrationState::NeedsConfiguration),
            message: Some("Set your GitHub username (or organisation) in Providers → GitHub Copilot → Details.".into()),
            capabilities: caps,
            ..Default::default()
        };
    }

    let mut result = CollectionResult {
        provider_id: PROVIDER_ID.to_string(),
        display_name: DISPLAY_NAME.to_string(),
        tool_id: TOOL_ID.to_string(),
        detected: true,
        sources,
        capabilities: caps,
        account_label: org.clone().or_else(|| username.clone()),
        ..Default::default()
    };

    let auth = bearer(&token);
    let headers = [
        ("Authorization", auth.as_str()),
        ("Accept", "application/vnd.github+json"),
        ("X-GitHub-Api-Version", API_VERSION),
    ];

    match ctx.http.get(&format!("{API_BASE}{path}"), &headers) {
        Ok(resp) if resp.is_success() => {
            let items = parse_usage_items(&resp.body);
            let total_requests: f64 = items.iter().map(|i| i.gross_quantity).sum();
            let total_amount: f64 = items.iter().map(|i| i.net_amount).sum();

            // Token-level usage records per model, as reported by GitHub.
            let mut models: std::collections::HashMap<String, DiscoveredModel> = std::collections::HashMap::new();
            for item in &items {
                let Some(model) = item.model.clone() else { continue };
                if item.gross_quantity <= 0.0 && item.net_amount <= 0.0 {
                    continue;
                }
                let model_display = crate::models::friendly_display_name("github-copilot", &model);
                models.entry(model.clone()).or_insert_with(|| DiscoveredModel {
                    provider_id: ProviderId::new(PROVIDER_ID),
                    model_id: model.clone(),
                    display_name: model_display.clone(),
                    first_seen_at: Some(now.to_rfc3339_opts(SecondsFormat::Secs, true)),
                    last_seen_at: Some(now.to_rfc3339_opts(SecondsFormat::Secs, true)),
                });
                result.usage.push(UsageRecord {
                    dedupe_key: format!("copilot:{}:{}:{}", now.format("%Y-%m"), model, item.sku),
                    tool_id: ToolId::new(TOOL_ID),
                    provider_id: ProviderId::new(PROVIDER_ID),
                    model_id: model.clone(),
                    model_display_name: model_display,
                    session_id: None,
                    request_id: None,
                    project: None,
                    timestamp: now.to_rfc3339_opts(SecondsFormat::Secs, true),
                    tokens: TokenCounts::default(),
                    reported_cost_usd: if item.net_amount > 0.0 { Some(item.net_amount) } else { None },
                    estimated_cost_usd: if item.net_amount > 0.0 { Some(item.net_amount) } else { None },
                    via_tool_id: None,
                    cost_source: if item.net_amount > 0.0 { QuotaSource::ProviderReported } else { QuotaSource::Unavailable },
                });
            }
            result.models = models.into_values().collect();

            let period = now.format("%Y-%m").to_string();
            let detail_usage = format!(
                "GitHub reported {total_requests:.0} premium request(s) and ${total_amount:.2} of Copilot usage for {period}"
            );

            let (used_pct, remaining_pct, source, availability, label, detail) = match (allowance_credits, allowance_requests) {
                (Some(credits), _) if credits > 0.0 => {
                    let pct = ((total_amount / credits) * 100.0).clamp(0.0, 100.0);
                    (
                        Some(pct),
                        Some((100.0 - pct).clamp(0.0, 100.0)),
                        QuotaSource::LocallyEstimated,
                        Availability::Available,
                        "Monthly AI credits".to_string(),
                        format!("{detail_usage}; your configured plan allowance is ${credits:.2} per month"),
                    )
                }
                (None, Some(requests)) if requests > 0.0 => {
                    let pct = ((total_requests / requests) * 100.0).clamp(0.0, 100.0);
                    (
                        Some(pct),
                        Some((100.0 - pct).clamp(0.0, 100.0)),
                        QuotaSource::LocallyEstimated,
                        Availability::Available,
                        "Monthly premium requests".to_string(),
                        format!("{detail_usage}; your configured plan allowance is {requests:.0} requests per month"),
                    )
                }
                _ => (
                    None,
                    None,
                    QuotaSource::ProviderReported,
                    Availability::Unavailable,
                    "Monthly included usage".to_string(),
                    format!("{detail_usage}. GitHub does not return your plan's included allowance — enter it in Providers → GitHub Copilot → Details to see a percentage."),
                ),
            };

            result.quotas.push(QuotaRecord {
                provider_id: ProviderId::new(PROVIDER_ID),
                provider_name: DISPLAY_NAME.to_string(),
                account_id: result.account_label.clone(),
                plan: None,
                tool_id: Some(ToolId::new(TOOL_ID)),
                model_id: None,
                label,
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
            result.state = Some(IntegrationState::Active);
            result.message = Some(format!("Imported {} Copilot usage item(s)", items.len()));
        }
        Ok(resp) => {
            let hint = match resp.status {
                403 => "the token needs billing read permission (and, for organisations, admin access)",
                404 => "no Copilot billing data found for that user/organisation, or the plan is billed through an organisation",
                _ => "GitHub rejected the billing usage request",
            };
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("GitHub API returned HTTP {} — {hint}", resp.status));
            result.message = result.error.clone();
        }
        Err(e) => {
            result.state = Some(IntegrationState::Error);
            result.error = Some(format!("Could not reach the GitHub API: {e}"));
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

    const BODY: &str = r#"{"timePeriod":{"year":2026,"month":12},"user":"monalisa","usageItems":[{"product":"Copilot","sku":"Copilot Premium Request","model":"gpt-5","unitType":"requests","pricePerUnit":0.04,"grossQuantity":100,"grossAmount":4,"discountQuantity":0,"discountAmount":0,"netQuantity":100,"netAmount":4},{"product":"Copilot","sku":"Copilot Premium Request","model":"claude-sonnet-4-5","unitType":"requests","pricePerUnit":0.04,"grossQuantity":50,"grossAmount":2,"netQuantity":50,"netAmount":2}]}"#;

    fn run(config: crate::providers::ProviderConfig, http: &MockHttpClient, with_token: bool) -> CollectionResult {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let secrets = MemorySecretStore::new();
        if with_token {
            secrets.set(&crate::security::secret_ref_for("github-copilot"), "ghp_test").unwrap();
        }
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env: &env, settings: &settings, config, http, secrets: &secrets, now: now(), cursors: &cursors };
        CopilotAdapter.collect(&ctx)
    }

    #[test]
    fn parses_usage_items() {
        let items = parse_usage_items(BODY);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].model.as_deref(), Some("gpt-5"));
        assert_eq!(items[0].gross_quantity, 100.0);
        assert_eq!(items[1].net_amount, 2.0);
    }

    #[test]
    fn needs_token() {
        let http = MockHttpClient::new();
        let out = run(Default::default(), &http, false);
        assert_eq!(out.state, Some(IntegrationState::NeedsConfiguration));
        assert_eq!(http.request_count(), 0);
    }

    #[test]
    fn needs_username() {
        let http = MockHttpClient::new();
        let out = run(Default::default(), &http, true);
        assert_eq!(out.state, Some(IntegrationState::NeedsConfiguration));
        assert!(out.message.as_deref().unwrap().contains("username"));
    }

    #[test]
    fn reports_usage_without_inventing_a_percentage() {
        let http = MockHttpClient::new()
            .with_json("https://api.github.com/users/monalisa/settings/billing/premium_request/usage", 200, BODY);
        let cfg = crate::providers::ProviderConfig::default().with("username", "monalisa");
        let out = run(cfg, &http, true);
        assert_eq!(out.state, Some(IntegrationState::Active));
        assert_eq!(out.usage.len(), 2);
        assert!(out.usage.iter().any(|u| u.model_id == "gpt-5"));
        assert!(out.usage.iter().any(|u| u.model_id == "claude-sonnet-4-5"));
        let q = &out.quotas[0];
        assert!(q.used_percent.is_none(), "no allowance configured -> no percentage");
        assert!(q.detail.as_deref().unwrap().contains("150 premium request"));
    }

    #[test]
    fn percentage_only_after_the_user_supplies_the_allowance() {
        let http = MockHttpClient::new()
            .with_json("https://api.github.com/users/monalisa/settings/billing/premium_request/usage", 200, BODY);
        let cfg = crate::providers::ProviderConfig::default()
            .with("username", "monalisa")
            .with("includedPremiumRequests", "300");
        let out = run(cfg, &http, true);
        let q = &out.quotas[0];
        assert_eq!(q.used_percent, Some(50.0));
        assert_eq!(q.source, QuotaSource::LocallyEstimated);
        assert!(q.detail.as_deref().unwrap().contains("your configured plan allowance"));
    }

    #[test]
    fn organisation_endpoint_is_used_when_configured() {
        let http = MockHttpClient::new()
            .with_json("https://api.github.com/organizations/acme/settings/billing/premium_request/usage", 200, BODY);
        let cfg = crate::providers::ProviderConfig::default().with("organization", "acme");
        let out = run(cfg, &http, true);
        assert_eq!(out.state, Some(IntegrationState::Active));
        assert_eq!(out.account_label.as_deref(), Some("acme"));
    }

    #[test]
    fn permission_errors_are_explained() {
        let http = MockHttpClient::new()
            .with_json("https://api.github.com/users/monalisa/settings/billing/premium_request/usage", 403, "{}");
        let cfg = crate::providers::ProviderConfig::default().with("username", "monalisa");
        let out = run(cfg, &http, true);
        assert_eq!(out.state, Some(IntegrationState::Error));
        assert!(out.error.as_deref().unwrap().contains("billing read permission"));
    }
}
