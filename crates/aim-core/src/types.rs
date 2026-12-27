//! Domain types shared by collectors, the quota engine, the usage engine and
//! the UI. Everything here is serialisable with `serde` so the Tauri commands
//! can hand these structures to the React frontend unchanged.
//!
//! A core product rule is encoded in these types: **we never conflate
//! provider-reported quota with locally estimated consumption**. Every quota
//! record carries a [`QuotaSource`] and an [`Availability`] value, so the UI
//! can always tell the user where a number came from — or that no number is
//! available.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Stable identifier of an AI provider / integration.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProviderId(pub String);

impl ProviderId {
    pub const CLAUDE: &'static str = "anthropic";
    pub const OPENAI_CODEX: &'static str = "openai-codex";
    pub const OPENCODE: &'static str = "opencode";
    pub const OPENROUTER: &'static str = "openrouter";
    pub const OPENAI_API: &'static str = "openai-api";
    pub const CURSOR: &'static str = "cursor";
    pub const WINDSURF: &'static str = "windsurf";
    pub const COPILOT: &'static str = "github-copilot";
    pub const CUSTOM: &'static str = "custom-openai";

    pub fn new(id: impl Into<String>) -> Self {
        ProviderId(id.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The application that produced a usage record.
///
/// This is deliberately separate from the *provider* that served the request:
/// `OpenCode → OpenRouter → DeepSeek` is tool `opencode`, provider
/// `openrouter`, model `deepseek/...`. Usage is never attributed to the wrong
/// provider just because it was produced by a multi-provider tool.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolId(pub String);

impl ToolId {
    pub const CLAUDE_CODE: &'static str = "claude-code";
    pub const CODEX: &'static str = "codex-cli";
    pub const OPENCODE: &'static str = "opencode";
    pub const OPENROUTER: &'static str = "openrouter";
    pub const OPENAI_API: &'static str = "openai-api";
    pub const CURSOR: &'static str = "cursor";
    pub const WINDSURF: &'static str = "windsurf";
    pub const COPILOT: &'static str = "github-copilot";
    pub const CUSTOM: &'static str = "custom-endpoint";

    pub fn new(id: impl Into<String>) -> Self {
        ToolId(id.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ToolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Kind of usage window a quota applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowType {
    FiveHour,
    Session,
    Daily,
    Weekly,
    Monthly,
    ModelSpecific,
    ProviderSpecific,
    Custom,
}

impl WindowType {
    pub fn as_str(&self) -> &'static str {
        match self {
            WindowType::FiveHour => "five-hour",
            WindowType::Session => "session",
            WindowType::Daily => "daily",
            WindowType::Weekly => "weekly",
            WindowType::Monthly => "monthly",
            WindowType::ModelSpecific => "model-specific",
            WindowType::ProviderSpecific => "provider-specific",
            WindowType::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> WindowType {
        match s {
            "five-hour" | "five_hour" | "5h" => WindowType::FiveHour,
            "session" => WindowType::Session,
            "daily" => WindowType::Daily,
            "weekly" | "seven-day" | "7d" => WindowType::Weekly,
            "monthly" => WindowType::Monthly,
            "model-specific" => WindowType::ModelSpecific,
            "provider-specific" => WindowType::ProviderSpecific,
            _ => WindowType::Custom,
        }
    }

    /// Human label used by the overlay, e.g. "5-hour limit".
    pub fn label(&self) -> &'static str {
        match self {
            WindowType::FiveHour => "5-hour limit",
            WindowType::Session => "Session",
            WindowType::Daily => "Daily",
            WindowType::Weekly => "Weekly",
            WindowType::Monthly => "Monthly",
            WindowType::ModelSpecific => "Model-specific",
            WindowType::ProviderSpecific => "Provider-specific",
            WindowType::Custom => "Custom window",
        }
    }

    /// Classifies a provider-supplied window length in minutes.
    ///
    /// Codex reports `window_minutes: 300` for the five-hour window and
    /// `10080` for the weekly one; both are matched here. Unknown lengths
    /// become [`WindowType::Custom`] and keep their real duration.
    pub fn from_minutes(minutes: i64) -> WindowType {
        match minutes {
            300 => WindowType::FiveHour,
            10080 => WindowType::Weekly,
            1440 => WindowType::Daily,
            m if (42_000..=44_640).contains(&m) => WindowType::Monthly,
            _ => WindowType::Custom,
        }
    }
}

/// Where a quota figure came from. This is the heart of the product's honesty
/// requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuotaSource {
    /// The provider itself reported the percentage/limit (e.g. Codex writes the
    /// server's `rate_limits` into its session log).
    ProviderReported,
    /// Derived by us from local records using an explicit, documented,
    /// provider-specific calculation (e.g. credit limit reported by OpenRouter
    /// vs. reported usage). Never produced by converting tokens into a
    /// subscription percentage.
    LocallyEstimated,
    /// An API-equivalent cost estimate computed from published list prices.
    /// This is *not* a subscription quota.
    ApiEquivalentCost,
    /// Nothing is available for this field.
    Unavailable,
}

impl QuotaSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            QuotaSource::ProviderReported => "provider-reported",
            QuotaSource::LocallyEstimated => "locally-estimated",
            QuotaSource::ApiEquivalentCost => "api-equivalent-cost",
            QuotaSource::Unavailable => "unavailable",
        }
    }

    pub fn parse(s: &str) -> QuotaSource {
        match s {
            "provider-reported" => QuotaSource::ProviderReported,
            "locally-estimated" => QuotaSource::LocallyEstimated,
            "api-equivalent-cost" => QuotaSource::ApiEquivalentCost,
            _ => QuotaSource::Unavailable,
        }
    }

    pub fn is_authoritative(&self) -> bool {
        matches!(self, QuotaSource::ProviderReported)
    }
}

/// Whether a quota record currently carries usable data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Availability {
    /// Fresh, usable number.
    Available,
    /// A number exists but is older than the freshness threshold.
    Stale,
    /// The integration works but the provider does not expose this figure.
    Unavailable,
    /// Collection failed (auth, IO, endpoint error...).
    Error,
    /// The window has rolled over since it was recorded; usage is back to 0.
    Reset,
}

impl Availability {
    pub fn as_str(&self) -> &'static str {
        match self {
            Availability::Available => "available",
            Availability::Stale => "stale",
            Availability::Unavailable => "unavailable",
            Availability::Error => "error",
            Availability::Reset => "reset",
        }
    }

    pub fn parse(s: &str) -> Availability {
        match s {
            "available" => Availability::Available,
            "stale" => Availability::Stale,
            "error" => Availability::Error,
            "reset" => Availability::Reset,
            _ => Availability::Unavailable,
        }
    }

    pub fn has_number(&self) -> bool {
        matches!(self, Availability::Available | Availability::Stale | Availability::Reset)
    }
}

/// How fresh a piece of collected data is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DataFreshness {
    Fresh,
    Stale,
    Unknown,
}

/// One quota window observation. Percentages are always 0..=100.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaRecord {
    pub provider_id: ProviderId,
    pub provider_name: String,
    pub account_id: Option<String>,
    pub plan: Option<String>,
    pub tool_id: Option<ToolId>,
    /// Model identifier when the quota applies to one specific model.
    pub model_id: Option<String>,
    /// Human label for the window ("All models", "5-hour limit", ...).
    pub label: String,
    pub window_type: WindowType,
    /// Window length in minutes when the provider reported it.
    pub window_minutes: Option<i64>,
    pub used_percent: Option<f64>,
    pub remaining_percent: Option<f64>,
    /// RFC3339 UTC timestamp of the next reset, when known.
    pub resets_at: Option<String>,
    /// RFC3339 UTC timestamp when this observation was collected.
    pub collected_at: String,
    /// RFC3339 UTC timestamp of the underlying provider reading (may be older
    /// than `collected_at`, e.g. Codex only writes limits while it runs).
    pub observed_at: Option<String>,
    pub source: QuotaSource,
    pub availability: Availability,
    pub freshness: DataFreshness,
    /// Free-form, user-facing explanation of where the number comes from.
    pub detail: Option<String>,
}

impl QuotaRecord {
    /// True when the record carries a percentage the UI may draw.
    pub fn has_value(&self) -> bool {
        self.used_percent.is_some() && self.availability.has_number()
    }

    pub fn clamped_used(&self) -> Option<f64> {
        self.used_percent.map(|p| p.clamp(0.0, 100.0))
    }
}

/// Token counts of a single request/response, as reported by the provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// Subset of `output` when a provider reports reasoning tokens separately.
    pub reasoning: i64,
}

impl TokenCounts {
    pub fn total(&self) -> i64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
    pub fn add_assign(&mut self, other: &TokenCounts) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.reasoning += other.reasoning;
    }
}

/// A single normalised usage record (one model response / API request).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecord {
    /// Stable dedupe key. Re-reading the same source never duplicates a row.
    pub dedupe_key: String,
    /// Application that produced the record (`opencode`, `claude-code`, ...).
    pub tool_id: ToolId,
    /// Application the request was made from when that is not `tool_id` itself:
    /// OpenCode drives Claude through Claude Code, which writes the record. The
    /// record is stored once and listed under both applications.
    #[serde(default)]
    pub via_tool_id: Option<ToolId>,
    /// Provider that actually served the request (`anthropic`, `openrouter`,
    /// `openai`, `deepseek`, ...). For multi-provider tools this is *not* the
    /// tool id.
    pub provider_id: ProviderId,
    /// Model identifier exactly as the provider/tool reported it. Never
    /// rewritten, never guessed from the provider name.
    pub model_id: String,
    /// Display name for the model (registry-derived, falls back to the id).
    pub model_display_name: String,
    pub session_id: Option<String>,
    pub request_id: Option<String>,
    pub project: Option<String>,
    pub timestamp: String,
    pub tokens: TokenCounts,
    /// Cost reported by the tool itself (OpenCode records one), if any.
    pub reported_cost_usd: Option<f64>,
    /// API-equivalent cost computed by our pricing engine, if prices are known.
    pub estimated_cost_usd: Option<f64>,
    pub cost_source: QuotaSource,
}

/// Normalised session metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSession {
    pub session_id: String,
    pub tool_id: ToolId,
    pub provider_id: ProviderId,
    pub project: Option<String>,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub last_activity_at: Option<String>,
    /// Distinct model ids seen in this session, most recent last. Model changes
    /// inside one session are preserved, not collapsed.
    pub models: Vec<String>,
}

/// Health of one integration, shown on the Providers page.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub provider_id: ProviderId,
    pub display_name: String,
    pub tool_id: ToolId,
    pub enabled: bool,
    /// Whether local data / credentials were found.
    pub detected: bool,
    pub collecting: bool,
    pub last_success_at: Option<String>,
    pub last_attempt_at: Option<String>,
    pub last_error: Option<String>,
    /// Data locations that were inspected (for diagnostics, no secrets).
    pub sources: Vec<String>,
    pub plan: Option<String>,
    pub account_label: Option<String>,
    pub capabilities: ProviderCapabilities,
    pub records_collected: i64,
    pub status: IntegrationState,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IntegrationState {
    /// Working and returning data.
    Active,
    /// Working, but nothing has been used yet.
    Idle,
    /// Enabled but no data/credentials found on this machine.
    NotDetected,
    /// The provider blocks this kind of data (documented limitation).
    Blocked,
    /// Last collection attempt failed.
    Error,
    /// Turned off by the user.
    Disabled,
    /// Requires configuration (API key, username, ...).
    NeedsConfiguration,
}

impl IntegrationState {
    pub fn as_str(&self) -> &'static str {
        match self {
            IntegrationState::Active => "active",
            IntegrationState::Idle => "idle",
            IntegrationState::NotDetected => "not-detected",
            IntegrationState::Blocked => "blocked",
            IntegrationState::Error => "error",
            IntegrationState::Disabled => "disabled",
            IntegrationState::NeedsConfiguration => "needs-configuration",
        }
    }
    pub fn parse(s: &str) -> IntegrationState {
        match s {
            "active" => IntegrationState::Active,
            "idle" => IntegrationState::Idle,
            "not-detected" => IntegrationState::NotDetected,
            "blocked" => IntegrationState::Blocked,
            "error" => IntegrationState::Error,
            "disabled" => IntegrationState::Disabled,
            "needs-configuration" => IntegrationState::NeedsConfiguration,
            _ => IntegrationState::NotDetected,
        }
    }
}

/// What an integration can actually deliver. Used by the UI so that we never
/// advertise quota support where only token usage is available.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapabilities {
    /// Provider-reported subscription quota percentages.
    pub provider_reported_quota: bool,
    /// Local token/request usage records.
    pub local_usage_records: bool,
    /// Session history.
    pub session_history: bool,
    /// Model-level breakdown.
    pub model_breakdown: bool,
    /// API-equivalent cost estimates.
    pub cost_estimates: bool,
    /// Requires an API key / token supplied by the user.
    pub requires_credentials: bool,
    /// Talks to the network.
    pub requires_network: bool,
}

/// Result of running one collector once.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionResult {
    pub provider_id: String,
    pub display_name: String,
    pub tool_id: String,
    pub detected: bool,
    pub plan: Option<String>,
    pub account_label: Option<String>,
    pub sources: Vec<String>,
    pub quotas: Vec<QuotaRecord>,
    pub usage: Vec<UsageRecord>,
    pub sessions: Vec<UsageSession>,
    pub models: Vec<DiscoveredModel>,
    pub capabilities: ProviderCapabilities,
    pub state: Option<IntegrationState>,
    pub message: Option<String>,
    pub error: Option<String>,
    /// Source files that were read, with their read offsets, so the next run can
    /// resume incrementally.
    pub cursors: Vec<FileCursor>,
}

impl CollectionResult {
    pub fn empty(provider_id: &str, display_name: &str, tool_id: &str) -> Self {
        CollectionResult {
            provider_id: provider_id.to_string(),
            display_name: display_name.to_string(),
            tool_id: tool_id.to_string(),
            ..Default::default()
        }
    }
}

/// Incremental read position inside a source file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCursor {
    pub path: String,
    pub offset: u64,
    /// Size/mtime fingerprint used to detect truncation or replacement.
    pub size: u64,
    pub mtime_ms: Option<i64>,
}

/// A model discovered from real usage data (drives the dynamic model registry).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModel {
    pub provider_id: ProviderId,
    pub model_id: String,
    pub display_name: String,
    pub first_seen_at: Option<String>,
    pub last_seen_at: Option<String>,
}

/// Severity of an alert / notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlertKind {
    Threshold,
    QuotaReset,
    ProviderDisconnected,
    CollectionFailure,
    StaleData,
}

impl AlertKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AlertKind::Threshold => "threshold",
            AlertKind::QuotaReset => "quota-reset",
            AlertKind::ProviderDisconnected => "provider-disconnected",
            AlertKind::CollectionFailure => "collection-failure",
            AlertKind::StaleData => "stale-data",
        }
    }
    pub fn parse(s: &str) -> AlertKind {
        match s {
            "threshold" => AlertKind::Threshold,
            "quota-reset" => AlertKind::QuotaReset,
            "provider-disconnected" => AlertKind::ProviderDisconnected,
            "collection-failure" => AlertKind::CollectionFailure,
            _ => AlertKind::StaleData,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    Light,
    Dark,
    System,
}

impl Theme {
    pub fn as_str(&self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
            Theme::System => "system",
        }
    }
    pub fn parse(s: &str) -> Theme {
        match s {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        }
    }
}
