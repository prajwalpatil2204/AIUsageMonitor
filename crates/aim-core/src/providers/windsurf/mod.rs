//! Windsurf integration.
//!
//! **Documented limitation:** Windsurf does not publish a public API for
//! individual plan quota (daily/weekly token allowance) or for per-request
//! usage. The figures exist only inside the authenticated editor
//! (`Settings → Plan Info`) and the account web page. This integration
//! therefore:
//!
//! * detects a local Windsurf / Codeium installation so the provider appears in
//!   the dashboard,
//! * states exactly why quota cannot be read,
//! * provides the adapter boundary (configuration, collection, persistence,
//!   status reporting, tests) so that if Windsurf publishes an official API —
//!   or the user has an enterprise endpoint — enabling it is a configuration
//!   change, not a rewrite.
//!
//! AI Usage Monitor does not call Windsurf's private editor endpoints with your
//! session token and does not scrape the dashboard.

use crate::providers::{CollectContext, ProviderAdapter};
use crate::quota::unavailable_quota;
use crate::types::*;

pub const PROVIDER_ID: &str = ProviderId::WINDSURF;
pub const TOOL_ID: &str = ToolId::WINDSURF;
pub const DISPLAY_NAME: &str = "Windsurf";

#[derive(Default)]
pub struct WindsurfAdapter;

impl ProviderAdapter for WindsurfAdapter {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }
    fn display_name(&self) -> &'static str {
        DISPLAY_NAME
    }
    fn tool_id(&self) -> &'static str {
        TOOL_ID
    }
    fn description(&self) -> &'static str {
        "Detects a local Windsurf installation. Windsurf publishes no public API for plan quota or \
         per-request usage, so quota is reported as unavailable with the reason. The adapter boundary \
         is implemented and tested so an official or enterprise endpoint can be added by configuration."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: false,
            local_usage_records: false,
            session_history: false,
            model_breakdown: false,
            cost_estimates: false,
            requires_credentials: true,
            requires_network: true,
        }
    }
    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult {
        collect(ctx)
    }
}

/// Optional enterprise/custom endpoint override. Kept explicit: nothing is
/// called unless the user configured a URL themselves.
pub fn configured_endpoint(ctx: &CollectContext<'_>) -> Option<String> {
    ctx.config.get("usageUrl").map(|s| s.trim_end_matches('/').to_string())
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = WindsurfAdapter.capabilities();
    let now = ctx.now;
    let local_dirs = ctx.env.windsurf_dirs();
    let configured = configured_endpoint(ctx);
    let mut sources: Vec<String> = local_dirs.iter().map(|p| p.display().to_string()).collect();
    if let Some(url) = &configured {
        sources.push(url.clone());
    }
    let installed = local_dirs.iter().any(|d| d.is_dir());

    // A user-configured enterprise endpoint is honoured, and only that.
    if let Some(url) = configured {
        let mut result = CollectionResult {
            provider_id: PROVIDER_ID.to_string(),
            display_name: DISPLAY_NAME.to_string(),
            tool_id: TOOL_ID.to_string(),
            detected: true,
            sources,
            capabilities: caps,
            ..Default::default()
        };
        match ctx.http.get(&url, &[("Accept", "application/json")]) {
            Ok(resp) if resp.is_success() => {
                if let Some(quota) = parse_plan_response(&resp.body, now) {
                    result.quotas.push(quota);
                    result.state = Some(IntegrationState::Active);
                    result.message = Some("Read plan usage from the endpoint you configured".into());
                } else {
                    result.state = Some(IntegrationState::Blocked);
                    result.message = Some("The configured endpoint answered, but its response contained no recognisable plan/usage fields".into());
                }
            }
            Ok(resp) => {
                result.state = Some(IntegrationState::Error);
                result.error = Some(format!("Configured Windsurf endpoint returned HTTP {}", resp.status));
                result.message = result.error.clone();
            }
            Err(e) => {
                result.state = Some(IntegrationState::Error);
                result.error = Some(format!("Could not reach the configured Windsurf endpoint: {e}"));
                result.message = result.error.clone();
            }
        }
        return result;
    }

    if !installed {
        return CollectionResult {
            provider_id: PROVIDER_ID.to_string(),
            display_name: DISPLAY_NAME.to_string(),
            tool_id: TOOL_ID.to_string(),
            detected: false,
            sources,
            state: Some(IntegrationState::NotDetected),
            message: Some("Windsurf not found on this machine".into()),
            capabilities: caps,
            ..Default::default()
        };
    }

    CollectionResult {
        provider_id: PROVIDER_ID.to_string(),
        display_name: DISPLAY_NAME.to_string(),
        tool_id: TOOL_ID.to_string(),
        detected: true,
        sources,
        state: Some(IntegrationState::Blocked),
        message: Some(
            "Windsurf is installed, but Windsurf publishes no public API for plan quota or per-request usage. Your daily/weekly allowance is visible in Windsurf → Settings → Plan Info. AI Usage Monitor will show it automatically if Windsurf publishes an official endpoint, or if you configure an enterprise endpoint URL here."
                .into(),
        ),
        capabilities: caps,
        quotas: vec![unavailable_quota(
            PROVIDER_ID,
            DISPLAY_NAME,
            Some(TOOL_ID),
            "Daily / weekly quota",
            WindowType::Daily,
            "Windsurf does not expose plan quota through a public API. AI Usage Monitor does not scrape the dashboard and does not estimate a percentage.",
            now,
        )],
        ..Default::default()
    }
}

/// Parses a plan/usage response from a user-configured endpoint. Only numeric
/// fields that the server actually returned are used; anything else is ignored.
pub fn parse_plan_response(raw: &str, now: chrono::DateTime<chrono::Utc>) -> Option<QuotaRecord> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let used = v.get("used_percent").and_then(|x| x.as_f64()).or_else(|| v.get("usedPercent").and_then(|x| x.as_f64()));
    let used = used?.clamp(0.0, 100.0);
    let resets_at = v
        .get("resets_at")
        .and_then(|x| x.as_str().and_then(crate::util_time::normalize_ts).or_else(|| x.as_i64().and_then(crate::util_time::from_unix_secs)));
    let window_minutes = v.get("window_minutes").and_then(|x| x.as_i64());
    let window_type = window_minutes.map(WindowType::from_minutes).unwrap_or(WindowType::Daily);
    Some(QuotaRecord {
        provider_id: ProviderId::new(PROVIDER_ID),
        provider_name: DISPLAY_NAME.to_string(),
        account_id: None,
        plan: v.get("plan").and_then(|p| p.as_str()).map(|s| s.to_string()),
        tool_id: Some(ToolId::new(TOOL_ID)),
        model_id: None,
        label: "Plan quota".into(),
        window_type,
        window_minutes,
        used_percent: Some(used),
        remaining_percent: Some((100.0 - used).clamp(0.0, 100.0)),
        resets_at,
        collected_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        observed_at: Some(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        source: QuotaSource::ProviderReported,
        availability: Availability::Available,
        freshness: DataFreshness::Fresh,
        detail: Some("Reported by the endpoint you configured for Windsurf".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{HostOs, PathEnv};
    use crate::providers::common::http::MockHttpClient;
    use crate::security::MemorySecretStore;
    use crate::settings::AppSettings;
    use chrono::TimeZone;
    use std::collections::BTreeMap;

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap()
    }

    fn run(env: &PathEnv, config: crate::providers::ProviderConfig, http: &MockHttpClient) -> CollectionResult {
        let settings = AppSettings::default();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let ctx = CollectContext { env, settings: &settings, config, http, secrets: &secrets, now: now(), cursors: &cursors };
        WindsurfAdapter.collect(&ctx)
    }

    #[test]
    fn absent_windsurf_is_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new();
        let out = run(&env, Default::default(), &http);
        assert!(!out.detected);
        assert_eq!(out.state, Some(IntegrationState::NotDetected));
    }

    #[test]
    fn installed_windsurf_is_reported_as_blocked_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".config").join("Windsurf")).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let http = MockHttpClient::new();
        let out = run(&env, Default::default(), &http);
        assert!(out.detected);
        assert_eq!(out.state, Some(IntegrationState::Blocked));
        assert!(out.message.as_deref().unwrap().contains("no public API"));
        assert!(out.quotas.iter().all(|q| q.used_percent.is_none()));
        assert_eq!(http.request_count(), 0, "no hidden calls to private endpoints");
    }

    #[test]
    fn configured_enterprise_endpoint_is_used_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new()
            .with_json("https://windsurf.corp.example/usage", 200, r#"{"plan":"Teams","used_percent":31.5,"window_minutes":1440,"resets_at":"2026-12-26T00:00:00Z"}"#);
        let cfg = crate::providers::ProviderConfig::default().with("usageUrl", "https://windsurf.corp.example/usage");
        let out = run(&env, cfg, &http);
        assert_eq!(out.state, Some(IntegrationState::Active));
        assert_eq!(out.quotas[0].used_percent, Some(31.5));
        assert_eq!(out.quotas[0].window_type, WindowType::Daily);
    }

    #[test]
    fn unrecognisable_endpoint_response_is_reported_not_invented() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new().with_json("https://windsurf.corp.example/usage", 200, r#"{"hello":"world"}"#);
        let cfg = crate::providers::ProviderConfig::default().with("usageUrl", "https://windsurf.corp.example/usage");
        let out = run(&env, cfg, &http);
        assert_eq!(out.state, Some(IntegrationState::Blocked));
        assert!(out.quotas.is_empty());
    }

    #[test]
    fn error_status_is_surfaced() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let http = MockHttpClient::new().with_json("https://windsurf.corp.example/usage", 500, "boom");
        let cfg = crate::providers::ProviderConfig::default().with("usageUrl", "https://windsurf.corp.example/usage");
        let out = run(&env, cfg, &http);
        assert_eq!(out.state, Some(IntegrationState::Error));
        assert!(out.error.as_deref().unwrap().contains("500"));
    }
}
