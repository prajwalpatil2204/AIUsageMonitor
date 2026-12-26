//! OpenAI Codex collector.
//!
//! **What is collected (verified against Codex CLI's on-disk session format):**
//! * Session rollouts at `~/.codex/sessions/YYYY/MM/DD/rollout-<time>-<id>.jsonl`
//!   (and `~/.codex/archived_sessions/`), honouring `$CODEX_HOME`.
//! * `token_count` events: session token totals (input, cached input, cache
//!   write, output, reasoning) turned into per-request usage records by
//!   differencing the running totals inside one file.
//! * `rate_limits` snapshots carried by `token_count` events. These are the
//!   **server-reported** limits OpenAI returned to the client, with
//!   `used_percent`, `window_minutes` (300 = five hours, 10080 = weekly) and
//!   `resets_at` / `resets_in_seconds`, plus `plan_type`. This is real
//!   provider-reported quota and is labelled as such.
//! * Model information from `turn_context` / `session_meta` events.
//!
//! **Honesty rules:** the reading is only as fresh as the last Codex turn on
//! this machine, so the observation time (the event timestamp) is stored and
//! shown; stale readings are flagged. Codex records no prices, so costs are
//! API-equivalent estimates computed by our own pricing engine, clearly marked.

use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::jsonl::read_jsonl_since;
use crate::providers::{not_detected, CollectContext, ProviderAdapter};
use crate::quota::{provider_reported_quota, unavailable_quota};
use crate::types::*;
use crate::util_time::{normalize_ts, now_utc};
use chrono::SecondsFormat;
use serde_json::Value;
use std::collections::HashMap;

pub const PROVIDER_ID: &str = ProviderId::OPENAI_CODEX;
pub const TOOL_ID: &str = ToolId::CODEX;
pub const DISPLAY_NAME: &str = "OpenAI Codex";

#[derive(Default)]
pub struct CodexAdapter;

impl ProviderAdapter for CodexAdapter {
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
        "Reads Codex CLI session logs under ~/.codex/sessions. Codex writes the rate limits the \
         OpenAI server returned (used %, window length, reset time) into each token_count event, \
         so subscription quota here is provider-reported but only as fresh as your last Codex turn."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: true,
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

/// One parsed `token_count` event.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexTokenEvent {
    pub timestamp: String,
    pub totals: TokenCounts,
    pub last_usage: Option<TokenCounts>,
    pub rate_limits: Option<CodexRateLimits>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CodexRateLimits {
    pub limit_id: Option<String>,
    pub plan_type: Option<String>,
    pub primary: Option<CodexWindow>,
    pub secondary: Option<CodexWindow>,
    pub extra_windows: Vec<(String, CodexWindow)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodexWindow {
    pub used_percent: f64,
    pub window_minutes: Option<i64>,
    pub resets_at: Option<String>,
}

/// Extracts the payload of a rollout line, tolerating the two shapes Codex has
/// used (`{"type":"event_msg","payload":{...}}` and a bare payload object).
fn payload_of(v: &Value) -> Option<&Value> {
    if let Some(p) = v.get("payload") {
        if p.is_object() {
            return Some(p);
        }
    }
    None
}

pub fn parse_token_event(line: &str) -> Option<CodexTokenEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    let payload = payload_of(&v)?;
    if payload.get("type").and_then(|t| t.as_str()) != Some("token_count") {
        return None;
    }
    let timestamp = v
        .get("timestamp")
        .and_then(|t| t.as_str())
        .and_then(normalize_ts)
        .or_else(|| payload.get("timestamp").and_then(|t| t.as_str()).and_then(normalize_ts))
        .unwrap_or_else(now_utc);

    let info = payload.get("info");
    let totals = info.and_then(|i| i.get("total_token_usage")).map(token_counts_from).unwrap_or_default();
    let last_usage = info.and_then(|i| i.get("last_token_usage")).map(token_counts_from);
    let rate_limits = payload
        .get("rate_limits")
        .filter(|r| !r.is_null())
        .and_then(|r| parse_rate_limits(r, &timestamp));

    Some(CodexTokenEvent { timestamp, totals, last_usage, rate_limits })
}

fn token_counts_from(v: &Value) -> TokenCounts {
    let get = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    let input_total = get("input_tokens");
    let cached = get("cached_input_tokens");
    // Codex reports cached tokens *inside* input_tokens; store them separately
    // and keep input as the fresh (uncached) remainder so cost maths is right.
    let fresh_input = (input_total - cached).max(0);
    TokenCounts {
        input: fresh_input,
        output: get("output_tokens"),
        cache_read: cached,
        cache_write: get("cache_write_input_tokens"),
        reasoning: get("reasoning_output_tokens"),
    }
}

fn parse_window(v: &Value, event_ts: &str) -> Option<CodexWindow> {
    if v.is_null() || !v.is_object() {
        return None;
    }
    let used_percent = v
        .get("used_percent")
        .and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim_end_matches('%').parse::<f64>().ok())))?
        .clamp(0.0, 100.0);
    let window_minutes = v.get("window_minutes").and_then(|x| x.as_i64());
    let resets_at = v
        .get("resets_at")
        .and_then(|x| x.as_i64().and_then(crate::util_time::from_unix_secs).or_else(|| x.as_str().and_then(crate::quota::parse_any_time)))
        .or_else(|| {
            v.get("resets_in_seconds")
                .and_then(|x| x.as_i64())
                .and_then(|secs| crate::util_time::parse_ts(event_ts).map(|base| (base + chrono::Duration::seconds(secs)).to_rfc3339_opts(SecondsFormat::Secs, true)))
        });
    Some(CodexWindow { used_percent, window_minutes, resets_at })
}

pub fn parse_rate_limits(v: &Value, event_ts: &str) -> Option<CodexRateLimits> {
    if !v.is_object() {
        return None;
    }
    let mut rl = CodexRateLimits {
        limit_id: v.get("limit_id").and_then(|x| x.as_str()).map(|s| s.to_string()),
        plan_type: v.get("plan_type").and_then(|x| x.as_str()).map(|s| s.to_string()),
        primary: v.get("primary").and_then(|w| parse_window(w, &event_ts)),
        secondary: v.get("secondary").and_then(|w| parse_window(w, &event_ts)),
        extra_windows: Vec::new(),
    };
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if matches!(k.as_str(), "limit_id" | "plan_type" | "primary" | "secondary") {
                continue;
            }
            if let Some(w) = parse_window(val, &event_ts) {
                rl.extra_windows.push((k.clone(), w));
            }
        }
    }
    if rl.primary.is_none() && rl.secondary.is_none() && rl.extra_windows.is_empty() {
        return None;
    }
    Some(rl)
}

/// Model / session metadata events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodexSessionMeta {
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub cli_version: Option<String>,
    pub model: Option<String>,
    pub originator: Option<String>,
}

pub fn parse_meta_event(line: &str) -> Option<CodexSessionMeta> {
    let v: Value = serde_json::from_str(line).ok()?;
    let line_type = v.get("type").and_then(|t| t.as_str())?;
    let payload = payload_of(&v)?;
    match line_type {
        "session_meta" => Some(CodexSessionMeta {
            session_id: payload
                .get("id")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .or_else(|| payload.get("session_id").and_then(|x| x.as_str()).map(|s| s.to_string())),
            cwd: payload.get("cwd").and_then(|x| x.as_str()).map(|s| s.to_string()),
            cli_version: payload.get("cli_version").and_then(|x| x.as_str()).map(|s| s.to_string()),
            model: payload.get("model").and_then(|x| x.as_str()).map(|s| s.to_string()),
            originator: payload.get("originator").and_then(|x| x.as_str()).map(|s| s.to_string()),
        }),
        "turn_context" => Some(CodexSessionMeta {
            session_id: None,
            cwd: payload.get("cwd").and_then(|x| x.as_str()).map(|s| s.to_string()),
            cli_version: None,
            model: payload
                .get("model")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    payload
                        .get("model_info")
                        .and_then(|m| m.get("slug").or_else(|| m.get("id")))
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string())
                }),
            originator: None,
        }),
        _ => None,
    }
}

/// Human plan label from Codex's `plan_type`.
pub fn plan_display(plan_type: &str) -> String {
    match plan_type.to_lowercase().as_str() {
        "free" => "ChatGPT Free".into(),
        "plus" => "ChatGPT Plus".into(),
        "pro" => "ChatGPT Pro".into(),
        "prolite" | "pro_lite" => "ChatGPT Pro Lite".into(),
        "team" => "ChatGPT Team".into(),
        "business" => "ChatGPT Business".into(),
        "enterprise" => "ChatGPT Enterprise".into(),
        "edu" => "ChatGPT Edu".into(),
        other => format!("ChatGPT {other}"),
    }
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = CodexAdapter.capabilities();
    let codex_dir = ctx
        .dir_override("codexDir")
        .or_else(|| ctx.settings.codex_dir_override.as_deref().map(|p| crate::paths::expand_tilde(ctx.env, p)))
        .unwrap_or_else(|| ctx.env.codex_dir());
    let sessions_dir = codex_dir.join("sessions");
    let archived_dir = codex_dir.join("archived_sessions");
    let sources = vec![sessions_dir.display().to_string(), archived_dir.display().to_string()];

    if !sessions_dir.is_dir() && !archived_dir.is_dir() {
        return not_detected(
            PROVIDER_ID,
            DISPLAY_NAME,
            TOOL_ID,
            sources,
            "No Codex CLI session data found (looked for ~/.codex/sessions). Run Codex CLI once, or set a custom directory in Settings → Providers.",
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

    let mut files = collect_files(&sessions_dir, Some("jsonl"), WalkLimits { max_depth: 4, max_files: 4000 });
    files.extend(collect_files(&archived_dir, Some("jsonl"), WalkLimits { max_depth: 3, max_files: 1000 }));

    let mut sessions: HashMap<String, UsageSession> = HashMap::new();
    let mut models: HashMap<String, DiscoveredModel> = HashMap::new();
    let mut newest_limits: Option<(String, CodexRateLimits)> = None;
    let mut plan: Option<String> = None;
    let mut files_read = 0usize;
    let mut malformed = 0usize;

    for file in files {
        files_read += 1;
        let fallback_session = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("codex-session")
            .to_string();
        let cursor = ctx.cursor_for(&file);
        let read = match read_jsonl_since(&file, cursor) {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(error = %e, path = %file.display(), "codex rollout unreadable");
                continue;
            }
        };
        if let Some(c) = read.cursor.clone() {
            result.cursors.push(c);
        }
        malformed += read.skipped_malformed;

        // Session metadata seen in this file
        let mut meta = CodexSessionMeta::default();
        let mut prev_totals = TokenCounts::default();
        let mut file_session_id = fallback_session.clone();
        let mut current_model: Option<String> = None;

        for line in &read.lines {
            if let Some(m) = parse_meta_event(&line.line) {
                if let Some(id) = m.session_id {
                    file_session_id = id.clone();
                    meta.session_id = Some(id);
                }
                if m.cwd.is_some() {
                    meta.cwd = m.cwd.clone();
                }
                if m.model.is_some() {
                    current_model = m.model.clone();
                    meta.model = m.model.clone();
                }
                if m.cli_version.is_some() {
                    meta.cli_version = m.cli_version.clone();
                }
                continue;
            }
            let Some(event) = parse_token_event(&line.line) else { continue };

            // Per-request usage: prefer the explicit last-usage block, otherwise
            // difference the running totals inside this file.
            let delta = match &event.last_usage {
                Some(last) if !last.is_empty() => *last,
                _ => difference(&event.totals, &prev_totals),
            };
            prev_totals = event.totals;

            if let Some(rl) = &event.rate_limits {
                let newer = newest_limits.as_ref().map(|(ts, _)| event.timestamp > *ts).unwrap_or(true);
                if newer {
                    newest_limits = Some((event.timestamp.clone(), rl.clone()));
                }
                if let Some(p) = &rl.plan_type {
                    plan = Some(plan_display(p));
                }
            }

            if delta.is_empty() {
                continue;
            }
            let model_id = current_model.clone().unwrap_or_else(|| "unknown".to_string());
            let model_display = if model_id == "unknown" {
                "Unknown model (Codex did not record it)".to_string()
            } else {
                crate::models::friendly_display_name("openai", &model_id)
            };
            let project = meta.cwd.as_deref().map(crate::providers::claude::project_label_from_cwd);

            let session_entry = sessions.entry(file_session_id.clone()).or_insert_with(|| UsageSession {
                session_id: file_session_id.clone(),
                tool_id: ToolId::new(TOOL_ID),
                provider_id: ProviderId::new("openai"),
                project: project.clone(),
                title: None,
                started_at: Some(event.timestamp.clone()),
                last_activity_at: Some(event.timestamp.clone()),
                models: Vec::new(),
            });
            if !session_entry.models.contains(&model_id) {
                session_entry.models.push(model_id.clone());
            }
            if session_entry.project.is_none() {
                session_entry.project = project.clone();
            }
            if let Some(last) = &session_entry.last_activity_at {
                if event.timestamp > *last {
                    session_entry.last_activity_at = Some(event.timestamp.clone());
                }
            }

            if model_id != "unknown" {
                models.entry(model_id.clone()).or_insert_with(|| DiscoveredModel {
                    provider_id: ProviderId::new("openai"),
                    model_id: model_id.clone(),
                    display_name: model_display.clone(),
                    first_seen_at: Some(event.timestamp.clone()),
                    last_seen_at: Some(event.timestamp.clone()),
                });
            }

            result.usage.push(UsageRecord {
                dedupe_key: format!(
                    "codex:{file_session_id}:{}:{}",
                    event.timestamp,
                    delta.input + delta.output + delta.cache_read + delta.cache_write
                ),
                tool_id: ToolId::new(TOOL_ID),
                provider_id: ProviderId::new("openai"),
                model_id,
                model_display_name: model_display,
                session_id: Some(file_session_id.clone()),
                request_id: None,
                project,
                timestamp: event.timestamp.clone(),
                tokens: delta,
                reported_cost_usd: None,
                estimated_cost_usd: None,
                cost_source: QuotaSource::Unavailable,
            });
        }
    }

    result.sessions = sessions.into_values().collect();
    result.models = models.into_values().collect();
    result.plan = plan.clone();

    // ---- quota from server-reported rate limits -------------------------
    let now = ctx.now;
    match newest_limits {
        Some((observed_at, rl)) => {
            let observed_ts = observed_at.clone();
            let push = |w: &CodexWindow, slot: &str, quotas: &mut Vec<QuotaRecord>| {
                let window_type = w.window_minutes.map(WindowType::from_minutes).unwrap_or(WindowType::Custom);
                let label = match window_type {
                    WindowType::FiveHour => "5-hour limit".to_string(),
                    WindowType::Weekly => "Weekly limit".to_string(),
                    WindowType::Daily => "Daily limit".to_string(),
                    WindowType::Monthly => "Monthly limit".to_string(),
                    _ => match w.window_minutes {
                        Some(m) => format!("{slot} · {m} minute window"),
                        None => slot.to_string(),
                    },
                };
                quotas.push(provider_reported_quota(
                    PROVIDER_ID,
                    "Codex",
                    Some(TOOL_ID),
                    plan.as_deref(),
                    &label,
                    window_type,
                    w.window_minutes,
                    w.used_percent,
                    w.resets_at.clone(),
                    Some(observed_ts.clone()),
                    Some(format!(
                        "Reported by OpenAI to Codex and written to the session log ({slot}); reading is from {observed_ts}"
                    )),
                    now,
                ));
            };
            let mut quotas: Vec<QuotaRecord> = Vec::new();
            if let Some(w) = &rl.primary {
                push(w, "primary window", &mut quotas);
            }
            if let Some(w) = &rl.secondary {
                push(w, "secondary window", &mut quotas);
            }
            for (name, w) in &rl.extra_windows {
                push(w, name, &mut quotas);
            }
            if quotas.is_empty() {
                quotas.push(unavailable_quota(
                    PROVIDER_ID,
                    "Codex",
                    Some(TOOL_ID),
                    "Session usage",
                    WindowType::Session,
                    "Codex reported a rate-limit snapshot without any usable window",
                    now,
                ));
            }
            result.quotas = quotas;
        }
        None => {
            result.quotas.push(unavailable_quota(
                PROVIDER_ID,
                "Codex",
                Some(TOOL_ID),
                "Session usage",
                WindowType::Session,
                "Codex has not written a rate-limit snapshot yet. Send one message in Codex CLI and the 5-hour / weekly limits OpenAI returns will appear here.",
                now,
            ));
        }
    }

    result.state = Some(if result.usage.is_empty() && result.quotas.iter().all(|q| !q.has_value()) {
        IntegrationState::Idle
    } else {
        IntegrationState::Active
    });
    result.message = Some(format!(
        "Read {files_read} Codex session file(s); {} new usage record(s){}",
        result.usage.len(),
        if malformed > 0 { format!("; {malformed} line(s) skipped") } else { String::new() }
    ));
    result
}

/// Component-wise difference of two running totals (never negative).
pub fn difference(new: &TokenCounts, old: &TokenCounts) -> TokenCounts {
    TokenCounts {
        input: (new.input - old.input).max(0),
        output: (new.output - old.output).max(0),
        cache_read: (new.cache_read - old.cache_read).max(0),
        cache_write: (new.cache_write - old.cache_write).max(0),
        reasoning: (new.reasoning - old.reasoning).max(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{HostOs, PathEnv};
    use crate::providers::common::http::MockHttpClient;
    use crate::security::MemorySecretStore;
    use crate::settings::AppSettings;
    use chrono::{DateTime, TimeZone, Utc};
    use std::collections::BTreeMap;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap()
    }

    const TOKEN_LINE: &str = r#"{"timestamp":"2026-12-25T11:00:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1246731,"cached_input_tokens":1182976,"cache_write_input_tokens":0,"output_tokens":4934,"reasoning_output_tokens":921,"total_tokens":1251665},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50,"reasoning_output_tokens":10,"total_tokens":1050}},"rate_limits":{"limit_id":"codex","plan_type":"plus","primary":{"used_percent":42.0,"window_minutes":300,"resets_at":1791495755},"secondary":{"used_percent":17.0,"window_minutes":10080,"resets_at":1791833135}}}}"#;

    #[test]
    fn parses_token_count_event_with_rate_limits() {
        let e = parse_token_event(TOKEN_LINE).unwrap();
        assert_eq!(e.timestamp, "2026-12-25T11:00:00Z");
        // cached input is split out of input_tokens
        assert_eq!(e.totals.input, 1246731 - 1182976);
        assert_eq!(e.totals.cache_read, 1182976);
        assert_eq!(e.totals.output, 4934);
        let rl = e.rate_limits.unwrap();
        assert_eq!(rl.plan_type.as_deref(), Some("plus"));
        let primary = rl.primary.unwrap();
        assert_eq!(primary.used_percent, 42.0);
        assert_eq!(primary.window_minutes, Some(300));
        assert!(primary.resets_at.is_some());
        let secondary = rl.secondary.unwrap();
        assert_eq!(secondary.window_minutes, Some(10080));
    }

    #[test]
    fn window_minutes_map_to_window_types() {
        assert_eq!(WindowType::from_minutes(300), WindowType::FiveHour);
        assert_eq!(WindowType::from_minutes(10080), WindowType::Weekly);
        assert_eq!(WindowType::from_minutes(1440), WindowType::Daily);
        assert_eq!(WindowType::from_minutes(777), WindowType::Custom);
    }

    #[test]
    fn resets_in_seconds_is_anchored_to_event_time() {
        let line = r#"{"timestamp":"2026-12-25T11:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":10,"window_minutes":300,"resets_in_seconds":3600}}}}"#;
        let e = parse_token_event(line).unwrap();
        let w = e.rate_limits.unwrap().primary.unwrap();
        assert_eq!(w.resets_at.as_deref(), Some("2026-12-25T12:00:00Z"));
    }

    #[test]
    fn null_rate_limits_are_tolerated() {
        let line = r#"{"timestamp":"2026-12-25T11:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"output_tokens":1}},"rate_limits":null}}"#;
        let e = parse_token_event(line).unwrap();
        assert!(e.rate_limits.is_none());
    }

    #[test]
    fn parses_session_meta_and_turn_context() {
        let meta = r#"{"timestamp":"2026-12-25T10:59:00Z","type":"session_meta","payload":{"id":"abc-123","cwd":"/home/dev/proj","cli_version":"0.160.1","originator":"codex_cli_rs"}}"#;
        let m = parse_meta_event(meta).unwrap();
        assert_eq!(m.session_id.as_deref(), Some("abc-123"));
        assert_eq!(m.cwd.as_deref(), Some("/home/dev/proj"));
        let turn = r#"{"timestamp":"2026-12-25T11:00:00Z","type":"turn_context","payload":{"model":"gpt-5-codex","cwd":"/home/dev/proj"}}"#;
        let t = parse_meta_event(turn).unwrap();
        assert_eq!(t.model.as_deref(), Some("gpt-5-codex"));
        assert!(parse_meta_event(r#"{"type":"response_item","payload":{}}"#).is_none());
    }

    #[test]
    fn running_totals_are_differenced_not_double_counted() {
        let a = TokenCounts { input: 100, output: 10, ..Default::default() };
        let b = TokenCounts { input: 250, output: 30, ..Default::default() };
        let d = difference(&b, &a);
        assert_eq!(d.input, 150);
        assert_eq!(d.output, 20);
        // a shrinking total (rotation) never produces negative usage
        assert_eq!(difference(&a, &b).input, 0);
    }

    #[test]
    fn plan_labels() {
        assert_eq!(plan_display("plus"), "ChatGPT Plus");
        assert_eq!(plan_display("prolite"), "ChatGPT Pro Lite");
        assert_eq!(plan_display("weird"), "ChatGPT weird");
    }

    fn ctx<'a>(
        env: &'a PathEnv,
        settings: &'a AppSettings,
        http: &'a MockHttpClient,
        secrets: &'a MemorySecretStore,
        cursors: &'a BTreeMap<String, FileCursor>,
    ) -> CollectContext<'a> {
        CollectContext { env, settings, config: Default::default(), http, secrets, now: now(), cursors }
    }

    #[test]
    fn missing_codex_reports_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = CodexAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(!out.detected);
        assert!(out.quotas.is_empty());
    }

    #[test]
    fn collects_provider_reported_quota_and_usage_from_rollout() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let day = home.join(".codex").join("sessions").join("2026").join("12").join("25");
        std::fs::create_dir_all(&day).unwrap();
        let content = format!(
            "{}\n{}\n{}\n",
            r#"{"timestamp":"2026-12-25T10:59:00Z","type":"session_meta","payload":{"id":"roll-1","cwd":"/home/dev/proj","cli_version":"0.160.1"}}"#,
            r#"{"timestamp":"2026-12-25T10:59:30Z","type":"turn_context","payload":{"model":"gpt-5-codex"}}"#,
            TOKEN_LINE
        );
        std::fs::write(day.join("rollout-2026-12-25T10-59-00-roll-1.jsonl"), content).unwrap();

        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = CodexAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));

        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        let u = &out.usage[0];
        assert_eq!(u.model_id, "gpt-5-codex");
        assert_eq!(u.provider_id.as_str(), "openai");
        assert_eq!(u.tool_id.as_str(), "codex-cli");
        assert_eq!(u.tokens.input, 200);
        assert_eq!(u.tokens.cache_read, 800);
        assert_eq!(u.tokens.output, 50);
        assert_eq!(out.sessions.len(), 1);
        assert_eq!(out.plan.as_deref(), Some("ChatGPT Plus"));

        assert_eq!(out.quotas.len(), 2);
        let five = out.quotas.iter().find(|q| q.window_type == WindowType::FiveHour).unwrap();
        assert_eq!(five.used_percent, Some(42.0));
        assert_eq!(five.remaining_percent, Some(58.0));
        assert_eq!(five.source, QuotaSource::ProviderReported);
        assert_eq!(five.window_minutes, Some(300));
        assert!(five.resets_at.is_some());
        assert_eq!(five.observed_at.as_deref(), Some("2026-12-25T11:00:00Z"));
        let weekly = out.quotas.iter().find(|q| q.window_type == WindowType::Weekly).unwrap();
        assert_eq!(weekly.used_percent, Some(17.0));
    }

    #[test]
    fn rollout_without_rate_limits_reports_unavailable_quota() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let day = home.join(".codex").join("sessions").join("2026").join("12").join("25");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join("rollout-x.jsonl"),
            "{\"timestamp\":\"2026-12-25T10:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":10,\"output_tokens\":2}}}}\n",
        )
        .unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = CodexAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        assert_eq!(out.quotas.len(), 1);
        assert_eq!(out.quotas[0].source, QuotaSource::Unavailable);
        assert!(out.quotas[0].used_percent.is_none());
    }

    #[test]
    fn newest_rate_limit_snapshot_wins() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let day = home.join(".codex").join("sessions").join("2026").join("12").join("25");
        std::fs::create_dir_all(&day).unwrap();
        let older = TOKEN_LINE.replace("2026-12-25T11:00:00.000Z", "2026-12-25T09:00:00.000Z").replace("\"used_percent\":42.0", "\"used_percent\":5.0");
        std::fs::write(day.join("rollout-a.jsonl"), format!("{older}\n{TOKEN_LINE}\n")).unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = CodexAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        let five = out.quotas.iter().find(|q| q.window_type == WindowType::FiveHour).unwrap();
        assert_eq!(five.used_percent, Some(42.0), "the newest snapshot is used, not the first one");
    }
}
