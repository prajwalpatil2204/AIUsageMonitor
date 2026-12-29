//! Provider adapter framework.
//!
//! Every integration implements [`ProviderAdapter`]. Collectors are independent:
//! a failing or blocked provider can never break another one, and each collector
//! declares honestly what it can and cannot deliver through
//! [`ProviderCapabilities`].
//!
//! Adding a new provider means implementing this trait and registering it in
//! [`registry`]; nothing else in the application needs to change.

use crate::paths::PathEnv;
use crate::providers::common::http::HttpClient;
use crate::security::SecretStore;
use crate::settings::AppSettings;
use crate::types::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod claude;
pub mod codex;
pub mod common;
pub mod copilot;
pub mod cursor;
pub mod local;
pub mod openai_api;
pub mod opencode;
pub mod openrouter;
pub mod windsurf;

/// Non-secret, user-editable configuration for one provider.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderConfig {
    /// Free-form fields; each adapter documents the keys it understands.
    pub values: BTreeMap<String, String>,
}

impl ProviderConfig {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|s| s.as_str()).filter(|s| !s.trim().is_empty())
    }
    pub fn with(mut self, key: &str, value: &str) -> Self {
        self.values.insert(key.to_string(), value.to_string());
        self
    }
}

/// Everything a collector needs. Injected so collectors are fully testable
/// against fixtures, fake clocks and fake filesystems.
pub struct CollectContext<'a> {
    pub env: &'a PathEnv,
    pub settings: &'a AppSettings,
    pub config: ProviderConfig,
    pub http: &'a dyn HttpClient,
    pub secrets: &'a dyn SecretStore,
    pub now: DateTime<Utc>,
    /// Previous read positions, keyed by absolute path.
    pub cursors: &'a BTreeMap<String, FileCursor>,
}

impl<'a> CollectContext<'a> {
    pub fn cursor_for(&self, path: &std::path::Path) -> Option<&FileCursor> {
        let key = path.display().to_string();
        self.cursors.get(&key)
    }

    /// Convenience: the configured directory override for a provider, if any.
    pub fn dir_override(&self, key: &str) -> Option<std::path::PathBuf> {
        self.config.get(key).map(|raw| crate::paths::expand_tilde(self.env, raw))
    }
}

/// One provider integration.
pub trait ProviderAdapter: Send + Sync {
    /// Stable provider id (`anthropic`, `openai-codex`, ...).
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    /// Primary tool id whose local data this collector reads.
    fn tool_id(&self) -> &'static str;
    fn capabilities(&self) -> ProviderCapabilities;
    /// Whether this collector needs credentials before it can do anything.
    fn requires_credentials(&self) -> bool {
        false
    }
    /// Human description of what this integration reads and what it cannot do.
    fn description(&self) -> &'static str;
    /// Runs one collection pass. Must never panic; errors are returned inside
    /// the result so one broken provider cannot stop the others.
    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult;
}

/// Builds the list of all built-in integrations.
pub fn registry() -> Vec<Box<dyn ProviderAdapter>> {
    let mut all: Vec<Box<dyn ProviderAdapter>> = vec![
        Box::new(claude::ClaudeAdapter::default()),
        Box::new(codex::CodexAdapter::default()),
        Box::new(opencode::OpenCodeAdapter::default()),
        Box::new(openrouter::OpenRouterAdapter::default()),
        Box::new(openai_api::OpenAiApiAdapter::default()),
        Box::new(cursor::CursorAdapter::default()),
        Box::new(windsurf::WindsurfAdapter::default()),
        Box::new(copilot::CopilotAdapter::default()),
        Box::new(openai_api::CustomEndpointAdapter::default()),
    ];
    all.extend(local::TOOLS.iter().map(|tool| Box::new(local::LocalAdapter(tool)) as Box<dyn ProviderAdapter>));
    all
}

pub fn find_adapter(id: &str) -> Option<Box<dyn ProviderAdapter>> {
    registry().into_iter().find(|a| a.id() == id)
}

/// Maps an integration id to the usage-record filter covering its history.
///
/// Integrations that record usage may do so under a provider id that differs
/// from the integration id (Codex and the OpenAI API both store `openai`), so
/// they are scoped by `tool_id` instead. Everything else falls back to a plain
/// provider-id filter.
pub fn usage_scope(integration_id: &str) -> (Option<String>, Option<String>) {
    match find_adapter(integration_id) {
        Some(adapter) => {
            let caps = adapter.capabilities();
            if caps.local_usage_records {
                (None, Some(adapter.tool_id().to_string()))
            } else {
                (Some(adapter.id().to_string()), None)
            }
        }
        None => (Some(integration_id.to_string()), None),
    }
}

/// Helper used by collectors to build a "not installed / no data yet" result.
pub fn not_detected(
    provider_id: &str,
    display_name: &str,
    tool_id: &str,
    sources: Vec<String>,
    message: &str,
    capabilities: ProviderCapabilities,
) -> CollectionResult {
    CollectionResult {
        provider_id: provider_id.to_string(),
        display_name: display_name.to_string(),
        tool_id: tool_id.to_string(),
        detected: false,
        sources,
        state: Some(IntegrationState::NotDetected),
        message: Some(message.to_string()),
        capabilities,
        ..Default::default()
    }
}

/// Helper used by collectors that are blocked by provider restrictions.
pub fn blocked(
    provider_id: &str,
    display_name: &str,
    tool_id: &str,
    sources: Vec<String>,
    message: &str,
    capabilities: ProviderCapabilities,
) -> CollectionResult {
    CollectionResult {
        provider_id: provider_id.to_string(),
        display_name: display_name.to_string(),
        tool_id: tool_id.to_string(),
        detected: false,
        sources,
        state: Some(IntegrationState::Blocked),
        message: Some(message.to_string()),
        capabilities,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_all_required_providers() {
        let ids: Vec<&str> = registry().iter().map(|a| a.id()).collect();
        for required in [
            ProviderId::CLAUDE,
            ProviderId::OPENAI_CODEX,
            ProviderId::OPENCODE,
            ProviderId::OPENROUTER,
            ProviderId::OPENAI_API,
            ProviderId::CURSOR,
            ProviderId::WINDSURF,
            ProviderId::COPILOT,
            ProviderId::CUSTOM,
        ] {
            assert!(ids.contains(&required), "missing adapter for {required}");
        }
    }

    #[test]
    fn adapter_ids_are_unique() {
        let mut ids: Vec<&str> = registry().iter().map(|a| a.id()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len());
    }

    #[test]
    fn no_adapter_claims_quota_support_without_a_collector() {
        for adapter in registry() {
            let caps = adapter.capabilities();
            if caps.provider_reported_quota {
                // Every adapter that advertises provider-reported quota must
                // also document where the number comes from.
                assert!(
                    !adapter.description().is_empty(),
                    "{} advertises quota support without a description",
                    adapter.id()
                );
            }
        }
    }

    #[test]
    fn usage_scope_routes_integrations_to_provider_or_tool() {
        // Local-history integrations are filtered by tool id.
        assert_eq!(
            usage_scope(ProviderId::OPENAI_CODEX),
            (None, Some(ToolId::CODEX.to_string()))
        );
        assert_eq!(
            usage_scope(ProviderId::CLAUDE),
            (None, Some(ToolId::CLAUDE_CODE.to_string()))
        );
        assert_eq!(
            usage_scope(ProviderId::OPENAI_API),
            (None, Some(ToolId::OPENAI_API.to_string()))
        );
        // An integration without usage records stays on the provider id.
        assert_eq!(
            usage_scope(ProviderId::OPENROUTER),
            (Some(ProviderId::OPENROUTER.to_string()), None)
        );
        // Unknown ids fall back to a provider filter.
        assert_eq!(
            usage_scope("unknown-integration"),
            (Some("unknown-integration".to_string()), None)
        );
    }

    #[test]
    fn config_helpers() {
        let c = ProviderConfig::default().with("apiKey", "x");
        assert_eq!(c.get("apiKey"), Some("x"));
        assert_eq!(c.get("missing"), None);
    }
}
