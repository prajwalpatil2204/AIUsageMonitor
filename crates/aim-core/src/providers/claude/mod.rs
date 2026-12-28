//! Claude Code / Anthropic collector.
//!
//! **What is collected (verified against Claude Code's on-disk formats):**
//! * Token usage per assistant response from the JSONL transcripts Claude Code
//!   writes to `~/.claude/projects/<project>/<session>.jsonl` (plus
//!   `<session>/subagents/*.jsonl`): input, output, cache-creation (split into
//!   5-minute and 1-hour writes when present) and cache-read tokens, model id,
//!   message id, request id, session id and timestamp.
//! * Session metadata (project directory, session id, first/last activity).
//! * Subscription plan and a masked account label from `~/.claude.json`
//!   (`oauthAccount.subscriptionType`), read-only.
//!
//! **What is *not* claimed:** Anthropic does not publish subscription limits as
//! token numbers, and local transcripts do not contain quota percentages. This
//! collector therefore **never** converts tokens into a quota percentage.
//! Provider-reported 5-hour / weekly percentages come from one of two places:
//! the reading OpenCode stores with each finished Claude reply (see
//! [`parse_opencode_limits`]), or the opt-in status-line bridge (see
//! [`parse_statusline_bridge`]), which reads the JSON Claude Code pipes to a
//! status-line command. The most recent reading wins. The application
//! never edits `~/.claude` itself; the Providers page shows the snippet the
//! user can add manually.

use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::jsonl::read_jsonl_since;
use crate::providers::{not_detected, CollectContext, ProviderAdapter};
use crate::quota::{provider_reported_quota, unavailable_quota};
use crate::types::*;
use crate::util_time::{normalize_ts, now_utc, parse_ts};
use chrono::{DateTime, SecondsFormat, Utc};
use memchr::memmem::Finder;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

pub const PROVIDER_ID: &str = ProviderId::CLAUDE;
pub const TOOL_ID: &str = ToolId::CLAUDE_CODE;
pub const DISPLAY_NAME: &str = "Claude Code";
/// File the status-line bridge writes inside the bridge directory.
pub const STATUSLINE_BRIDGE_FILE: &str = "claude-statusline.json";

#[derive(Default)]
pub struct ClaudeAdapter;

impl ProviderAdapter for ClaudeAdapter {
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
        "Reads Claude Code session transcripts under ~/.claude/projects for token and model usage. \
         The 5-hour and weekly limits are shown when you use Claude through OpenCode, or when you \
         set up the optional status-line bridge."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: true, // via OpenCode or the opt-in status-line bridge
            local_usage_records: true,
            session_history: true,
            model_breakdown: true,
            cost_estimates: true,
            requires_credentials: false,
            requires_network: false,
        }
    }

    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult {
        collect(ctx)
    }
}

/// One assistant response parsed from a transcript line.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeUsageEntry {
    pub dedupe_key: String,
    pub message_id: String,
    pub request_id: Option<String>,
    pub session_id: String,
    pub model: String,
    pub timestamp: String,
    pub project: Option<String>,
    pub cwd: Option<String>,
    /// True when OpenCode started the Claude Code process for this request.
    pub via_opencode: bool,
    pub tokens: TokenCounts,
}

/// The parts of a transcript line that are used.
const TRANSCRIPT_FIELDS: Keep = Keep::Fields(&[
    ("type", Keep::All),
    ("timestamp", Keep::All),
    ("sessionId", Keep::All),
    ("requestId", Keep::All),
    ("cwd", Keep::All),
    ("entrypoint", Keep::All),
    ("message", Keep::Fields(&[("id", Keep::All), ("model", Keep::All), ("usage", Keep::All)])),
]);

/// Parses a single transcript line. Returns `None` for every line that is not a
/// billable assistant response (Claude Code writes many other event types).
pub fn parse_transcript_line(line: &str, fallback_session: &str) -> Option<ClaudeUsageEntry> {
    let v = parse_kept(line, TRANSCRIPT_FIELDS).ok()?;
    if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
        return None;
    }
    let message = v.get("message")?;
    let usage = message.get("usage")?;
    let model = message.get("model").and_then(|m| m.as_str()).unwrap_or("").trim().to_string();
    // `<synthetic>` replies are written by Claude Code itself and carry no usage.
    if model.is_empty() || model == "<synthetic>" {
        return None;
    }
    let get_i64 = |obj: &Value, key: &str| -> i64 { obj.get(key).and_then(|x| x.as_i64()).unwrap_or(0) };

    let input = get_i64(usage, "input_tokens");
    let output = get_i64(usage, "output_tokens");
    let cache_create_total = get_i64(usage, "cache_creation_input_tokens");
    let cache_read = get_i64(usage, "cache_read_input_tokens");

    let cache_write = match usage.get("cache_creation") {
        Some(cc) if cc.is_object() => {
            let e5 = get_i64(cc, "ephemeral_5m_input_tokens");
            let e1 = get_i64(cc, "ephemeral_1h_input_tokens");
            if e5 + e1 > 0 { e5 + e1 } else { cache_create_total }
        }
        _ => cache_create_total,
    };

    let tokens = TokenCounts { input, output, cache_read, cache_write, reasoning: 0 };
    if tokens.is_empty() {
        return None;
    }

    let message_id = message.get("id").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let request_id = v.get("requestId").and_then(|r| r.as_str()).map(|s| s.to_string());
    let session_id = v
        .get("sessionId")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| fallback_session.to_string());
    let timestamp = v
        .get("timestamp")
        .and_then(|t| t.as_str())
        .and_then(normalize_ts)
        .unwrap_or_else(now_utc);
    let cwd = v.get("cwd").and_then(|c| c.as_str()).map(|s| s.to_string());
    let project = cwd.as_deref().map(project_label_from_cwd);
    let via_opencode = v.get("entrypoint").and_then(|e| e.as_str()) == Some("opencode");

    let dedupe_key = match (&request_id, message_id.is_empty()) {
        (Some(req), false) => format!("claude:{message_id}:{req}"),
        (None, false) => format!("claude:{session_id}:{message_id}"),
        _ => format!("claude:{session_id}:{timestamp}:{output}"),
    };

    Some(ClaudeUsageEntry {
        dedupe_key,
        message_id,
        request_id,
        session_id,
        model,
        timestamp,
        project,
        cwd,
        via_opencode,
        tokens,
    })
}

/// `-Users-dev-code-myapp` → `myapp`; `/home/dev/code/myapp` → `myapp`.
pub fn project_label_from_cwd(cwd: &str) -> String {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeStateFile {
    #[serde(default)]
    oauth_account: Option<OAuthAccount>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OAuthAccount {
    #[serde(default)]
    subscription_type: Option<String>,
    #[serde(default)]
    organization_rate_limit_tier: Option<String>,
    #[serde(default)]
    email_address: Option<String>,
    #[serde(default)]
    organization_name: Option<String>,
}

/// Masked account label: keeps the domain, hides the local part.
pub fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => {
            let first = local.chars().next().map(|c| c.to_string()).unwrap_or_default();
            format!("{first}***@{domain}")
        }
        None => "***".to_string(),
    }
}

/// Human plan name from Claude Code's `subscriptionType`.
pub fn plan_display(subscription_type: &str, tier: Option<&str>) -> String {
    let base = match subscription_type.to_lowercase().as_str() {
        "pro" => "Claude Pro".to_string(),
        "max" => "Claude Max".to_string(),
        "max_5x" | "max5" => "Claude Max (5x)".to_string(),
        "max_20x" | "max20" => "Claude Max (20x)".to_string(),
        "team" => "Claude Team".to_string(),
        "enterprise" => "Claude Enterprise".to_string(),
        "free" => "Claude Free".to_string(),
        other => format!("Claude {other}"),
    };
    match tier {
        Some(t) if !t.is_empty() && !t.eq_ignore_ascii_case("default_claude_ai") => format!("{base} · {t}"),
        _ => base,
    }
}

/// Parses the status-line bridge JSON Claude Code pipes to a status-line
/// command (when the user has installed our documented snippet).
///
/// Example input:
/// ```json
/// {"session_id":"abc","model":{"id":"claude-opus-4-5"},
///  "rate_limits":{"five_hour":{"used_percentage":11,"resets_at":1791495755},
///                 "seven_day":{"used_percentage":2,"resets_at":1791833135}}}
/// ```
pub fn parse_statusline_bridge(raw: &str, observed_at: &str, now: DateTime<Utc>) -> Vec<QuotaRecord> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let plan = v
        .get("plan")
        .and_then(|p| p.as_str())
        .map(|s| plan_display(s, None))
        .or_else(|| v.get("subscription_type").and_then(|p| p.as_str()).map(|s| plan_display(s, None)));

    let Some(limits) = v.get("rate_limits").and_then(|r| r.as_object()) else {
        return out;
    };
    for (key, value) in limits {
        if value.is_null() {
            continue;
        }
        let used = value
            .get("used_percentage")
            .and_then(percent_from_json)
            .or_else(|| value.get("utilization").and_then(percent_from_json));
        let Some(used) = used else { continue };
        let resets_at = value
            .get("resets_at")
            .and_then(json_time)
            .or_else(|| value.get("reset_at").and_then(json_time));
        let (label, window_type, model_id) = classify_limit_key(key);
        let mut record = provider_reported_quota(
            PROVIDER_ID,
            "Claude",
            Some(TOOL_ID),
            plan.as_deref(),
            &label,
            window_type,
            None,
            used,
            resets_at,
            Some(observed_at.to_string()),
            Some(format!("Reported by Claude Code's status line (key '{key}')")),
            now,
        );
        record.model_id = model_id;
        out.push(record);
    }
    out
}

/// Parses the limit windows Claude returned to OpenCode, for example
/// `{"five_hour":{"utilization":0.34,"resetsAt":1798365000},"seven_day":{…}}`.
/// `utilization` is the used share of the limit, from 0 to 1.
pub fn parse_opencode_limits(windows: &Value, observed_at: &str, plan: Option<&str>, now: DateTime<Utc>) -> Vec<QuotaRecord> {
    let Some(windows) = windows.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, value) in windows {
        let Some(utilization) = value.get("utilization").and_then(|u| u.as_f64()) else { continue };
        let (label, window_type, model_id) = classify_limit_key(key);
        let mut record = provider_reported_quota(
            PROVIDER_ID,
            "Claude",
            Some(TOOL_ID),
            plan,
            &label,
            window_type,
            None,
            // One decimal, so 0.07 becomes 7.0 and not 7.000000000000001.
            (utilization * 1000.0).round() / 10.0,
            value.get("resetsAt").and_then(json_time),
            Some(observed_at.to_string()),
            Some("Reported by Claude with its latest reply in OpenCode".to_string()),
            now,
        );
        record.model_id = model_id;
        out.push(record);
    }
    out
}

/// Maps a `rate_limits` key onto a window type, label and (when the key is
/// model-specific) a model id. Unknown keys are kept verbatim as custom windows
/// so nothing the provider reports is silently dropped.
fn classify_limit_key(key: &str) -> (String, WindowType, Option<String>) {
    let k = key.to_lowercase();
    match k.as_str() {
        "five_hour" | "five_hour_opus" | "session" => ("5-hour limit".to_string(), WindowType::FiveHour, None),
        "seven_day" | "weekly" => ("Weekly · all models".to_string(), WindowType::Weekly, None),
        "seven_day_opus" | "weekly_opus" => (
            "Weekly · Opus".to_string(),
            WindowType::ModelSpecific,
            Some("claude-opus".to_string()),
        ),
        "seven_day_sonnet" | "weekly_sonnet" => (
            "Weekly · Sonnet".to_string(),
            WindowType::ModelSpecific,
            Some("claude-sonnet".to_string()),
        ),
        "seven_day_haiku" | "weekly_haiku" => (
            "Weekly · Haiku".to_string(),
            WindowType::ModelSpecific,
            Some("claude-haiku".to_string()),
        ),
        other => {
            let label = other.replace('_', " ");
            let mut c = label.chars();
            let pretty = match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => other.to_string(),
            };
            (pretty, WindowType::Custom, None)
        }
    }
}

fn percent_from_json(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().map(|f| f.clamp(0.0, 100.0)),
        Value::String(s) => crate::quota::parse_percent(s),
        _ => None,
    }
}

fn json_time(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => n.as_i64().and_then(crate::util_time::from_unix_secs),
        Value::String(s) => crate::quota::parse_any_time(s),
        _ => None,
    }
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = ClaudeAdapter.capabilities();
    let mut sources: Vec<String> = Vec::new();

    let claude_dir = ctx
        .dir_override("claudeDir")
        .or_else(|| ctx.settings.claude_dir_override.as_deref().map(|p| crate::paths::expand_tilde(ctx.env, p)))
        .unwrap_or_else(|| ctx.env.claude_dir());
    let projects_dir = claude_dir.join("projects");
    let state_file = ctx.env.claude_state_file();
    // A status line set up before the rename writes to the old folder. The file
    // that moved to the new one is not updated any more, so the newest counts.
    let bridge_file = ctx.env.claude_bridge_dir().join(STATUSLINE_BRIDGE_FILE);
    let legacy_file = ctx.env.legacy_claude_bridge_dir().map(|dir| dir.join(STATUSLINE_BRIDGE_FILE));
    let written = |file: &Path| std::fs::metadata(file).and_then(|m| m.modified()).ok();
    let bridge_file = legacy_file.filter(|old| written(old) > written(&bridge_file)).unwrap_or(bridge_file);

    sources.push(projects_dir.display().to_string());
    sources.push(state_file.display().to_string());
    sources.push(bridge_file.display().to_string());

    let projects_exist = projects_dir.is_dir();
    let state_exists = state_file.is_file();
    let bridge_exists = bridge_file.is_file();

    if !projects_exist && !state_exists && !bridge_exists {
        return not_detected(
            PROVIDER_ID,
            DISPLAY_NAME,
            TOOL_ID,
            sources,
            "No Claude Code data found on this machine (looked for ~/.claude/projects). Install or use Claude Code, or set a custom directory on the Providers page.",
            caps,
        );
    }

    let mut result = CollectionResult {
        provider_id: PROVIDER_ID.to_string(),
        display_name: DISPLAY_NAME.to_string(),
        tool_id: TOOL_ID.to_string(),
        detected: true,
        sources,
        capabilities: caps,
        ..Default::default()
    };

    // ---- plan / account (read-only) ------------------------------------
    if state_exists {
        if let Ok(raw) = crate::providers::common::jsonl::read_text_bounded(&state_file, 4 * 1024 * 1024) {
            if let Ok(parsed) = serde_json::from_str::<ClaudeStateFile>(&raw) {
                if let Some(account) = parsed.oauth_account {
                    if let Some(st) = account.subscription_type.as_deref() {
                        result.plan = Some(plan_display(st, account.organization_rate_limit_tier.as_deref()));
                    }
                    if let Some(email) = account.email_address.as_deref() {
                        result.account_label = Some(mask_email(email));
                    } else if let Some(org) = account.organization_name.as_deref() {
                        result.account_label = Some(org.to_string());
                    }
                }
            }
        }
    }

    // ---- transcripts ----------------------------------------------------
    let mut sessions: HashMap<String, UsageSession> = HashMap::new();
    // Dedupe inside the run: Claude Code writes one reply as several lines
    // (one per content block) that all repeat the same message id and usage.
    let mut entries: HashMap<String, ClaudeUsageEntry> = HashMap::new();
    let mut files_read = 0usize;
    let mut parse_errors = 0usize;
    // Every line that counts has both; most lines are prompts and tool results.
    let markers = ["\"assistant\"", "\"usage\""].map(Finder::new);

    if projects_exist {
        let files = collect_files(&projects_dir, Some("jsonl"), WalkLimits { max_depth: 4, max_files: 5000 });
        for file in files {
            files_read += 1;
            let fallback_session = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown-session")
                .to_string();
            let cursor = ctx.cursor_for(&file);
            let read = read_jsonl_since(&file, cursor, |line| {
                if markers.iter().any(|marker| marker.find(line).is_none()) {
                    return;
                }
                let line = String::from_utf8_lossy(line);
                let Some(entry) = parse_transcript_line(&line, &fallback_session) else { return };
                match entries.get(&entry.dedupe_key) {
                    // keep the line with the larger output count (streaming updates)
                    Some(existing) if existing.tokens.output >= entry.tokens.output => {}
                    _ => {
                        entries.insert(entry.dedupe_key.clone(), entry);
                    }
                }
            });
            match read {
                Ok(read) => {
                    result.cursors.push(read.cursor);
                    parse_errors += read.skipped_too_long;
                }
                Err(e) => {
                    parse_errors += 1;
                    tracing::debug!(error = %e, path = %file.display(), "claude transcript unreadable");
                }
            }
        }
    }

    let mut models: HashMap<String, DiscoveredModel> = HashMap::new();
    for entry in entries.into_values() {
        let provider = ProviderId::new(PROVIDER_ID);
        let model_display = crate::models::friendly_display_name(PROVIDER_ID, &entry.model);
        let session_entry = sessions.entry(entry.session_id.clone()).or_insert_with(|| UsageSession {
            session_id: entry.session_id.clone(),
            tool_id: ToolId::new(TOOL_ID),
            provider_id: provider.clone(),
            project: entry.project.clone(),
            title: None,
            started_at: Some(entry.timestamp.clone()),
            last_activity_at: Some(entry.timestamp.clone()),
            models: Vec::new(),
        });
        if !session_entry.models.contains(&entry.model) {
            session_entry.models.push(entry.model.clone());
        }
        if session_entry.project.is_none() {
            session_entry.project = entry.project.clone();
        }
        if let Some(start) = &session_entry.started_at {
            if entry.timestamp < *start {
                session_entry.started_at = Some(entry.timestamp.clone());
            }
        }
        if let Some(last) = &session_entry.last_activity_at {
            if entry.timestamp > *last {
                session_entry.last_activity_at = Some(entry.timestamp.clone());
            }
        }
        models
            .entry(entry.model.clone())
            .and_modify(|m| {
                if let Some(last) = &m.last_seen_at {
                    if entry.timestamp > *last {
                        m.last_seen_at = Some(entry.timestamp.clone());
                    }
                }
            })
            .or_insert_with(|| DiscoveredModel {
                provider_id: provider.clone(),
                model_id: entry.model.clone(),
                display_name: model_display.clone(),
                first_seen_at: Some(entry.timestamp.clone()),
                last_seen_at: Some(entry.timestamp.clone()),
            });

        result.usage.push(UsageRecord {
            dedupe_key: entry.dedupe_key,
            tool_id: ToolId::new(TOOL_ID),
            via_tool_id: entry.via_opencode.then(|| ToolId::new(ToolId::OPENCODE)),
            provider_id: provider,
            model_id: entry.model,
            model_display_name: model_display,
            session_id: Some(entry.session_id),
            request_id: entry.request_id,
            project: entry.project,
            timestamp: entry.timestamp,
            tokens: entry.tokens,
            reported_cost_usd: None,
            estimated_cost_usd: None, // filled by the cost engine
            cost_source: QuotaSource::Unavailable,
        });
    }
    result.sessions = sessions.into_values().collect();
    result.models = models.into_values().collect();

    // ---- quota ----------------------------------------------------------
    let now = ctx.now;
    let mut bridge_quotas: Vec<QuotaRecord> = Vec::new();
    if bridge_exists {
        let observed_at = std::fs::metadata(&bridge_file)
            .ok()
            .and_then(|m| m.modified().ok())
            .map(|m| DateTime::<Utc>::from(m).to_rfc3339_opts(SecondsFormat::Secs, true))
            .unwrap_or_else(now_utc);
        if let Ok(raw) = crate::providers::common::jsonl::read_text_bounded(&bridge_file, 1024 * 1024) {
            bridge_quotas = parse_statusline_bridge(&raw, &observed_at, now);
        }
    }

    let mut opencode_quotas: Vec<QuotaRecord> = Vec::new();
    if ctx.settings.provider_enabled(ProviderId::OPENCODE) {
        if let Some(reading) = crate::providers::opencode::latest_claude_limits(ctx) {
            opencode_quotas = parse_opencode_limits(&reading.windows, &reading.observed_at, result.plan.as_deref(), now);
            if !opencode_quotas.is_empty() {
                result.sources.push(reading.source.display().to_string());
            }
        }
    }
    let observed = |quotas: &[QuotaRecord]| quotas.first().and_then(|q| q.observed_at.as_deref()).and_then(parse_ts);

    if !opencode_quotas.is_empty() && observed(&opencode_quotas) >= observed(&bridge_quotas) {
        result.quotas = opencode_quotas;
    } else if !bridge_quotas.is_empty() {
        result.quotas = bridge_quotas;
    } else {
        // Honest "we cannot know this" state instead of an invented percentage.
        let detail = if bridge_exists {
            "Status-line bridge file found but it contained no rate_limits yet — send a message in Claude Code so it can report them."
        } else {
            "No reading yet. The 5-hour and weekly percentages appear after a Claude reply in OpenCode, or when you add the optional status-line bridge (Providers → Claude Code → Details)."
        };
        result.quotas.push(unavailable_quota(
            PROVIDER_ID,
            "Claude",
            Some(TOOL_ID),
            "5-hour limit",
            WindowType::FiveHour,
            detail,
            now,
        ));
        result.quotas.push(unavailable_quota(
            PROVIDER_ID,
            "Claude",
            Some(TOOL_ID),
            "Weekly · all models",
            WindowType::Weekly,
            detail,
            now,
        ));
    }

    result.state = Some(if result.usage.is_empty() && result.quotas.iter().all(|q| !q.has_value()) {
        IntegrationState::Idle
    } else {
        IntegrationState::Active
    });
    result.message = Some(format!(
        "Read {} transcript file(s); {} new usage record(s){}",
        files_read,
        result.usage.len(),
        if parse_errors > 0 { format!("; {parse_errors} line(s) skipped") } else { String::new() }
    ));
    if result.usage.is_empty() && files_read == 0 {
        result.message = Some("Claude Code detected, no transcripts yet".into());
    }
    result
}

/// The snippet users can paste into their Claude Code settings to enable the
/// status-line bridge. Shown in the UI; **never installed automatically**.
///
/// Claude Code on Windows runs status-line commands through Git Bash, so the
/// command uses forward slashes and creates the bridge directory first.
pub fn statusline_bridge_snippet(bridge_path: &Path) -> String {
    // Normalise first: `Path::parent` does not split on backslashes on Unix.
    let full = bridge_path.display().to_string().replace('\\', "/");
    let dir = match full.rfind('/') {
        Some(idx) if idx > 0 => &full[..idx],
        _ => ".",
    };
    let command = format!("mkdir -p '{dir}' && cat > '{full}' && echo TokenPulse");
    let quoted = serde_json::to_string(&command).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        "{{\n  \"statusLine\": {{\n    \"type\": \"command\",\n    \"command\": {quoted},\n    \"padding\": 0\n  }}\n}}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::common::http::MockHttpClient;
    use crate::paths::{HostOs, PathEnv};
    use crate::security::MemorySecretStore;
    use crate::settings::AppSettings;
    use chrono::TimeZone;
    use std::collections::BTreeMap;
    use std::io::Write as _;
    use std::path::PathBuf;

    const SAMPLE: &str = r#"{"parentUuid":null,"isSidechain":false,"userType":"external","cwd":"/home/dev/code/myapp","sessionId":"11111111-2222-3333-4444-555555555555","version":"2.0.14","gitBranch":"main","message":{"id":"msg_01ABC","type":"message","role":"assistant","model":"claude-opus-4-5-20251101","usage":{"input_tokens":1204,"output_tokens":892,"cache_creation_input_tokens":18340,"cache_read_input_tokens":96210,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":18340}}},"requestId":"req_01XYZ","type":"assistant","uuid":"u1","timestamp":"2026-12-25T10:00:00.000Z"}"#;

    #[test]
    fn parses_a_full_assistant_record() {
        let e = parse_transcript_line(SAMPLE, "fallback").unwrap();
        assert_eq!(e.model, "claude-opus-4-5-20251101");
        assert_eq!(e.tokens.input, 1204);
        assert_eq!(e.tokens.output, 892);
        assert_eq!(e.tokens.cache_write, 18340);
        assert_eq!(e.tokens.cache_read, 96210);
        assert_eq!(e.session_id, "11111111-2222-3333-4444-555555555555");
        assert_eq!(e.dedupe_key, "claude:msg_01ABC:req_01XYZ");
        assert_eq!(e.project.as_deref(), Some("myapp"));
        assert_eq!(e.timestamp, "2026-12-25T10:00:00Z");
    }

    #[test]
    fn ignores_non_assistant_and_synthetic_lines() {
        assert!(parse_transcript_line(r#"{"type":"user","message":{"role":"user"}}"#, "s").is_none());
        assert!(parse_transcript_line(r#"{"type":"system","content":"x"}"#, "s").is_none());
        assert!(parse_transcript_line("not json at all", "s").is_none());
        let synthetic = r#"{"type":"assistant","message":{"id":"m","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}"#;
        assert!(parse_transcript_line(synthetic, "s").is_none());
        let zero = r#"{"type":"assistant","message":{"id":"m","model":"claude-opus-4-5","usage":{"input_tokens":0,"output_tokens":0}}}"#;
        assert!(parse_transcript_line(zero, "s").is_none(), "empty usage is not a record");
    }

    #[test]
    fn falls_back_to_flat_cache_creation_tokens() {
        let line = r#"{"type":"assistant","sessionId":"s1","timestamp":"2026-12-25T10:00:00Z","message":{"id":"m1","model":"claude-sonnet-4-5","usage":{"input_tokens":10,"output_tokens":5,"cache_creation_input_tokens":77,"cache_read_input_tokens":3}}}"#;
        let e = parse_transcript_line(line, "s").unwrap();
        assert_eq!(e.tokens.cache_write, 77);
        assert_eq!(e.dedupe_key, "claude:s1:m1");
    }

    #[test]
    fn project_labels_are_derived_from_paths() {
        assert_eq!(project_label_from_cwd("/home/dev/code/myapp"), "myapp");
        assert_eq!(project_label_from_cwd("C:\\Users\\dev\\proj\\"), "proj");
    }

    #[test]
    fn email_is_masked_not_stored_raw() {
        assert_eq!(mask_email("alice@example.com"), "a***@example.com");
        assert_eq!(mask_email("weird"), "***");
    }

    #[test]
    fn plan_names_are_human_readable() {
        assert_eq!(plan_display("pro", None), "Claude Pro");
        assert_eq!(plan_display("max", None), "Claude Max");
        assert_eq!(plan_display("max_20x", None), "Claude Max (20x)");
    }

    #[test]
    fn statusline_bridge_yields_provider_reported_quota() {
        let raw = r#"{"session_id":"abc","plan":"pro","rate_limits":{"five_hour":{"used_percentage":11,"resets_at":1791495755},"seven_day":{"used_percentage":2.5,"resets_at":"2026-12-30T16:00:00Z"},"seven_day_opus":{"used_percentage":30}}}"#;
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let q = parse_statusline_bridge(raw, "2026-12-25T11:59:00Z", now);
        assert_eq!(q.len(), 3);
        let five = q.iter().find(|x| x.label == "5-hour limit").unwrap();
        assert_eq!(five.used_percent, Some(11.0));
        assert_eq!(five.source, QuotaSource::ProviderReported);
        assert_eq!(five.window_type, WindowType::FiveHour);
        assert!(five.resets_at.is_some());
        let weekly = q.iter().find(|x| x.label == "Weekly · all models").unwrap();
        assert_eq!(weekly.used_percent, Some(2.5));
        let opus = q.iter().find(|x| x.label == "Weekly · Opus").unwrap();
        assert_eq!(opus.window_type, WindowType::ModelSpecific);
        assert_eq!(opus.model_id.as_deref(), Some("claude-opus"));
        assert_eq!(five.plan.as_deref(), Some("Claude Pro"));
    }

    #[test]
    fn requests_started_by_opencode_are_marked() {
        assert!(!parse_transcript_line(SAMPLE, "s").unwrap().via_opencode);
        let line = SAMPLE.replacen("{", r#"{"entrypoint":"opencode","#, 1);
        assert!(parse_transcript_line(&line, "s").unwrap().via_opencode);
        let cli = SAMPLE.replacen("{", r#"{"entrypoint":"cli","#, 1);
        assert!(!parse_transcript_line(&cli, "s").unwrap().via_opencode);
    }

    #[test]
    fn opencode_limits_are_fractions_of_the_limit() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 9, 30, 0).unwrap();
        let windows: Value = serde_json::from_str(
            r#"{"five_hour":{"utilization":0.34,"resetsAt":1798365000,"status":"allowed"},"seven_day":{"utilization":0.07,"resetsAt":1798646400},"other":{"status":"allowed"}}"#,
        )
        .unwrap();
        let q = parse_opencode_limits(&windows, "2026-12-27T09:28:13Z", None, now);
        assert_eq!(q.len(), 2, "a window without a figure is left out");
        let five = q.iter().find(|x| x.window_type == WindowType::FiveHour).unwrap();
        assert_eq!(five.used_percent, Some(34.0));
        assert_eq!(five.remaining_percent, Some(66.0));
        assert_eq!(five.resets_at.as_deref(), Some("2026-12-27T09:50:00Z"));
        assert_eq!(five.source, QuotaSource::ProviderReported);
        let week = q.iter().find(|x| x.window_type == WindowType::Weekly).unwrap();
        assert_eq!(week.used_percent, Some(7.0));
        assert!(parse_opencode_limits(&Value::Null, "2026-12-27T09:28:13Z", None, now).is_empty());
    }

    #[test]
    fn limits_come_from_opencode_unless_the_bridge_is_newer() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("s.jsonl"), format!("{SAMPLE}\n")).unwrap();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let now = Utc::now();
        let reply_ms = now.timestamp_millis() - 60_000;
        {
            let conn = rusqlite::Connection::open(oc_dir.join("opencode.db")).unwrap();
            conn.execute_batch("CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT);")
                .unwrap();
            let reply = |used: f64| {
                format!(
                    r#"{{"model":{{"id":"opus","providerID":"claude-agent"}},"native":{{"rateLimit":{{"unifiedWindows":{{"five_hour":{{"utilization":{used},"resetsAt":{}}}}}}}}}}}"#,
                    now.timestamp() + 3600
                )
            };
            for (id, ms, data) in [
                ("old", reply_ms - 5000, reply(0.2)),
                ("new", reply_ms, reply(0.35)),
                ("no-reading", reply_ms + 5000, r#"{"model":{"id":"opus","providerID":"claude-agent"}}"#.to_string()),
            ] {
                conn.execute(
                    "INSERT INTO session_message(id, session_id, type, seq, time_created, data) VALUES (?1, 's', 'assistant', 1, ?2, ?3)",
                    rusqlite::params![id, ms, data],
                )
                .unwrap();
            }
        }
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap()).with_var("AIM_DATA_DIR", home.join("aim").to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let settings = AppSettings::default();
        let used = |out: &CollectionResult| out.quotas.iter().map(|q| q.used_percent).collect::<Vec<_>>();

        let out = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));
        assert_eq!(used(&out), vec![Some(35.0)], "the newest reply with a reading wins");

        // With OpenCode tracking switched off its data is not read at all.
        let mut disabled = AppSettings::default();
        disabled.disabled_providers = vec![ProviderId::OPENCODE.to_string()];
        let out = ClaudeAdapter.collect(&ctx(&env, &disabled, &http, &secrets, &cursors, now));
        assert!(out.quotas.iter().all(|q| q.source == QuotaSource::Unavailable));

        // A bridge file written after that reply is the newer reading.
        let bridge = env.claude_bridge_dir();
        std::fs::create_dir_all(&bridge).unwrap();
        std::fs::write(bridge.join(STATUSLINE_BRIDGE_FILE), r#"{"rate_limits":{"five_hour":{"used_percentage":42}}}"#).unwrap();
        let out = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));
        assert_eq!(used(&out), vec![Some(42.0)]);
    }

    #[test]
    fn malformed_bridge_json_yields_nothing() {
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        assert!(parse_statusline_bridge("{oops", "2026-12-25T11:59:00Z", now).is_empty());
        assert!(parse_statusline_bridge("{}", "2026-12-25T11:59:00Z", now).is_empty());
    }

    fn ctx<'a>(
        env: &'a PathEnv,
        settings: &'a AppSettings,
        http: &'a MockHttpClient,
        secrets: &'a MemorySecretStore,
        cursors: &'a BTreeMap<String, FileCursor>,
        now: DateTime<Utc>,
    ) -> CollectContext<'a> {
        CollectContext { env, settings, config: Default::default(), http, secrets, now, cursors }
    }

    #[test]
    fn missing_directory_reports_not_detected_without_fabricating_usage() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let out = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));
        assert!(!out.detected);
        assert_eq!(out.state, Some(IntegrationState::NotDetected));
        assert!(out.usage.is_empty());
        assert!(out.quotas.is_empty(), "no invented quota when Claude Code is absent");
    }

    #[test]
    fn collects_usage_from_transcript_files_and_never_invents_quota() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("-home-dev-code-myapp");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("sess-1.jsonl"), format!("{SAMPLE}\nnot-json\n")).unwrap();
        std::fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"subscriptionType":"pro","emailAddress":"alice@example.com"}}"#,
        )
        .unwrap();

        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let out = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));

        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        assert_eq!(out.usage[0].model_id, "claude-opus-4-5-20251101");
        assert_eq!(out.usage[0].provider_id.as_str(), "anthropic");
        assert_eq!(out.sessions.len(), 1);
        assert_eq!(out.sessions[0].models, vec!["claude-opus-4-5-20251101".to_string()]);
        assert_eq!(out.models.len(), 1);
        assert_eq!(out.plan.as_deref(), Some("Claude Pro"));
        assert_eq!(out.account_label.as_deref(), Some("a***@example.com"));
        // quota must be explicitly unavailable, not fabricated
        assert!(out.quotas.iter().all(|q| q.source == QuotaSource::Unavailable));
        assert!(out.quotas.iter().all(|q| q.used_percent.is_none()));
    }

    #[test]
    fn a_status_line_from_before_the_rename_still_works() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Windows, dir.path().to_str().unwrap());
        let write = |folder: PathBuf, percent: u32, age_secs: u64| {
            std::fs::create_dir_all(&folder).unwrap();
            let file = std::fs::File::create(folder.join(STATUSLINE_BRIDGE_FILE)).unwrap();
            write!(&file, r#"{{"rate_limits":{{"five_hour":{{"used_percentage":{percent}}}}}}}"#).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs)).unwrap();
        };
        let used = || {
            let settings = AppSettings::default();
            let (http, secrets, cursors) = (MockHttpClient::new(), MemorySecretStore::new(), BTreeMap::new());
            let out = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, Utc::now()));
            out.quotas[0].used_percent
        };
        write(env.legacy_claude_bridge_dir().unwrap(), 40, 10);
        assert_eq!(used(), Some(40.0));
        write(env.claude_bridge_dir(), 30, 60);
        assert_eq!(used(), Some(40.0));
        write(env.claude_bridge_dir(), 50, 0);
        assert_eq!(used(), Some(50.0));
    }

    #[test]
    fn bridge_file_upgrades_quota_to_provider_reported() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("s.jsonl"), format!("{SAMPLE}\n")).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap()).with_var("AIM_DATA_DIR", home.join("aim").to_str().unwrap());
        let bridge = env.claude_bridge_dir();
        std::fs::create_dir_all(&bridge).unwrap();
        std::fs::write(
            bridge.join(STATUSLINE_BRIDGE_FILE),
            r#"{"plan":"max","rate_limits":{"five_hour":{"used_percentage":42,"resets_at":"2026-12-25T14:50:00Z"},"seven_day":{"used_percentage":9,"resets_at":"2026-12-30T21:30:00Z"}}}"#,
        )
        .unwrap();

        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let out = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));
        assert_eq!(out.quotas.len(), 2);
        assert!(out.quotas.iter().all(|q| q.source == QuotaSource::ProviderReported));
        assert!(out.quotas.iter().any(|q| q.used_percent == Some(42.0)));
    }

    #[test]
    fn statusline_snippet_is_valid_json_with_forward_slashes_and_mkdir() {
        let bridge = format!(r"C:\Users\dev\AppData\Roaming\TokenPulse\bridge\{STATUSLINE_BRIDGE_FILE}");
        let snippet = statusline_bridge_snippet(Path::new(&bridge));
        let v: Value = serde_json::from_str(&snippet).expect("snippet must be valid JSON");
        let cmd = v["statusLine"]["command"].as_str().unwrap();
        assert_eq!(v["statusLine"]["type"], "command");
        assert!(cmd.contains("mkdir -p 'C:/Users/dev/AppData/Roaming/TokenPulse/bridge'"), "command was: {cmd}");
        assert!(cmd.contains(&format!("cat > 'C:/Users/dev/AppData/Roaming/TokenPulse/bridge/{STATUSLINE_BRIDGE_FILE}'")), "command was: {cmd}");
        assert!(cmd.contains("&& echo TokenPulse"));
        assert!(!cmd.contains('\\'), "Windows paths must use forward slashes for Git Bash");
    }

    #[test]
    fn re_reading_the_same_file_produces_identical_dedupe_keys() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let proj = home.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("s.jsonl"), format!("{SAMPLE}\n")).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let first = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));
        let second = ClaudeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors, now));
        assert_eq!(first.usage[0].dedupe_key, second.usage[0].dedupe_key);
    }
}
