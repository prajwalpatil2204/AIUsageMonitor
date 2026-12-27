//! OpenCode collector — independent, multi-provider, multi-model tracking.
//!
//! OpenCode is not a provider: it is a *tool* that can talk to many providers
//! and many models, sometimes switching models inside a single session. This
//! collector therefore records, for **every assistant message**:
//!
//! | field | source |
//! |---|---|
//! | source application | `opencode` (always) |
//! | actual provider | the message's own `model.providerID` / `providerID` |
//! | actual model | the message's own `model.id` / `modelID`, verbatim |
//! | session | `session_id` |
//! | request id | message id (stable across re-reads) |
//! | tokens | `tokens.input/output/reasoning/cache.read/cache.write` |
//! | reported cost | `cost` when OpenCode recorded a non-zero one |
//!
//! **Data sources** (in priority order, all read-only):
//! 1. `opencode.db` SQLite database (current versions) — opened read-only,
//!    honouring WAL, with a `VACUUM INTO` fallback when the file cannot be
//!    opened directly. Both the v2 schema (`session_v2` + `session_message`)
//!    and the v1 schema (`session` + `message`) are supported.
//! 2. Legacy JSON storage (`storage/message/<session>/<id>.json`) for pre-1.2
//!    installs, used only when no database exists.
//!
//! **Guarantees covered by tests:**
//! * two providers and two models in the same session stay separate records;
//! * a model change inside one session is preserved (session keeps the ordered
//!   list of every model used);
//! * the same message found in two stores (v1 + v2, or JSON + SQLite) is stored
//!   once — the dedupe key is the OpenCode message id;
//! * models are discovered from real records, never guessed from a provider
//!   name;
//! * historical models stay in the registry after they leave the config.

use crate::db::Database;
use crate::error::{AimError, Result};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::{not_detected, CollectContext, ProviderAdapter};
use crate::quota::{provider_reported_quota, unavailable_quota};
use crate::types::*;
use crate::util_time::{from_unix_millis, now_utc};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const PROVIDER_ID: &str = ProviderId::OPENCODE;
pub const TOOL_ID: &str = ToolId::OPENCODE;
pub const DISPLAY_NAME: &str = "OpenCode";

#[derive(Default)]
pub struct OpenCodeAdapter;

impl ProviderAdapter for OpenCodeAdapter {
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
        "Reads OpenCode's local database (or legacy JSON storage). Every assistant message is \
         attributed to the provider and model OpenCode actually used — OpenCode requests are never \
         merged into a single provider or model. Claude requests made through OpenCode are included \
         here and under Claude Code. For its free models OpenCode only reports when the limit is \
         reached and when it resets, not how much is left."
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            provider_reported_quota: false,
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

/// One assistant message as stored by OpenCode, normalised.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCodeMessage {
    pub message_id: String,
    pub session_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub variant: Option<String>,
    pub timestamp: String,
    pub tokens: TokenCounts,
    pub reported_cost_usd: Option<f64>,
}

/// Provider id OpenCode records for requests it routed through Claude Code.
/// Those same requests are written to `~/.claude/projects` and collected by the
/// Claude Code integration with exact model ids, so recording them here too
/// would double count them while the Claude collector is enabled. That collector
/// marks them with `via_tool_id`, which is how they appear under OpenCode.
const CLAUDE_AGENT_PROVIDER: &str = "claude-agent";

/// Normalises an OpenCode provider id into our canonical, lowercase form while
/// never inventing a provider. Unknown ids are kept verbatim (lowercased).
pub fn normalize_provider_id(raw: &str) -> String {
    let trimmed = raw.trim().to_lowercase();
    let mapped = match trimmed.as_str() {
        "claude" | "anthropic" | "claude-code" | "claude-agent" => "anthropic",
        "openai" | "openai-codex" | "codex" => "openai",
        "open-router" | "openrouter" => "openrouter",
        "gemini" | "google" | "google-vertex" | "vertex" => "google",
        "github-copilot" | "copilot" => "github-copilot",
        "opencode" | "opencode-zen" => "opencode",
        "opencode-go" => "opencode-go",
        "deepseek" => "deepseek",
        "ollama" | "local" => "ollama",
        "" => "unknown",
        other => other,
    };
    mapped.to_string()
}

/// Parses an OpenCode message payload (the JSON in `session_message.data` or a
/// legacy storage file) into a normalised record. Supports both the nested
/// (`model: {id, providerID}`) and flat (`modelID`/`providerID`) shapes.
pub fn parse_message_data(data: &Value, message_id: &str, session_id: &str, time_created_ms: Option<i64>) -> Option<OpenCodeMessage> {
    let role = data.get("role").and_then(|r| r.as_str());
    let kind = data.get("type").and_then(|r| r.as_str());
    let is_assistant = role == Some("assistant") || kind == Some("assistant");
    if !is_assistant {
        return None;
    }
    parse_assistant_payload(data, message_id, session_id, time_created_ms)
}

/// Parses an assistant message payload whose role is already known (for example
/// a row from `session_message`, where the role lives in the `type` column and
/// `data` carries neither `role` nor `type`).
fn parse_assistant_payload(data: &Value, message_id: &str, session_id: &str, time_created_ms: Option<i64>) -> Option<OpenCodeMessage> {
    // model identification — never derived from the provider name
    let (model_id, provider_id, variant) = extract_model(data)?;
    if model_id.trim().is_empty() {
        return None;
    }

    let tokens = extract_tokens(data);
    let reported_cost = data
        .get("cost")
        .and_then(|c| c.as_f64())
        .filter(|c| *c > 0.0);

    if tokens.is_empty() && reported_cost.is_none() {
        return None;
    }

    let ts_ms = data
        .get("time")
        .and_then(|t| t.get("completed").or_else(|| t.get("created")))
        .and_then(|v| v.as_i64())
        .or(time_created_ms);
    let timestamp = ts_ms.and_then(from_unix_millis).unwrap_or_else(now_utc);

    Some(OpenCodeMessage {
        message_id: message_id.to_string(),
        session_id: session_id.to_string(),
        provider_id: normalize_provider_id(&provider_id),
        model_id: model_id.trim().to_string(),
        variant,
        timestamp,
        tokens,
        reported_cost_usd: reported_cost,
    })
}

fn extract_model(data: &Value) -> Option<(String, String, Option<String>)> {
    // v2: {"model": {"id": "...", "providerID": "...", "variant": "..."}}
    if let Some(model) = data.get("model") {
        if let Some(obj) = model.as_object() {
            let id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let provider = obj
                .get("providerID")
                .or_else(|| obj.get("providerId"))
                .or_else(|| obj.get("provider"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let variant = obj.get("variant").and_then(|v| v.as_str()).map(|s| s.to_string());
            if !id.is_empty() {
                return Some((id, provider, variant));
            }
        } else if let Some(s) = model.as_str() {
            if !s.is_empty() {
                let provider = data
                    .get("providerID")
                    .or_else(|| data.get("providerId"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                return Some((s.to_string(), provider, None));
            }
        }
    }
    // v1: flat modelID / providerID
    let model_id = data
        .get("modelID")
        .or_else(|| data.get("modelId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let provider = data
        .get("providerID")
        .or_else(|| data.get("providerId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if model_id.is_empty() {
        return None;
    }
    Some((model_id, provider, None))
}

/// Token extraction.
///
/// OpenCode's token counts are additive (`total = input + output + reasoning +
/// cache.read + cache.write`), so `input` already excludes cache reads and is
/// stored unchanged. `reasoning` is not part of `output` in OpenCode's numbers,
/// but [`TokenCounts::reasoning`] is documented as a subset of `output`, so it
/// is folded into `output` and also reported as `reasoning`.
fn extract_tokens(data: &Value) -> TokenCounts {
    let Some(tokens) = data.get("tokens") else {
        return TokenCounts::default();
    };
    let get_i64 = |v: &Value, key: &str| -> i64 { v.get(key).and_then(|x| x.as_i64()).unwrap_or(0) };
    let cache_read = tokens
        .get("cache")
        .map(|c| get_i64(c, "read"))
        .unwrap_or_else(|| get_i64(tokens, "cache_read"));
    let cache_write = tokens
        .get("cache")
        .map(|c| get_i64(c, "write"))
        .unwrap_or_else(|| get_i64(tokens, "cache_write"));
    let raw_input = get_i64(tokens, "input");
    let output = get_i64(tokens, "output");
    let reasoning = get_i64(tokens, "reasoning");
    TokenCounts {
        input: raw_input,
        output: output + reasoning,
        cache_read,
        cache_write,
        reasoning,
    }
}

/// Raw provider id declared by a payload (before canonical normalisation).
fn raw_provider_id(data: &Value) -> String {
    extract_model(data).map(|(_, provider, _)| provider).unwrap_or_default()
}

/// Finds the OpenCode database / storage locations to read.
pub fn locate_sources(ctx: &CollectContext<'_>) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut data_dirs: Vec<PathBuf> = Vec::new();
    if let Some(over) = ctx
        .dir_override("opencodeDir")
        .or_else(|| ctx.settings.opencode_dir_override.as_deref().map(|p| crate::paths::expand_tilde(ctx.env, p)))
    {
        data_dirs.push(over);
    } else {
        data_dirs = ctx.env.opencode_dirs();
    }

    let mut db_path: Option<PathBuf> = None;
    for dir in &data_dirs {
        if let Some(over) = ctx.env.opencode_db_override(dir) {
            if over.is_file() {
                db_path = Some(over.clone());
                sources.push(over);
                break;
            }
        }
        let candidate = dir.join("opencode.db");
        sources.push(candidate.clone());
        if candidate.is_file() && db_path.is_none() {
            db_path = Some(candidate);
            break;
        }
        // channel-specific databases: opencode-<channel>.db
        if dir.is_dir() {
            let files = collect_files(dir, Some("db"), WalkLimits { max_depth: 1, max_files: 25 });
            if let Some(f) = files.into_iter().find(|f| {
                f.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("opencode") && n.ends_with(".db"))
                    .unwrap_or(false)
            }) {
                db_path = Some(f.clone());
                sources.push(f);
                break;
            }
        }
    }

    let storage_dirs: Vec<PathBuf> = data_dirs.iter().map(|d| d.join("storage")).filter(|d| d.is_dir()).collect();
    for s in &storage_dirs {
        sources.push(s.clone());
    }
    (db_path, sources)
}

fn collect(ctx: &CollectContext<'_>) -> CollectionResult {
    let caps = OpenCodeAdapter.capabilities();
    let (db_path, source_paths) = locate_sources(ctx);
    let sources: Vec<String> = source_paths.iter().map(|p| p.display().to_string()).collect();

    let storage_dirs: Vec<PathBuf> = source_paths.iter().filter(|p| p.is_dir() && p.ends_with("storage")).cloned().collect();

    if db_path.is_none() && storage_dirs.is_empty() {
        return not_detected(
            PROVIDER_ID,
            DISPLAY_NAME,
            TOOL_ID,
            sources,
            "No OpenCode data found (looked for opencode.db in the OpenCode data directory). Run OpenCode once, or set a custom directory on the Providers page.",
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

    let mut messages: Vec<OpenCodeMessage> = Vec::new();
    let mut session_meta: HashMap<String, SessionMeta> = HashMap::new();
    let mut read_notes: Vec<String> = Vec::new();

    if let Some(path) = &db_path {
        match read_database(path, ctx) {
            Ok((msgs, meta, note, cursor)) => {
                messages.extend(msgs);
                session_meta.extend(meta);
                read_notes.push(note);
                result.cursors.push(cursor);
            }
            Err(e) => {
                tracing::warn!(error = %e, "opencode database read failed");
                result.error = Some(format!("Could not read {}: {e}", path.display()));
            }
        }
    } else {
        for dir in &storage_dirs {
            match read_legacy_storage(dir) {
                Ok((msgs, meta, note)) => {
                    messages.extend(msgs);
                    session_meta.extend(meta);
                    read_notes.push(note);
                }
                Err(e) => {
                    read_notes.push(format!("legacy storage {}: {e}", dir.display()));
                }
            }
        }
    }

    // Dedupe across sources by OpenCode message id: the same request can appear
    // in the v1 and v2 tables, or in both JSON storage and the database.
    let mut unique: HashMap<String, OpenCodeMessage> = HashMap::new();
    for m in messages {
        unique
            .entry(m.message_id.clone())
            .and_modify(|existing| {
                if existing.tokens.total() < m.tokens.total() {
                    *existing = m.clone();
                }
            })
            .or_insert(m);
    }
    let mut messages: Vec<OpenCodeMessage> = unique.into_values().collect();
    messages.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));

    // ---- sessions (preserving model changes inside a session) -----------
    let mut sessions: HashMap<String, UsageSession> = HashMap::new();
    let mut models: HashMap<(String, String), DiscoveredModel> = HashMap::new();

    for m in &messages {
        let provider_display = crate::models::provider_display_name(&m.provider_id);
        let model_display = crate::models::friendly_display_name(&m.provider_id, &m.model_id);
        let meta = session_meta.get(&m.session_id);

        let session = sessions.entry(m.session_id.clone()).or_insert_with(|| UsageSession {
            session_id: m.session_id.clone(),
            tool_id: ToolId::new(TOOL_ID),
            provider_id: ProviderId::new(&m.provider_id),
            project: meta.and_then(|s| s.directory.as_deref()).map(crate::providers::claude::project_label_from_cwd),
            title: meta.and_then(|s| s.title.clone()),
            started_at: Some(m.timestamp.clone()),
            last_activity_at: Some(m.timestamp.clone()),
            models: Vec::new(),
        });
        // The session's provider stays the first one seen, but every model used
        // (including across providers) is appended in order — a model change
        // mid-session is preserved, never collapsed.
        if !session.models.contains(&m.model_id) {
            session.models.push(m.model_id.clone());
        }
        if let Some(last) = &session.last_activity_at {
            if m.timestamp > *last {
                session.last_activity_at = Some(m.timestamp.clone());
            }
        }
        if let Some(start) = &session.started_at {
            if m.timestamp < *start {
                session.started_at = Some(m.timestamp.clone());
            }
        }

        let key = (m.provider_id.clone(), m.model_id.clone());
        models
            .entry(key)
            .and_modify(|d| {
                if let Some(last) = &d.last_seen_at {
                    if m.timestamp > *last {
                        d.last_seen_at = Some(m.timestamp.clone());
                    }
                }
                if let Some(first) = &d.first_seen_at {
                    if m.timestamp < *first {
                        d.first_seen_at = Some(m.timestamp.clone());
                    }
                }
            })
            .or_insert_with(|| DiscoveredModel {
                provider_id: ProviderId::new(&m.provider_id),
                model_id: m.model_id.clone(),
                display_name: model_display.clone(),
                first_seen_at: Some(m.timestamp.clone()),
                last_seen_at: Some(m.timestamp.clone()),
            });

        result.usage.push(UsageRecord {
            // The message id is globally stable inside OpenCode, so the same
            // request read from two sources can never be stored twice.
            dedupe_key: format!("opencode:{}", m.message_id),
            tool_id: ToolId::new(TOOL_ID),
            via_tool_id: None,
            provider_id: ProviderId::new(&m.provider_id),
            model_id: m.model_id.clone(),
            model_display_name: model_display,
            session_id: Some(m.session_id.clone()),
            request_id: Some(m.message_id.clone()),
            project: meta.and_then(|s| s.directory.as_deref()).map(crate::providers::claude::project_label_from_cwd),
            timestamp: m.timestamp.clone(),
            tokens: m.tokens,
            reported_cost_usd: m.reported_cost_usd,
            estimated_cost_usd: None,
            cost_source: if m.reported_cost_usd.is_some() { QuotaSource::ProviderReported } else { QuotaSource::Unavailable },
        });
        let _ = provider_display;
    }

    result.sessions = sessions.into_values().collect();
    result.models = models.into_values().collect();

    // Provider rows so that every provider OpenCode talked to exists in the
    // database with a readable name.
    let mut seen_providers: Vec<String> = result.usage.iter().map(|u| u.provider_id.as_str().to_string()).collect();
    seen_providers.sort();
    seen_providers.dedup();
    result.account_label = if seen_providers.is_empty() {
        None
    } else {
        Some(format!("{} provider(s) used", seen_providers.len()))
    };

    // OpenCode never says how much free usage is left, only that the limit was
    // hit and when it lifts. Limits of Anthropic/OpenAI/etc. come from those
    // providers' own collectors.
    let free_limit = db_path.as_deref().and_then(|path| latest_free_limit(path, ctx.now));
    result.quotas.push(free_limit_quota(free_limit.as_ref(), ctx.now));

    result.state = Some(if result.usage.is_empty() { IntegrationState::Idle } else { IntegrationState::Active });
    result.message = Some(if read_notes.is_empty() {
        format!("{} usage record(s) across {} provider(s)", result.usage.len(), seen_providers.len())
    } else {
        read_notes.join("; ")
    });
    result
}

/// Label of the window that tracks OpenCode's free models.
const FREE_LIMIT_LABEL: &str = "Free models";
/// Claude's longest window is weekly, so older readings have always reset.
const CLAUDE_LIMIT_LOOKBACK_DAYS: i64 = 8;
const FREE_LIMIT_LOOKBACK_DAYS: i64 = 30;

/// The newest limit reading Claude returned to OpenCode.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeLimitReading {
    /// Window name to `{utilization, resetsAt}`, exactly as Claude sent it.
    pub windows: Value,
    pub observed_at: String,
    pub source: PathBuf,
}

/// Reads the limit figures OpenCode stores with finished Claude replies.
/// Used by the Claude collector, which owns Claude's quota windows.
pub fn latest_claude_limits(ctx: &CollectContext<'_>) -> Option<ClaudeLimitReading> {
    let source = locate_sources(ctx).0?;
    let db = Database::open_read_only(&source).ok()?;
    let since = ctx.now.timestamp_millis() - CLAUDE_LIMIT_LOOKBACK_DAYS * 86_400_000;
    let (observed_ms, windows): (i64, String) = db
        .connection()
        .query_row(
            "SELECT CAST(COALESCE(json_extract(data, '$.time.completed'), time_created) AS INTEGER),
                    json_extract(data, '$.native.rateLimit.unifiedWindows')
             FROM session_message
             WHERE type = 'assistant' AND time_created >= ?1
               AND json_extract(data, '$.model.providerID') = ?2
               AND json_type(data, '$.native.rateLimit.unifiedWindows') = 'object'
             ORDER BY time_created DESC LIMIT 1",
            rusqlite::params![since, CLAUDE_AGENT_PROVIDER],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()?;
    Some(ClaudeLimitReading {
        windows: serde_json::from_str(&windows).ok()?,
        observed_at: from_unix_millis(observed_ms)?,
        source,
    })
}

/// What OpenCode recorded about running out of free usage.
#[derive(Debug, Clone, PartialEq)]
pub struct FreeLimit {
    /// The last time a request was refused.
    pub last_hit_ms: i64,
    /// Reset time while the limit is in force; `None` once it has passed or a
    /// free request has succeeded again.
    pub active_until_ms: Option<i64>,
}

fn latest_free_limit(path: &Path, now: DateTime<Utc>) -> Option<FreeLimit> {
    let db = Database::open_read_only(path).ok()?;
    let conn = db.connection();
    let since = now.timestamp_millis() - FREE_LIMIT_LOOKBACK_DAYS * 86_400_000;
    let last_success: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(time_created), 0) FROM session_message
             WHERE type = 'assistant' AND time_created >= ?1
               AND json_extract(data, '$.model.providerID') = ?2
               AND json_extract(data, '$.error') IS NULL
               AND json_extract(data, '$.tokens.output') > 0",
            rusqlite::params![since, PROVIDER_ID],
            |r| r.get(0),
        )
        .ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT time_created,
                    CAST(COALESCE(json_extract(data, '$.time.completed'), time_created) AS INTEGER),
                    CAST(json_extract(data, '$.error.retryAfterMs') AS INTEGER)
             FROM session_message
             WHERE type = 'assistant' AND time_created >= ?1
               AND json_extract(data, '$.error.type') = 'provider.free-limit'
             ORDER BY time_created ASC",
        )
        .ok()?;
    let hits: Vec<(i64, i64, Option<i64>)> = stmt
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .ok()?
        .flatten()
        .collect();
    // Every further refusal computes the same reset time a second or so apart.
    // The first one is used, so the window (and its alert) stays the same.
    let active_until_ms = hits
        .iter()
        .filter(|(created, _, _)| *created > last_success)
        .filter_map(|(_, hit, retry)| retry.map(|r| hit + r))
        .find(|resets| *resets > now.timestamp_millis());
    Some(FreeLimit { last_hit_ms: hits.last()?.1, active_until_ms })
}

/// Turns the free-limit state into a quota window: 0% left while the limit is
/// in force, otherwise "not available" because OpenCode gives no figure.
fn free_limit_quota(limit: Option<&FreeLimit>, now: DateTime<Utc>) -> QuotaRecord {
    if let Some(resets_at_ms) = limit.and_then(|l| l.active_until_ms) {
        // No `observed_at`: the refusal stays true until the reset time, so it
        // must not be flagged as an old reading while the limit is in force.
        return provider_reported_quota(
            PROVIDER_ID,
            DISPLAY_NAME,
            Some(TOOL_ID),
            None,
            FREE_LIMIT_LABEL,
            WindowType::ProviderSpecific,
            None,
            100.0,
            from_unix_millis(resets_at_ms),
            None,
            Some("OpenCode reported that its free usage has run out. Free models work again after the reset.".to_string()),
            now,
        );
    }
    let mut detail = "OpenCode does not report how much free usage is left, only when the limit is reached. The reset time appears here when that happens.".to_string();
    if let Some(at) = limit.and_then(|l| ts_from_ms(l.last_hit_ms)) {
        detail.push_str(&format!(" Last reached on {}.", at.with_timezone(&Local).format("%-d %b at %-I:%M %p")));
    }
    unavailable_quota(PROVIDER_ID, DISPLAY_NAME, Some(TOOL_ID), FREE_LIMIT_LABEL, WindowType::ProviderSpecific, &detail, now)
}

#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    pub directory: Option<String>,
    pub title: Option<String>,
    pub fork_session_id: Option<String>,
    pub time_created: Option<i64>,
}

/// Reads the OpenCode SQLite database (v2 schema preferred, v1 fallback).
pub fn read_database(
    path: &Path,
    ctx: &CollectContext<'_>,
) -> Result<(Vec<OpenCodeMessage>, HashMap<String, SessionMeta>, String, FileCursor)> {
    let db = open_readonly(path)?;
    let conn = db.connection();

    let has_table = |name: &str| -> bool {
        conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1", [name], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0
    };
    let columns_of = |table: &str| -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
                for r in rows.flatten() {
                    out.push(r);
                }
            }
        }
        out
    };

    // Incremental cursor: re-read a small overlap window so in-flight messages
    // are finalised; the dedupe key guarantees no duplicates. The stored offset
    // is kept as the baseline so the cursor never drifts backwards.
    let cursor_key = cursor_key_for(path);
    let stored_ms: i64 = ctx.cursors.get(&cursor_key).map(|c| c.offset as i64).unwrap_or(0);
    let since_ms: i64 = (stored_ms - 5 * 60 * 1000).max(0);
    let mut max_seen_ms = stored_ms;
    let skip_claude_agent = ctx.settings.provider_enabled(ProviderId::CLAUDE);

    let mut messages: Vec<OpenCodeMessage> = Vec::new();
    let mut sessions: HashMap<String, SessionMeta> = HashMap::new();

    if has_table("session_v2") && has_table("session_message") {
        let cols = columns_of("session_message");
        let has_type = cols.iter().any(|c| c == "type");
        let has_data = cols.iter().any(|c| c == "data");
        if has_data {
            let has_time_updated = cols.iter().any(|c| c == "time_updated");
            let cursor_col = if has_time_updated { "m.time_updated" } else { "m.time_created" };
            // NOTE: the SELECT must stay at exactly 9 columns — the row
            // destructuring below has no slot for `m.type`, and a TEXT value
            // landing in an integer slot would make every row fail conversion
            // (silently dropped by `rows.flatten()`). The WHERE clause already
            // filters to assistant messages, so the type column is never read.
            let sql = format!(
                "SELECT m.id, m.session_id, m.time_created, m.data, s.directory, s.title, s.fork_session_id, s.time_created, {cursor_col}
                 FROM session_message m LEFT JOIN session_v2 s ON s.id = m.session_id
                 WHERE {cursor_col} >= ?1 {}
                 ORDER BY {cursor_col} ASC",
                if has_type { "AND m.type = 'assistant'" } else { "" }
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([since_ms], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                ))
            })?;
            let mut claude_agent_skipped = 0usize;
            for row in rows.flatten() {
                let (id, session_id, time_created, data, directory, title, fork_session_id, session_created, cursor_ts) = row;
                if let Some(t) = cursor_ts {
                    max_seen_ms = max_seen_ms.max(t);
                }
                sessions.entry(session_id.clone()).or_insert_with(|| SessionMeta {
                    directory,
                    title,
                    fork_session_id: fork_session_id.clone(),
                    time_created: session_created,
                });
                // Mirror OpenCode's own stats filter: forked sessions copy the
                // parent's history, so messages older than the fork would be
                // counted twice.
                if fork_session_id.is_some() {
                    if let (Some(msg_ts), Some(sess_ts)) = (time_created, session_created) {
                        if msg_ts < sess_ts {
                            continue;
                        }
                    }
                }
                let Some(raw) = data else { continue };
                let Ok(value) = serde_json::from_str::<Value>(&raw) else { continue };
                let raw_provider = raw_provider_id(&value);
                let parsed = if has_type {
                    parse_assistant_payload(&value, &id, &session_id, time_created)
                } else {
                    parse_message_data(&value, &id, &session_id, time_created)
                };
                let Some(parsed) = parsed else { continue };
                if skip_claude_agent && raw_provider.trim().eq_ignore_ascii_case(CLAUDE_AGENT_PROVIDER) {
                    claude_agent_skipped += 1;
                    continue;
                }
                messages.push(parsed);
            }
            let mut note = format!("opencode.db (schema v2): {} message(s)", messages.len());
            if claude_agent_skipped > 0 {
                note.push_str(&format!("; {} handled by the Claude Code integration", claude_agent_skipped));
            }
            let cursor = FileCursor {
                path: cursor_key.clone(),
                offset: max_seen_ms.max(0) as u64,
                size: 0,
                mtime_ms: None,
            };
            return Ok((messages, sessions, note, cursor));
        }
    }

    if has_table("message") {
        let cols = columns_of("message");
        let has_data = cols.iter().any(|c| c == "data");
        if has_data {
            let has_time_updated = cols.iter().any(|c| c == "time_updated");
            let cursor_col = if has_time_updated { "time_updated" } else { "time_created" };
            let sql = format!(
                "SELECT id, session_id, time_created, data, {cursor_col} FROM message WHERE {cursor_col} >= ?1 ORDER BY {cursor_col} ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([since_ms], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })?;
            let mut claude_agent_skipped = 0usize;
            for row in rows.flatten() {
                let (id, session_id, time_created, data, cursor_ts) = row;
                if let Some(t) = cursor_ts {
                    max_seen_ms = max_seen_ms.max(t);
                }
                let Some(raw) = data else { continue };
                let Ok(value) = serde_json::from_str::<Value>(&raw) else { continue };
                let raw_provider = raw_provider_id(&value);
                let Some(parsed) = parse_message_data(&value, &id, &session_id, time_created) else { continue };
                if skip_claude_agent && raw_provider.trim().eq_ignore_ascii_case(CLAUDE_AGENT_PROVIDER) {
                    claude_agent_skipped += 1;
                    continue;
                }
                messages.push(parsed);
            }
            if has_table("session") {
                let scols = columns_of("session");
                let dir_col = if scols.iter().any(|c| c == "directory") { "directory" } else { "NULL" };
                let title_col = if scols.iter().any(|c| c == "title") { "title" } else { "NULL" };
                let sql = format!("SELECT id, {dir_col}, {title_col} FROM session");
                if let Ok(mut stmt) = conn.prepare(&sql) {
                    if let Ok(rows) = stmt.query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?))
                    }) {
                        for row in rows.flatten() {
                            sessions.insert(row.0, SessionMeta { directory: row.1, title: row.2, ..Default::default() });
                        }
                    }
                }
            }
            let mut note = format!("opencode.db (schema v1): {} message(s)", messages.len());
            if claude_agent_skipped > 0 {
                note.push_str(&format!("; {} handled by the Claude Code integration", claude_agent_skipped));
            }
            let cursor = FileCursor {
                path: cursor_key.clone(),
                offset: max_seen_ms.max(0) as u64,
                size: 0,
                mtime_ms: None,
            };
            return Ok((messages, sessions, note, cursor));
        }
    }

    Err(AimError::InvalidData(format!(
        "{} has no recognised OpenCode tables (session_message/message not found)",
        path.display()
    )))
}

/// Opens a SQLite database read-only, falling back to a temporary copy when the
/// file cannot be opened directly (e.g. a read-only filesystem or a locked WAL).
pub fn open_readonly(path: &Path) -> Result<Database> {
    match Database::open_read_only(path) {
        Ok(db) => {
            // Force a tiny query so a lazily-detected failure is caught here.
            match db.connection().query_row("SELECT 1", [], |r| r.get::<_, i64>(0)) {
                Ok(_) => Ok(db),
                Err(e) => {
                    tracing::debug!(error = %e, "direct read-only open failed, trying a copy");
                    copy_and_open(path)
                }
            }
        }
        Err(e) => {
            tracing::debug!(error = %e, "direct read-only open failed, trying a copy");
            copy_and_open(path)
        }
    }
}

fn copy_and_open(path: &Path) -> Result<Database> {
    let tmp_dir = std::env::temp_dir().join("ai-usage-monitor");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| AimError::io(tmp_dir.clone(), e))?;
    let dest = tmp_dir.join(format!(
        "opencode-snapshot-{}.db",
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    {
        let src = Database::open_read_only(path)?;
        // VACUUM INTO produces a consistent snapshot including WAL contents.
        src.connection().execute("VACUUM INTO ?1", [dest.display().to_string()])?;
    }
    Database::open_read_only(&dest)
}

/// Legacy pre-1.2 JSON storage: `storage/message/<sessionID>/<messageID>.json`.
fn read_legacy_storage(storage_root: &Path) -> Result<(Vec<OpenCodeMessage>, HashMap<String, SessionMeta>, String)> {
    let message_root = storage_root.join("message");
    let mut messages = Vec::new();
    let mut sessions: HashMap<String, SessionMeta> = HashMap::new();
    if !message_root.is_dir() {
        return Err(AimError::missing_data("opencode", "no message/ directory in legacy storage"));
    }
    let files = collect_files(&message_root, Some("json"), WalkLimits { max_depth: 3, max_files: 20_000 });
    for file in files {
        let session_id = file
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let message_id = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let Ok(raw) = crate::providers::common::jsonl::read_text_bounded(&file, 4 * 1024 * 1024) else { continue };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else { continue };
        sessions.entry(session_id.clone()).or_default();
        if let Some(parsed) = parse_message_data(&value, &message_id, &session_id, None) {
            messages.push(parsed);
        }
    }
    let note = format!("legacy JSON storage: {} message(s)", messages.len());
    Ok((messages, sessions, note))
}

/// Incremental cursor key used by the scheduler to store the newest processed
/// message time. Stored through the generic cursor table.
pub fn cursor_key_for(db_path: &Path) -> String {
    format!("opencode-db:{}", db_path.display())
}

/// Persists the newest message timestamp so the next run only reads new rows.
pub fn store_cursor(db: &Database, db_path: &Path, newest_ms: i64) -> Result<()> {
    let cursor = FileCursor {
        path: cursor_key_for(db_path),
        offset: newest_ms.max(0) as u64,
        size: 0,
        mtime_ms: Some(chrono::Utc::now().timestamp_millis()),
    };
    crate::db::repo::save_cursor(db, &cursor)
}

/// Public helper used by tests and by the CLI to build a `DateTime` in UTC.
pub fn ts_from_ms(ms: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database as AimDatabase;
    use crate::paths::{HostOs, PathEnv};
    use crate::providers::common::http::MockHttpClient;
    use crate::security::MemorySecretStore;
    use crate::settings::AppSettings;
    use chrono::TimeZone;
    use std::collections::BTreeMap;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap()
    }

    /// Builds a fixture OpenCode v2 database the way OpenCode writes it.
    fn make_v2_db(path: &Path, rows: &[(&str, &str, i64, &str, &str)]) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT, fork_session_id TEXT, directory TEXT, title TEXT, model TEXT, time_created INTEGER);
             CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_v2(id, directory, title, model, time_created) VALUES ('ses_1','/home/dev/proj-alpha','Alpha','{}', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_v2(id, directory, title, model, time_created) VALUES ('ses_2','/home/dev/proj-beta','Beta','{}', 1000)",
            [],
        )
        .unwrap();
        for (id, session, ts, provider_dir, data) in rows {
            let _ = provider_dir;
            conn.execute(
                "INSERT INTO session_message(id, session_id, type, seq, time_created, data) VALUES (?1, ?2, 'assistant', 1, ?3, ?4)",
                rusqlite::params![id, session, ts, data],
            )
            .unwrap();
        }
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
    fn parses_nested_v2_message() {
        let data: Value = serde_json::from_str(
            r#"{"role":"assistant","model":{"id":"deepseek-v4.1-flash","providerID":"opencode-go","variant":"high"},"tokens":{"input":652,"output":152,"reasoning":138,"cache":{"read":284288,"write":0}},"cost":0,"time":{"created":1794308896757,"completed":1794308901601}}"#,
        )
        .unwrap();
        let m = parse_message_data(&data, "msg_1", "ses_1", None).unwrap();
        assert_eq!(m.model_id, "deepseek-v4.1-flash");
        assert_eq!(m.provider_id, "opencode-go");
        assert_eq!(m.variant.as_deref(), Some("high"));
        // OpenCode's counts are additive: input excludes cache reads, and
        // reasoning is folded into output while still being reported separately.
        assert_eq!(m.tokens.input, 652);
        assert_eq!(m.tokens.cache_read, 284288);
        assert_eq!(m.tokens.output, 290);
        assert_eq!(m.tokens.reasoning, 138);
        assert_eq!(m.reported_cost_usd, None);
        assert!(m.timestamp.starts_with("2026-11-10"));
    }

    #[test]
    fn parses_flat_v1_message_and_reported_cost() {
        let data: Value = serde_json::from_str(
            r#"{"role":"assistant","modelID":"claude-opus-4-5","providerID":"anthropic","tokens":{"input":1000,"output":200,"cache":{"read":400,"write":50}},"cost":0.0123,"time":{"created":1794308896757}}"#,
        )
        .unwrap();
        let m = parse_message_data(&data, "msg_2", "ses_1", None).unwrap();
        assert_eq!(m.model_id, "claude-opus-4-5");
        assert_eq!(m.provider_id, "anthropic");
        assert_eq!(m.tokens.input, 1000);
        assert_eq!(m.tokens.cache_write, 50);
        assert_eq!(m.reported_cost_usd, Some(0.0123));
    }

    #[test]
    fn user_messages_and_empty_usage_are_ignored() {
        let user: Value = serde_json::from_str(r#"{"role":"user","modelID":"x","tokens":{"input":10}}"#).unwrap();
        assert!(parse_message_data(&user, "m", "s", None).is_none());
        let empty: Value = serde_json::from_str(r#"{"role":"assistant","modelID":"x","tokens":{"input":0,"output":0}}"#).unwrap();
        assert!(parse_message_data(&empty, "m", "s", None).is_none());
        let no_model: Value = serde_json::from_str(r#"{"role":"assistant","tokens":{"input":10,"output":1}}"#).unwrap();
        assert!(parse_message_data(&no_model, "m", "s", None).is_none(), "we never guess a model");
    }

    #[test]
    fn provider_ids_normalise_but_unknown_ones_are_preserved() {
        assert_eq!(normalize_provider_id("Anthropic"), "anthropic");
        assert_eq!(normalize_provider_id("OpenRouter"), "openrouter");
        assert_eq!(normalize_provider_id("gemini"), "google");
        assert_eq!(normalize_provider_id("claude-agent"), "anthropic");
        assert_eq!(normalize_provider_id("some-new-provider"), "some-new-provider");
        assert_eq!(normalize_provider_id(""), "unknown");
    }

    /// Fixture for the real v2 layout, including the `time_updated` column.
    fn make_v2_db_with_updated(path: &Path, rows: &[(&str, &str, i64, i64, &str)]) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT, fork_session_id TEXT, directory TEXT, title TEXT, model TEXT, time_created INTEGER);
             CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_v2(id, directory, title, model, time_created) VALUES ('ses_1','/home/dev/proj-alpha','Alpha','{}', 1000)",
            [],
        )
        .unwrap();
        for (id, session, created, updated, data) in rows {
            conn.execute(
                "INSERT INTO session_message(id, session_id, type, seq, time_created, time_updated, data) VALUES (?1, ?2, 'assistant', 1, ?3, ?4, ?5)",
                rusqlite::params![id, session, created, updated, data],
            )
            .unwrap();
        }
    }

    #[test]
    fn real_v2_message_without_role_in_data_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let data = r#"{"time":{"created":1798351141540,"firstToken":1,"streamed":1,"completed":1798351162636},"agent":"build","model":{"id":"big-pickle","providerID":"opencode","variant":"high"},"content":[],"finish":"stop","cost":0,"tokens":{"input":4962,"output":187,"reasoning":22,"cache":{"read":8704,"write":0}}}"#;
        make_v2_db_with_updated(
            &oc_dir.join("opencode.db"),
            &[("msg_real", "ses_1", 1_798_351_141_540, 1_798_351_162_636, data)],
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        assert_eq!(out.usage[0].model_id, "big-pickle");
        assert_eq!(out.usage[0].provider_id.as_str(), "opencode");
        assert_eq!(out.usage[0].tokens.input, 4962);
        assert_eq!(out.usage[0].tokens.output, 209);
        assert_eq!(out.usage[0].tokens.reasoning, 22);
        assert_eq!(out.usage[0].tokens.cache_read, 8704);
    }

    #[test]
    fn claude_agent_requests_are_skipped_only_while_claude_is_enabled() {
        let data = r#"{"model":{"id":"claude-sonnet-4-5","providerID":"claude-agent"},"tokens":{"input":100,"output":10}}"#;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        make_v2_db(
            &oc_dir.join("opencode.db"),
            &[("msg_ca", "ses_1", 1_794_308_896_757, "", data)],
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let enabled = AppSettings::default();
        let out = OpenCodeAdapter.collect(&ctx(&env, &enabled, &http, &secrets, &cursors));
        assert!(out.usage.is_empty(), "claude-agent requests are owned by the Claude collector");
        let msg = out.message.unwrap_or_default();
        assert!(msg.contains("; 1 handled by the Claude Code integration"), "message was: {msg}");

        let mut disabled = AppSettings::default();
        disabled.disabled_providers = vec![ProviderId::CLAUDE.to_string()];
        let out = OpenCodeAdapter.collect(&ctx(&env, &disabled, &http, &secrets, &cursors));
        assert_eq!(out.usage.len(), 1);
        assert_eq!(out.usage[0].provider_id.as_str(), "anthropic");
        assert_eq!(out.usage[0].model_id, "claude-sonnet-4-5");
    }

    #[test]
    fn free_limit_is_shown_only_while_it_is_in_force() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let db_path = oc_dir.join("opencode.db");
        let hit = now().timestamp_millis() - 45 * 60_000;
        let refused = r#"{"model":{"id":"big-pickle","providerID":"opencode"},"error":{"type":"provider.free-limit","status":429,"retryAfterMs":4213000}}"#;
        let ok = r#"{"model":{"id":"big-pickle","providerID":"opencode"},"tokens":{"input":10,"output":5}}"#;
        // The second refusal reports a reset time that differs by a second.
        make_v2_db(
            &db_path,
            &[
                ("m0", "ses_1", hit - 1000, "", ok),
                ("m1", "ses_1", hit, "", refused),
                ("m1b", "ses_1", hit + 500, "", &refused.replace("4213000", "4214000")),
            ],
        );

        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert_eq!(out.usage.len(), 1, "a refused request is not usage");
        assert_eq!(out.quotas.len(), 1);
        let q = &out.quotas[0];
        assert_eq!(q.source, QuotaSource::ProviderReported);
        assert_eq!(q.remaining_percent, Some(0.0));
        assert_eq!(q.resets_at, from_unix_millis(hit + 4_213_000));
        // 45 minutes old, but still in force: not a stale reading.
        let evaluated = crate::quota::evaluate_record(q.clone(), now(), 1800);
        assert_eq!(evaluated.record.availability, Availability::Available);

        // Once the reset time has passed there is no figure to show.
        let later = now() + chrono::Duration::hours(1);
        let q = free_limit_quota(latest_free_limit(&db_path, later).as_ref(), later);
        assert_eq!(q.source, QuotaSource::Unavailable);
        assert_eq!(q.used_percent, None);
        assert!(q.detail.unwrap().contains("Last reached on"));

        // A free request that succeeds after the refusal lifts it early.
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .execute(
                "INSERT INTO session_message(id, session_id, type, seq, time_created, data) VALUES ('m2', 'ses_1', 'assistant', 1, ?1, ?2)",
                rusqlite::params![hit + 1000, ok],
            )
            .unwrap();
        let lifted = latest_free_limit(&db_path, now()).unwrap();
        assert_eq!(lifted.active_until_ms, None);
        assert_eq!(free_limit_quota(Some(&lifted), now()).source, QuotaSource::Unavailable);
    }

    #[test]
    fn shared_cursor_keeps_a_message_created_old_but_updated_new() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let db_path = oc_dir.join("opencode.db");
        let data1 = r#"{"model":{"id":"gpt-5","providerID":"openai"},"tokens":{"input":10,"output":1}}"#;
        let data2 = r#"{"model":{"id":"gpt-5-mini","providerID":"openai"},"tokens":{"input":20,"output":2}}"#;
        let first_updated = 1_800_000_000_000_i64;
        make_v2_db_with_updated(
            &db_path,
            &[("msg_1", "ses_1", first_updated, first_updated, data1)],
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let empty_cursors = BTreeMap::new();
        let first = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &empty_cursors));
        assert_eq!(first.usage.len(), 1);
        let cursor = first.cursors.iter().find(|c| c.path == cursor_key_for(&db_path)).cloned().expect("database cursor");
        assert_eq!(cursor.offset, first_updated as u64);
        let cursors: BTreeMap<String, FileCursor> = first.cursors.iter().map(|c| (c.path.clone(), c.clone())).collect();

        // The second row was created long before the first one was processed,
        // but only finished (time_updated) after it.
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute(
                "INSERT INTO session_message(id, session_id, type, seq, time_created, time_updated, data) VALUES (?1, ?2, 'assistant', 1, ?3, ?4, ?5)",
                rusqlite::params!["msg_2", "ses_1", first_updated - 600_000_000_i64, first_updated + 100_000_i64, data2],
            )
            .unwrap();
        }
        let second = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(second.usage.iter().any(|u| u.model_id == "gpt-5-mini"), "message updated after the cursor must not be lost");
        let advanced = second.cursors.iter().find(|c| c.path == cursor_key_for(&db_path)).unwrap();
        assert_eq!(advanced.offset, (first_updated + 100_000_i64) as u64);
    }

    #[test]
    fn cursor_never_moves_backwards_when_nothing_new() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let db_path = oc_dir.join("opencode.db");
        let row_updated = 1_800_000_000_000_i64;
        let data = r#"{"model":{"id":"gpt-5","providerID":"openai"},"tokens":{"input":10,"output":1}}"#;
        make_v2_db_with_updated(&db_path, &[("msg_1", "ses_1", row_updated, row_updated, data)]);
        let stored = row_updated + 10 * 60 * 1000;
        let mut cursors = BTreeMap::new();
        let key = cursor_key_for(&db_path);
        cursors.insert(
            key.clone(),
            FileCursor { path: key.clone(), offset: stored as u64, size: 0, mtime_ms: None },
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        let cursor = out.cursors.iter().find(|c| c.path == key).unwrap();
        assert_eq!(cursor.offset, stored as u64);
    }

    #[test]
    fn tracks_multiple_providers_and_models_inside_one_session() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let db_path = oc_dir.join("opencode.db");
        make_v2_db(
            &db_path,
            &[
                ("msg_a", "ses_1", 1_794_308_896_757, "", r#"{"role":"assistant","model":{"id":"claude-opus-4-5","providerID":"anthropic"},"tokens":{"input":1000,"output":100,"cache":{"read":200,"write":10}},"cost":0.01,"time":{"completed":1794308896757}}"#),
                ("msg_b", "ses_1", 1_794_308_900_000, "", r#"{"role":"assistant","model":{"id":"deepseek/deepseek-v3","providerID":"openrouter"},"tokens":{"input":500,"output":50,"cache":{"read":0,"write":0}},"cost":0.002,"time":{"completed":1794308900000}}"#),
                ("msg_c", "ses_1", 1_794_308_910_000, "", r#"{"role":"assistant","model":{"id":"qwen3-coder","providerID":"openrouter"},"tokens":{"input":300,"output":30,"cache":{"read":0,"write":0}},"cost":0.001,"time":{"completed":1794308910000}}"#),
                ("msg_d", "ses_2", 1_794_308_920_000, "", r#"{"role":"assistant","model":{"id":"gpt-5","providerID":"openai"},"tokens":{"input":800,"output":80,"cache":{"read":100,"write":0}},"cost":0.004,"time":{"completed":1794308920000}}"#),
            ],
        );

        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));

        assert!(out.detected);
        assert_eq!(out.usage.len(), 4, "four separate records, one per message");

        // Provider attribution is per message, never "everything is OpenCode".
        let providers: Vec<&str> = out.usage.iter().map(|u| u.provider_id.as_str()).collect();
        assert!(providers.contains(&"anthropic"));
        assert!(providers.contains(&"openrouter"));
        assert!(providers.contains(&"openai"));
        assert!(!providers.iter().all(|p| *p == "opencode"));

        // Same session, three different models, in order — model change preserved.
        let ses1 = out.sessions.iter().find(|s| s.session_id == "ses_1").unwrap();
        assert_eq!(ses1.models, vec!["claude-opus-4-5".to_string(), "deepseek/deepseek-v3".to_string(), "qwen3-coder".to_string()]);

        // Model registry discovered all four models with their own providers.
        let model_keys: Vec<(String, String)> = out
            .models
            .iter()
            .map(|m| (m.provider_id.as_str().to_string(), m.model_id.clone()))
            .collect();
        assert!(model_keys.contains(&("anthropic".into(), "claude-opus-4-5".into())));
        assert!(model_keys.contains(&("openrouter".into(), "deepseek/deepseek-v3".into())));
        assert!(model_keys.contains(&("openrouter".into(), "qwen3-coder".into())));
        assert!(model_keys.contains(&("openai".into(), "gpt-5".into())));

        // Every record keeps OpenCode as the source application.
        assert!(out.usage.iter().all(|u| u.tool_id.as_str() == "opencode"));
        // Request ids are the OpenCode message ids.
        assert!(out.usage.iter().any(|u| u.request_id.as_deref() == Some("msg_b")));
        // Project comes from the session directory.
        assert_eq!(ses1.project.as_deref(), Some("proj-alpha"));
        // Quota is explicitly unavailable rather than invented.
        assert!(out.quotas.iter().all(|q| q.source == QuotaSource::Unavailable));
    }

    #[test]
    fn same_model_on_two_providers_stays_two_entries() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        make_v2_db(
            &oc_dir.join("opencode.db"),
            &[
                ("m1", "ses_1", 1_794_308_896_757, "", r#"{"role":"assistant","model":{"id":"gpt-5","providerID":"openai"},"tokens":{"input":10,"output":1}}"#),
                ("m2", "ses_1", 1_794_308_897_000, "", r#"{"role":"assistant","model":{"id":"gpt-5","providerID":"openrouter"},"tokens":{"input":10,"output":1}}"#),
            ],
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert_eq!(out.models.len(), 2, "gpt-5 via OpenAI and gpt-5 via OpenRouter are different models");
    }

    #[test]
    fn rereading_the_database_yields_identical_dedupe_keys() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        make_v2_db(
            &oc_dir.join("opencode.db"),
            &[("m1", "ses_1", 1_794_308_896_757, "", r#"{"role":"assistant","model":{"id":"gpt-5","providerID":"openai"},"tokens":{"input":10,"output":1}}"#)],
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let a = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        let b = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert_eq!(a.usage.len(), 1);
        assert_eq!(b.usage.len(), 1);
        assert_eq!(a.usage[0].dedupe_key, b.usage[0].dedupe_key);
    }

    #[test]
    fn legacy_json_storage_is_read_when_there_is_no_database() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let msg_dir = home
            .join(".local")
            .join("share")
            .join("opencode")
            .join("storage")
            .join("message")
            .join("ses_legacy");
        std::fs::create_dir_all(&msg_dir).unwrap();
        std::fs::write(
            msg_dir.join("msg_legacy_1.json"),
            r#"{"role":"assistant","modelID":"claude-3-7-sonnet","providerID":"anthropic","tokens":{"input":100,"output":20},"cost":0.001,"time":{"created":1794308896757}}"#,
        )
        .unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        assert_eq!(out.usage[0].model_id, "claude-3-7-sonnet");
        assert_eq!(out.usage[0].provider_id.as_str(), "anthropic");
    }

    #[test]
    fn missing_opencode_reports_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Linux, dir.path().to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(!out.detected);
        assert!(out.usage.is_empty());
    }

    #[test]
    fn corrupt_database_reports_an_error_instead_of_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let oc_dir = home.join(".local").join("share").join("opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        std::fs::write(oc_dir.join("opencode.db"), b"this is not a sqlite file").unwrap();
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap());
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(out.error.is_some() || out.usage.is_empty(), "corrupt data must not panic or fabricate usage");
        assert!(out.usage.is_empty());
    }

    #[test]
    fn opencode_db_env_override_is_honoured() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let custom = home.join("custom.db");
        make_v2_db(
            &custom,
            &[("m1", "ses_1", 1_794_308_896_757, "", r#"{"role":"assistant","model":{"id":"gpt-5-mini","providerID":"openai"},"tokens":{"input":5,"output":5}}"#)],
        );
        let env = PathEnv::for_test(HostOs::Linux, home.to_str().unwrap())
            .with_var("OPENCODE_DATA_DIR", home.to_str().unwrap())
            .with_var("OPENCODE_DB", "custom.db");
        let settings = AppSettings::default();
        let http = MockHttpClient::new();
        let secrets = MemorySecretStore::new();
        let cursors = BTreeMap::new();
        let out = OpenCodeAdapter.collect(&ctx(&env, &settings, &http, &secrets, &cursors));
        assert!(out.detected);
        assert_eq!(out.usage.len(), 1);
        assert_eq!(out.usage[0].model_id, "gpt-5-mini");
    }

    #[test]
    fn cursor_round_trip_helper() {
        let db = AimDatabase::open_in_memory().unwrap();
        store_cursor(&db, Path::new("/tmp/opencode.db"), 123456).unwrap();
        let loaded = crate::db::repo::load_cursors(&db).unwrap();
        assert_eq!(loaded.get("opencode-db:/tmp/opencode.db").unwrap().offset, 123456);
    }
}
