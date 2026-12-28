//! OpenAI Codex collector.
//!
//! **What is collected (verified against the on-disk session format written by
//! both Codex CLI and the Codex desktop app):**
//! * Session rollouts at `~/.codex/sessions/YYYY/MM/DD/rollout-<time>-<id>.jsonl`
//!   and compressed `.jsonl.zst` siblings (zstd, possibly several concatenated
//!   frames), plus `~/.codex/archived_sessions/`, honouring `$CODEX_HOME`.
//! * `token_count` events: session token totals (input, cached input, cache
//!   write, output, reasoning) turned into per-request usage records by
//!   differencing the running totals inside one file.
//! * `rate_limits` snapshots carried by `token_count` events. These are the
//!   **server-reported** limits OpenAI returned to the client, with
//!   `used_percent`, `window_minutes` (300 = five hours, 10080 = weekly,
//!   43200 = monthly) and `resets_at` / `resets_in_seconds`, plus `plan_type`.
//!   This is real provider-reported quota and is labelled as such.
//! * Model information from `turn_context` / `session_meta` events.
//!
//! **Change detection:** a rollout file is re-read whole whenever its size or
//! modification time differs from the stored cursor (compressed sessions cannot
//! be resumed byte-wise); duplicates are suppressed by dedupe key.
//!
//! **Honesty rules:** the reading is only as fresh as the last Codex turn on
//! this machine, so the observation time (the event timestamp) is stored and
//! shown; stale readings are flagged. Codex records no prices, so costs are
//! API-equivalent estimates computed by our own pricing engine, clearly marked.

use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::rollout::read_rollout_lines;
use crate::providers::{not_detected, CollectContext, ProviderAdapter};
use crate::quota::{provider_reported_quota, unavailable_quota};
use crate::types::*;
use crate::util_time::{normalize_ts, now_utc};
use chrono::SecondsFormat;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
        "Reads Codex (CLI and desktop app) session logs under ~/.codex/sessions, including \
         zstd-compressed .jsonl.zst rollouts. Codex writes the rate limits the OpenAI server \
         returned (used %, window length, reset time) into each token_count event, so \
         subscription quota here is provider-reported but only as fresh as your last Codex turn."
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

/// The parts of a rollout line that are used.
const ROLLOUT_FIELDS: Keep = Keep::Fields(&[
    ("type", Keep::All),
    ("timestamp", Keep::All),
    (
        "payload",
        Keep::Fields(&[
            ("type", Keep::All),
            ("timestamp", Keep::All),
            ("id", Keep::All),
            ("session_id", Keep::All),
            ("cwd", Keep::All),
            ("cli_version", Keep::All),
            ("originator", Keep::All),
            ("model", Keep::All),
            ("model_info", Keep::Fields(&[("slug", Keep::All), ("id", Keep::All)])),
            ("info", Keep::Fields(&[("total_token_usage", Keep::All), ("last_token_usage", Keep::All)])),
            ("rate_limits", Keep::All),
        ]),
    ),
]);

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

pub fn parse_token_event(v: &Value) -> Option<CodexTokenEvent> {
    let payload = payload_of(v)?;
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
                .and_then(chrono::TimeDelta::try_seconds)
                .and_then(|left| crate::util_time::parse_ts(event_ts)?.checked_add_signed(left))
                .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true))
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

pub fn parse_meta_event(v: &Value) -> Option<CodexSessionMeta> {
    let line_type = v.get("type").and_then(|t| t.as_str())?;
    let payload = payload_of(v)?;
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
        "go" => "ChatGPT Go".into(),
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
            "No Codex session data found (looked for ~/.codex/sessions). Run Codex (CLI or desktop app) once, or set a custom directory on the Providers page.",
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

    let mut files = collect_rollout_files(&sessions_dir, WalkLimits { max_depth: 4, max_files: 4000 });
    files.extend(collect_rollout_files(&archived_dir, WalkLimits { max_depth: 3, max_files: 1000 }));

    let mut sessions: HashMap<String, UsageSession> = HashMap::new();
    let mut models: HashMap<String, DiscoveredModel> = HashMap::new();
    let mut newest_limits: Option<(String, CodexRateLimits)> = None;
    let mut files_read = 0usize;
    let mut files_changed = 0usize;
    let mut unchanged = 0usize;
    let mut malformed = 0usize;

    for file in files {
        files_read += 1;
        // Metadata is taken before reading so the stored cursor never claims a
        // newer state than the content actually read.
        let Some((size, mtime_ms)) = file_size_and_mtime(&file) else {
            tracing::debug!(path = %file.display(), "codex rollout metadata unreadable");
            continue;
        };
        if let Some(c) = ctx.cursor_for(&file) {
            if c.size == size && c.mtime_ms == mtime_ms {
                unchanged += 1;
                continue;
            }
        }
        let fallback_session = fallback_session_id(&file);

        // Session metadata seen in this file
        let mut meta = CodexSessionMeta::default();
        let mut prev_totals = TokenCounts::default();
        let mut file_session_id = fallback_session;
        let mut current_model: Option<String> = None;

        let read = read_rollout_lines(&file, |line| {
            let Ok(line) = parse_kept(line, ROLLOUT_FIELDS) else { return };
            if let Some(m) = parse_meta_event(&line) {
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
                return;
            }
            let Some(event) = parse_token_event(&line) else { return };

            // Per-request usage: prefer the explicit last-usage block, otherwise
            // difference the running totals inside this file. A repeated
            // token_count carrying the same non-empty totals as the previous
            // event is not a new request: keep its rate_limits, record no usage.
            let repeated_totals = !event.totals.is_empty() && event.totals == prev_totals;
            let delta = if repeated_totals {
                TokenCounts::default()
            } else {
                match &event.last_usage {
                    Some(last) if !last.is_empty() => *last,
                    _ => difference(&event.totals, &prev_totals),
                }
            };
            if !event.totals.is_empty() {
                prev_totals = event.totals;
            }

            if let Some(rl) = &event.rate_limits {
                let newer = newest_limits.as_ref().map(|(ts, _)| event.timestamp > *ts).unwrap_or(true);
                if newer {
                    newest_limits = Some((event.timestamp.clone(), rl.clone()));
                }
            }

            if delta.is_empty() {
                return;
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
                via_tool_id: None,
                cost_source: QuotaSource::Unavailable,
            });
        });
        let stats = match read {
            Ok(stats) => stats,
            Err(e) => {
                tracing::debug!(error = %e, path = %file.display(), "codex rollout unreadable");
                continue;
            }
        };
        files_changed += 1;
        malformed += stats.skipped_too_long;
        result.cursors.push(FileCursor {
            path: file.display().to_string(),
            offset: size,
            size,
            mtime_ms,
        });
    }

    result.sessions = sessions.into_values().collect();
    result.models = models.into_values().collect();
    // The plan label belongs to the newest rate-limit snapshot we saw, not to
    // whichever file or line happened to be processed last.
    let plan: Option<String> = newest_limits
        .as_ref()
        .and_then(|(_, rl)| rl.plan_type.as_deref())
        .map(plan_display);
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
            // Files skipped as unchanged may hold a snapshot that is already
            // stored, so only report the "not written yet" placeholder when
            // every discovered file was actually read in this pass.
            if unchanged == 0 {
                result.quotas.push(unavailable_quota(
                    PROVIDER_ID,
                    "Codex",
                    Some(TOOL_ID),
                    "Session usage",
                    WindowType::Session,
                    "Codex has not written a rate-limit snapshot yet. Send one message in Codex (CLI or desktop app) and the 5-hour / weekly limits OpenAI returns will appear here.",
                    now,
                ));
            }
        }
    }

    result.state = Some(if result.usage.is_empty() && result.quotas.iter().all(|q| !q.has_value()) {
        IntegrationState::Idle
    } else {
        IntegrationState::Active
    });
    result.message = Some(format!(
        "Read {files_read} Codex session file(s) ({files_changed} changed); {} new usage record(s){}",
        result.usage.len(),
        if malformed > 0 { format!("; {malformed} line(s) skipped") } else { String::new() }
    ));
    result
}

/// Collects Codex session rollouts under `root`: plain `.jsonl` files and
/// zstd-compressed `.jsonl.zst` files (exact suffix, possibly multiple
/// concatenated zstd frames).
fn collect_rollout_files(root: &Path, limits: WalkLimits) -> Vec<PathBuf> {
    let mut files = collect_files(root, Some("jsonl"), limits);
    let compressed = collect_files(root, Some("zst"), limits)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| {
                    name.len() >= ".jsonl.zst".len()
                        && name.as_bytes()[name.len() - ".jsonl.zst".len()..]
                            .eq_ignore_ascii_case(b".jsonl.zst")
                })
                .unwrap_or(false)
        });
    files.extend(compressed);
    files
}

/// File size and modification time (milliseconds since the Unix epoch), or
/// `None` when the metadata cannot be read.
fn file_size_and_mtime(path: &Path) -> Option<(u64, Option<i64>)> {
    let meta = std::fs::metadata(path).ok()?;
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    Some((size, mtime_ms))
}

/// Strips an ASCII `suffix` from `text` regardless of ASCII case.
fn strip_ascii_suffix<'a>(text: &'a str, suffix: &str) -> &'a str {
    let bytes = text.as_bytes();
    let suffix_bytes = suffix.as_bytes();
    if bytes.len() >= suffix_bytes.len()
        && bytes[bytes.len() - suffix_bytes.len()..].eq_ignore_ascii_case(suffix_bytes)
    {
        &text[..bytes.len() - suffix_bytes.len()]
    } else {
        text
    }
}

/// Session id derived from the file name when no `session_meta` event names
/// one; both the `.zst` and `.jsonl` suffixes are stripped so a session keeps
/// the same fallback id whether it is stored as `.jsonl` or `.jsonl.zst`.
fn fallback_session_id(path: &Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("codex-session");
    let stem = strip_ascii_suffix(strip_ascii_suffix(name, ".zst"), ".jsonl");
    if stem.is_empty() {
        "codex-session".to_string()
    } else {
        stem.to_string()
    }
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

    fn parse_token_event(line: &str) -> Option<CodexTokenEvent> {
        super::parse_token_event(&parse_kept(line, ROLLOUT_FIELDS).ok()?)
    }

    fn parse_meta_event(line: &str) -> Option<CodexSessionMeta> {
        super::parse_meta_event(&parse_kept(line, ROLLOUT_FIELDS).ok()?)
    }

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

    /// Real `rate_limits` object written by Codex (monthly window, `go` plan).
    const REAL_GO_TOKEN_LINE: &str = r#"{"timestamp":"2026-12-25T11:00:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50}},"rate_limits":{"limit_id":"codex","limit_name":null,"primary":{"used_percent":42,"window_minutes":43200,"resets_at":1796537714},"secondary":null,"credits":{"has_credits":false,"unlimited":false,"balance":null},"individual_limit":null,"spend_control_reached":null,"plan_type":"go","rate_limit_reached_type":null}}}"#;

    /// 503 bytes: zstd frame (session_meta + turn_context), skippable frame,
    /// zstd frame (token_count with the real "go" rate-limit sample).
    /// Generated with Node's `zlib.zstdCompressSync` from synthetic data.
    const ZST_MULTI_FRAME: &[u8] = &[
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0xe5, 0xad, 0x04, 0x00, 0xc2, 0xc9, 0x1f,
        0x1d, 0x50, 0xa9, 0xea, 0x00, 0x23, 0xb3, 0x54, 0x3b, 0x17, 0x91, 0x23,
        0x26, 0x35, 0x36, 0xb8, 0x88, 0xaa, 0x46, 0xfc, 0x02, 0x6b, 0x17, 0x3f,
        0xa6, 0x31, 0xb3, 0xac, 0x1e, 0x02, 0x45, 0xad, 0x8f, 0xf8, 0x49, 0x46,
        0x25, 0xaa, 0x27, 0xe1, 0xfb, 0x86, 0x9f, 0x8c, 0x1d, 0x71, 0x3b, 0x92,
        0x59, 0x9c, 0xe7, 0xd0, 0x80, 0xa2, 0xd6, 0xb3, 0x63, 0x29, 0xec, 0x58,
        0xdf, 0x3f, 0x0c, 0x2d, 0xb0, 0x31, 0xc8, 0x67, 0x22, 0x10, 0x3f, 0x84,
        0xa3, 0x2c, 0x20, 0x08, 0xe6, 0xc6, 0x99, 0x52, 0x4d, 0x13, 0xdf, 0x3f,
        0xf8, 0x69, 0xff, 0x9c, 0x6c, 0x24, 0x37, 0x6f, 0xdc, 0x35, 0xc7, 0xc5,
        0x91, 0x90, 0x52, 0xa6, 0xdf, 0xf3, 0x94, 0xfa, 0xc6, 0x07, 0x6b, 0x6d,
        0x20, 0xd9, 0xc5, 0x04, 0x49, 0x53, 0x8d, 0x29, 0xa5, 0xad, 0xf6, 0xfd,
        0x8c, 0xae, 0x29, 0x47, 0xd8, 0x9f, 0x02, 0x07, 0x00, 0x40, 0x4e, 0xe0,
        0xae, 0x85, 0xb5, 0x52, 0x42, 0x14, 0x3a, 0x43, 0xd9, 0x0c, 0x7b, 0x4c,
        0xa0, 0xcc, 0x50, 0x2a, 0x4d, 0x18, 0x0d, 0x00, 0x00, 0x00, 0x61, 0x69,
        0x6d, 0x2d, 0x74, 0x65, 0x73, 0x74, 0x2d, 0x73, 0x6b, 0x69, 0x70, 0x28,
        0xb5, 0x2f, 0xfd, 0x60, 0x4b, 0x01, 0xd5, 0x09, 0x00, 0x76, 0x13, 0x3a,
        0x20, 0x50, 0x89, 0xaa, 0x03, 0xa3, 0xd8, 0x58, 0x13, 0x7c, 0x6b, 0x62,
        0xcb, 0xe2, 0xbf, 0x90, 0x90, 0x47, 0x65, 0x67, 0x26, 0x2f, 0xf7, 0x01,
        0xf4, 0x0d, 0xc7, 0x27, 0x2c, 0x66, 0x16, 0x31, 0x61, 0x32, 0x00, 0x2e,
        0x00, 0x31, 0x00, 0x4e, 0xa5, 0xd5, 0x03, 0xd7, 0x0b, 0xe8, 0x2b, 0x5d,
        0x7b, 0xe4, 0xbb, 0x79, 0x83, 0x95, 0xd4, 0xab, 0x08, 0x7a, 0x74, 0x7d,
        0x8f, 0xbe, 0x79, 0xc1, 0x39, 0x27, 0xe0, 0x1c, 0x74, 0x0e, 0x42, 0x10,
        0x82, 0x44, 0x62, 0x48, 0x10, 0x83, 0x22, 0x39, 0xc9, 0xd1, 0x9f, 0x92,
        0xcd, 0xaa, 0xb0, 0xfe, 0x42, 0xba, 0x9c, 0x3a, 0xfa, 0x62, 0x89, 0x9b,
        0x29, 0xac, 0x25, 0xed, 0x84, 0x37, 0x4b, 0x73, 0xb6, 0x9b, 0xe5, 0x24,
        0x3a, 0x3a, 0x81, 0xb4, 0xd4, 0xa1, 0x52, 0xdd, 0x9c, 0x73, 0x10, 0x74,
        0xee, 0xf8, 0x96, 0x69, 0x23, 0x39, 0xa6, 0x96, 0xed, 0x1c, 0x63, 0xd9,
        0xcd, 0x7b, 0x63, 0x8b, 0xc5, 0x21, 0xa1, 0x18, 0x58, 0x20, 0xe8, 0x9d,
        0x89, 0x5b, 0x59, 0x61, 0x72, 0x40, 0xa0, 0xb3, 0x76, 0x5c, 0xa6, 0xa4,
        0x04, 0xb7, 0x96, 0x25, 0xdc, 0x24, 0x08, 0xf4, 0x5e, 0x55, 0x50, 0x5f,
        0x5a, 0xca, 0xf1, 0x01, 0x53, 0x61, 0xf0, 0xdd, 0xb4, 0x16, 0x17, 0x5d,
        0x95, 0x5c, 0x73, 0x85, 0x00, 0xcb, 0xb2, 0xb4, 0x16, 0xf7, 0xae, 0x91,
        0x36, 0xdb, 0x53, 0x98, 0x9a, 0x83, 0xbd, 0x4e, 0xa5, 0xb5, 0xfa, 0xb8,
        0x65, 0x5c, 0x0c, 0x81, 0xad, 0x45, 0x6d, 0xb6, 0x34, 0x58, 0xba, 0xf1,
        0x46, 0xb9, 0x25, 0x23, 0x71, 0x3a, 0x96, 0x42, 0xb5, 0xd6, 0x29, 0xe5,
        0x9b, 0x05, 0x81, 0x04, 0x1e, 0x00, 0x42, 0x65, 0x70, 0x4a, 0x80, 0x8d,
        0xe5, 0x43, 0x7b, 0x65, 0x05, 0x4a, 0x41, 0xe0, 0xde, 0xe5, 0x82, 0x80,
        0xad, 0x0d, 0x2f, 0x6e, 0x60, 0x20, 0x93, 0x61, 0x4d, 0x35, 0xd3, 0xbb,
        0x52, 0xa6, 0x64, 0xc8, 0x67, 0x02, 0x63, 0x80, 0x51, 0x9c, 0xab, 0xd5,
        0xd8, 0x3b, 0x95, 0x0d, 0x6d, 0xe6, 0xb7, 0x3a, 0x58, 0xd9, 0xaa, 0x3a,
        0x0b, 0xe8, 0xb9, 0xc9, 0xd3, 0xd3, 0xba, 0x7c, 0xca, 0x05, 0x50, 0xe3,
        0xb4, 0xfa, 0xe7, 0x68, 0x40, 0xdd, 0x60, 0x04, 0x42, 0x45, 0x01,
    ];

    /// The uncompressed twin of `ZST_MULTI_FRAME` (byte-for-byte the frames'
    /// concatenated content), used to check `.jsonl` and `.jsonl.zst` agree.
    fn zst_plain_content() -> String {
        format!(
            "{}\n{}\n{}\n",
            r#"{"timestamp":"2026-12-25T10:59:00Z","type":"session_meta","payload":{"id":"zst-sess-1","cwd":"/home/dev/proj","cli_version":"0.160.1"}}"#,
            r#"{"timestamp":"2026-12-25T10:59:30Z","type":"turn_context","payload":{"model":"gpt-5-codex"}}"#,
            REAL_GO_TOKEN_LINE
        )
    }

    fn codex_day(home: &std::path::Path) -> std::path::PathBuf {
        let day = home.join(".codex").join("sessions").join("2026").join("12").join("25");
        std::fs::create_dir_all(&day).unwrap();
        day
    }

    fn collect_in(home: &std::path::Path, cursors: &BTreeMap<String, FileCursor>) -> CollectionResult {
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        CodexAdapter.collect(&ctx(&env, &settings, &http, &secrets, cursors))
    }

    #[test]
    fn parses_real_go_rate_limit_sample() {
        let e = parse_token_event(REAL_GO_TOKEN_LINE).unwrap();
        let rl = e.rate_limits.unwrap();
        assert_eq!(rl.plan_type.as_deref(), Some("go"));
        let primary = rl.primary.unwrap();
        assert_eq!(primary.used_percent, 42.0);
        assert_eq!(primary.window_minutes, Some(43200));
        assert!(primary.resets_at.is_some());
        assert!(rl.secondary.is_none());
        assert_eq!(WindowType::from_minutes(43200), WindowType::Monthly);
        assert_eq!(plan_display("go"), "ChatGPT Go");
    }

    #[test]
    fn collects_usage_plan_and_monthly_quota_from_compressed_rollout() {
        let dir = tempfile::tempdir().unwrap();
        let day = codex_day(dir.path());
        let file = day.join("rollout-2026-12-25T10-59-00-zst-sess-1.jsonl.zst");
        std::fs::write(&file, ZST_MULTI_FRAME).unwrap();

        let out = collect_in(dir.path(), &BTreeMap::new());

        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        let u = &out.usage[0];
        assert_eq!(u.model_id, "gpt-5-codex");
        assert_eq!(u.session_id.as_deref(), Some("zst-sess-1"));
        assert_eq!(u.tokens.input, 200);
        assert_eq!(u.tokens.cache_read, 800);
        assert_eq!(u.tokens.output, 50);
        assert_eq!(out.plan.as_deref(), Some("ChatGPT Go"));

        assert_eq!(out.cursors.len(), 1);
        assert_eq!(out.cursors[0].size, ZST_MULTI_FRAME.len() as u64);
        assert_eq!(out.cursors[0].offset, ZST_MULTI_FRAME.len() as u64);

        assert_eq!(out.quotas.len(), 1);
        let q = &out.quotas[0];
        assert_eq!(q.source, QuotaSource::ProviderReported);
        assert_eq!(q.window_type, WindowType::Monthly);
        assert_eq!(q.window_minutes, Some(43200));
        assert_eq!(q.used_percent, Some(42.0));
        assert_eq!(q.remaining_percent, Some(58.0));
        assert_eq!(q.plan.as_deref(), Some("ChatGPT Go"));
        assert_eq!(q.observed_at.as_deref(), Some("2026-12-25T11:00:00Z"));
        assert!(q.resets_at.is_some());

        assert_eq!(
            out.message.as_deref(),
            Some("Read 1 Codex session file(s) (1 changed); 1 new usage record(s)")
        );
    }

    #[test]
    fn plain_and_compressed_rollouts_yield_identical_dedupe_keys() {
        let plain_dir = tempfile::tempdir().unwrap();
        let plain_day = codex_day(plain_dir.path());
        std::fs::write(
            plain_day.join("rollout-2026-12-25T10-59-00-zst-sess-1.jsonl"),
            zst_plain_content(),
        )
        .unwrap();
        let plain = collect_in(plain_dir.path(), &BTreeMap::new());

        let zst_dir = tempfile::tempdir().unwrap();
        let zst_day = codex_day(zst_dir.path());
        std::fs::write(
            zst_day.join("rollout-2026-12-25T10-59-00-zst-sess-1.jsonl.zst"),
            ZST_MULTI_FRAME,
        )
        .unwrap();
        let zst = collect_in(zst_dir.path(), &BTreeMap::new());

        assert_eq!(plain.usage.len(), 1);
        assert_eq!(zst.usage.len(), 1);
        assert_eq!(plain.usage[0].dedupe_key, "codex:zst-sess-1:2026-12-25T11:00:00Z:1050");
        assert_eq!(plain.usage[0].dedupe_key, zst.usage[0].dedupe_key);
        assert_eq!(plain.usage[0].tokens, zst.usage[0].tokens);
        assert_eq!(plain.usage[0].model_id, zst.usage[0].model_id);
        assert_eq!(plain.usage[0].session_id, zst.usage[0].session_id);
    }

    #[test]
    fn unchanged_file_is_skipped_without_placeholder_quota() {
        let dir = tempfile::tempdir().unwrap();
        let day = codex_day(dir.path());
        std::fs::write(
            day.join("rollout-unchanged.jsonl"),
            "{\"timestamp\":\"2026-12-25T10:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":10,\"output_tokens\":2}}}}\n",
        )
        .unwrap();
        let empty = BTreeMap::new();
        let first = collect_in(dir.path(), &empty);
        assert_eq!(first.usage.len(), 1);
        assert_eq!(first.cursors.len(), 1);
        assert_eq!(first.quotas.len(), 1);
        assert_eq!(first.quotas[0].source, QuotaSource::Unavailable);

        let cursors: BTreeMap<String, FileCursor> = first
            .cursors
            .iter()
            .map(|c| (c.path.clone(), c.clone()))
            .collect();
        let second = collect_in(dir.path(), &cursors);
        assert!(second.usage.is_empty(), "an unchanged file is not re-read");
        assert!(
            second.quotas.is_empty(),
            "no 'not written yet' placeholder when the only file was skipped as unchanged"
        );
        assert!(second.cursors.is_empty(), "no new cursor for an unchanged file");
        assert_eq!(
            second.message.as_deref(),
            Some("Read 1 Codex session file(s) (0 changed); 0 new usage record(s)")
        );
    }

    #[test]
    fn appended_plain_rollout_keeps_model_and_session_on_second_pass() {
        let dir = tempfile::tempdir().unwrap();
        let day = codex_day(dir.path());
        let path = day.join("rollout-2026-12-25T10-59-00-roll-1.jsonl");
        let head = concat!(
            "{\"timestamp\":\"2026-12-25T10:59:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"roll-1\",\"cwd\":\"/home/dev/proj\",\"cli_version\":\"0.160.1\"}}\n",
            "{\"timestamp\":\"2026-12-25T10:59:30Z\",\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5-codex\"}}\n",
        );
        let line1 = r#"{"timestamp":"2026-12-25T11:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50}}}}"#;
        std::fs::write(&path, format!("{head}{line1}\n")).unwrap();

        let empty = BTreeMap::new();
        let first = collect_in(dir.path(), &empty);
        assert_eq!(first.usage.len(), 1);
        let key1 = first.usage[0].dedupe_key.clone();

        let cursors: BTreeMap<String, FileCursor> = first
            .cursors
            .iter()
            .map(|c| (c.path.clone(), c.clone()))
            .collect();
        // Append a second turn to the existing plain rollout.
        let line2 = r#"{"timestamp":"2026-12-25T11:05:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1500,"cached_input_tokens":900,"output_tokens":70},"last_token_usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":20}}}}"#;
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(f, "{line2}").unwrap();
        }

        let second = collect_in(dir.path(), &cursors);
        assert_eq!(
            second.usage.len(),
            2,
            "the whole changed file is re-read; the old record repeats with the same dedupe key"
        );
        let old = second
            .usage
            .iter()
            .find(|u| u.timestamp == "2026-12-25T11:00:00Z")
            .unwrap();
        assert_eq!(old.dedupe_key, key1);
        let new_record = second
            .usage
            .iter()
            .find(|u| u.timestamp == "2026-12-25T11:05:00Z")
            .unwrap();
        assert_eq!(new_record.model_id, "gpt-5-codex");
        assert_eq!(new_record.session_id.as_deref(), Some("roll-1"));
        assert_eq!(new_record.tokens.input, 400);
        assert_eq!(new_record.tokens.cache_read, 100);
        assert_eq!(new_record.tokens.output, 20);
        assert_ne!(new_record.dedupe_key, key1);
        assert!(second.message.as_deref().unwrap().contains("(1 changed)"));
    }

    #[test]
    fn repeated_token_count_totals_are_not_double_counted() {
        let dir = tempfile::tempdir().unwrap();
        let day = codex_day(dir.path());
        let lines = [
            // First event: totals (1000 in, 100 out), rate limit 10%.
            r#"{"timestamp":"2026-12-25T11:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"output_tokens":100}},"rate_limits":{"plan_type":"plus","primary":{"used_percent":10,"window_minutes":300,"resets_at":1791495755}}}}"#,
            // Same non-empty totals repeated: keep its fresher rate_limits,
            // but record no second usage event.
            r#"{"timestamp":"2026-12-25T11:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"output_tokens":100}},"rate_limits":{"plan_type":"plus","primary":{"used_percent":55,"window_minutes":300,"resets_at":1791495755}}}}"#,
            // No info/totals at all: still contributes its rate_limits (and is
            // the newest snapshot), and records no usage.
            r#"{"timestamp":"2026-12-25T11:02:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"go","primary":{"used_percent":70,"window_minutes":300,"resets_at":1791495755}}}}"#,
            // New totals: a real new request (200 fresh input, 50 output).
            r#"{"timestamp":"2026-12-25T11:03:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1200,"output_tokens":150}}}}"#,
        ];
        std::fs::write(day.join("rollout-repeat.jsonl"), format!("{}\n", lines.join("\n"))).unwrap();

        let out = collect_in(dir.path(), &BTreeMap::new());

        assert_eq!(out.usage.len(), 2, "repeated and totals-less token_count events record no usage");
        assert_eq!(out.usage[0].tokens.input, 1000);
        assert_eq!(out.usage[0].tokens.output, 100);
        assert_eq!(out.usage[1].tokens.input, 200);
        assert_eq!(out.usage[1].tokens.output, 50);

        let five = out
            .quotas
            .iter()
            .find(|q| q.window_type == WindowType::FiveHour)
            .unwrap();
        assert_eq!(five.used_percent, Some(70.0), "the totals-less event's rate_limits still count");
        assert_eq!(out.plan.as_deref(), Some("ChatGPT Go"));
    }

    #[test]
    fn corrupt_compressed_rollout_does_not_panic_or_block_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let day = codex_day(dir.path());
        std::fs::write(day.join("rollout-broken.jsonl.zst"), b"this is definitely not zstd data").unwrap();
        // Valid zstd magic followed by a truncated frame header.
        std::fs::write(day.join("rollout-truncated.jsonl.zst"), [0x28u8, 0xb5, 0x2f, 0xfd, 0x00]).unwrap();
        std::fs::write(
            day.join("rollout-good.jsonl"),
            format!(
                "{}\n{}\n",
                r#"{"timestamp":"2026-12-25T10:59:30Z","type":"turn_context","payload":{"model":"gpt-5-codex"}}"#,
                TOKEN_LINE
            ),
        )
        .unwrap();

        let out = collect_in(dir.path(), &BTreeMap::new());

        assert!(out.detected);
        assert_eq!(out.usage.len(), 1, "the valid sibling file is still collected");
        assert_eq!(out.usage[0].model_id, "gpt-5-codex");
        assert_eq!(out.cursors.len(), 1, "no cursor is stored for an unreadable file");
        assert!(out.cursors[0].path.ends_with("rollout-good.jsonl"));
        assert!(out.quotas.iter().any(|q| q.source == QuotaSource::ProviderReported));
        assert_eq!(
            out.message.as_deref(),
            Some("Read 3 Codex session file(s) (1 changed); 1 new usage record(s)")
        );
    }

    #[test]
    fn an_absurd_reset_time_is_ignored() {
        for secs in [i64::MAX, 9_000_000_000_000_000, -5_000_000_000_000_000] {
            let line = format!(
                r#"{{"timestamp":"2026-12-25T11:00:00Z","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":10,"window_minutes":300,"resets_in_seconds":{secs}}}}}}}}}"#
            );
            let window = parse_token_event(&line).unwrap().rate_limits.unwrap().primary.unwrap();
            assert_eq!((window.used_percent, window.resets_at), (10.0, None));
        }
    }
}
