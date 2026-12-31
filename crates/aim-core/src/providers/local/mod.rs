//! Tools that save the token counts of each request on this PC, but no limits.
//!
//! Each tool is a [`LocalTool`]: where its files are and how to read one file.
//! Everything else is the same for all of them and happens here. A tool that
//! saves no real counts is not added, because this app never invents numbers.

use crate::error::Result;
use crate::paths::PathEnv;
use crate::providers::claude::project_label_from_cwd;
use crate::providers::{not_detected, CollectContext, ProviderAdapter};
use crate::types::*;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod antigravity;
mod continue_dev;
mod copilot_cli;
mod gemini;
mod kilo;
mod kimi;
mod pi;
mod qwen;
mod vscode_tasks;
mod zed;

pub const TOOLS: &[&LocalTool] = &[
    &gemini::TOOL,
    &antigravity::TOOL,
    &copilot_cli::TOOL,
    &qwen::TOOL,
    &kimi::TOOL,
    &vscode_tasks::CLINE,
    &vscode_tasks::ROO,
    &kilo::TOOL,
    &pi::TOOL,
    &continue_dev::TOOL,
    &zed::TOOL,
];

const UNKNOWN: &str = "unknown";
/// Conversations are read as a whole when a tool saves them as one JSON text.
const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;

pub struct LocalTool {
    /// Used as the id of the integration and of the tool.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub docs_url: &'static str,
    /// Folders the tool may use. Those that do not exist are skipped.
    pub folders: fn(&PathEnv) -> Vec<PathBuf>,
    /// The files with usage in one of these folders.
    pub files: fn(&Path) -> Vec<PathBuf>,
    /// Every request in one file. It is called again when the file changed. The
    /// time is that of the change seen before: only a database needs it, to skip
    /// older rows.
    pub read: fn(&Path, Option<DateTime<Utc>>) -> Result<Vec<Call>>,
}

/// One request to a model, as the tool saved it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    /// Unique within the tool, and the same each time the file is read.
    pub key: String,
    /// Who served the request, such as "google".
    pub provider_id: String,
    pub model_id: String,
    pub session_id: String,
    pub title: Option<String>,
    /// The folder the tool worked in.
    pub folder: Option<String>,
    /// RFC3339 UTC timestamp.
    pub timestamp: String,
    /// `input` without the cached tokens, `output` with the reasoning tokens.
    pub tokens: TokenCounts,
    /// Only a cost the tool saved itself.
    pub cost_usd: Option<f64>,
}

pub struct LocalAdapter(pub &'static LocalTool);

impl ProviderAdapter for LocalAdapter {
    fn id(&self) -> &'static str {
        self.0.id
    }

    fn display_name(&self) -> &'static str {
        self.0.name
    }

    fn tool_id(&self) -> &'static str {
        self.0.id
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            local_usage_records: true,
            session_history: true,
            model_breakdown: true,
            cost_estimates: true,
            ..Default::default()
        }
    }

    fn description(&self) -> &'static str {
        self.0.description
    }

    fn collect(&self, ctx: &CollectContext<'_>) -> CollectionResult {
        let tool = self.0;
        let folders = tool.found_folders(ctx.env);
        if folders.is_empty() {
            let sources = (tool.folders)(ctx.env).iter().map(|f| f.display().to_string()).collect();
            let message = format!("No data of {} found on this PC.", tool.name);
            return not_detected(tool.id, tool.name, tool.id, sources, &message, self.capabilities());
        }
        let mut result = CollectionResult {
            detected: true,
            sources: folders.iter().map(|f| f.display().to_string()).collect(),
            capabilities: self.capabilities(),
            ..CollectionResult::empty(tool.id, tool.name, tool.id)
        };

        let mut calls: BTreeMap<String, Call> = BTreeMap::new();
        let mut unreadable = 0;
        for file in folders.iter().flat_map(|folder| (tool.files)(folder)) {
            // Before reading, so that a change in between is read next time.
            let Some(state) = file_state(&file) else { continue };
            let previous = ctx.cursor_for(&file);
            if previous.is_some_and(|p| p.size == state.size && p.mtime_ms == state.mtime_ms) {
                continue;
            }
            let since = previous.and_then(|p| p.mtime_ms).and_then(DateTime::from_timestamp_millis);
            match (tool.read)(&file, since) {
                Ok(read) => {
                    for call in read.into_iter().filter(|call| !call.tokens.is_empty()) {
                        // A copied session repeats the requests of the first one.
                        let known = calls.get(&call.key).map_or(0, |known| known.tokens.total());
                        if call.tokens.total() > known {
                            calls.insert(call.key.clone(), call);
                        }
                    }
                    result.cursors.push(state);
                }
                Err(e) => {
                    unreadable += 1;
                    tracing::debug!(error = %e, path = %file.display(), tool = tool.id, "file not read");
                }
            }
        }
        if unreadable > 0 {
            result.message = Some(format!("{unreadable} file(s) could not be read"));
        }

        let mut sessions: BTreeMap<String, UsageSession> = BTreeMap::new();
        let mut models: BTreeMap<(String, String), DiscoveredModel> = BTreeMap::new();
        for call in calls.into_values() {
            add_call(tool, call, &mut result.usage, &mut sessions, &mut models);
        }
        result.sessions = sessions.into_values().collect();
        result.models = models.into_values().collect();
        result
    }
}

impl LocalTool {
    pub fn found_folders(&self, env: &PathEnv) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = Vec::new();
        for folder in (self.folders)(env) {
            if folder.exists() && !found.contains(&folder) {
                found.push(folder);
            }
        }
        found
    }
}

/// Size and time of the last change. A database counts with its "-wal" file,
/// which holds the newest rows.
fn file_state(file: &Path) -> Option<FileCursor> {
    let path = file.display().to_string();
    let mut state = FileCursor { path: path.clone(), offset: 0, size: 0, mtime_ms: None };
    let main = std::fs::metadata(file).ok()?;
    for meta in [Some(main), std::fs::metadata(format!("{path}-wal")).ok()].into_iter().flatten() {
        let changed = meta.modified().ok().map(|at| DateTime::<Utc>::from(at).timestamp_millis());
        state.size += meta.len();
        state.mtime_ms = state.mtime_ms.max(changed);
    }
    Some(state)
}

/// A token count. Some tools write it as a decimal number.
fn count(value: &Value, field: &str) -> i64 {
    let value = value.get(field);
    value.and_then(Value::as_i64).or_else(|| Some(value?.as_f64()? as i64)).unwrap_or(0).max(0)
}

fn text<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

/// The company behind a model, for tools that do not save who served a request.
fn maker(model: &str) -> &'static str {
    const MAKERS: &[(&str, &str)] = &[
        ("claude", "anthropic"),
        ("gpt", "openai"),
        ("codex", "openai"),
        ("o1", "openai"),
        ("o3", "openai"),
        ("o4", "openai"),
        ("gemini", "google"),
        ("gemma", "google"),
        ("grok", "xai"),
        ("deepseek", "deepseek"),
        ("qwen", "alibaba"),
        // The names Qwen Code gives the models of a Qwen account.
        ("coder-model", "alibaba"),
        ("vision-model", "alibaba"),
        ("kimi", "moonshot"),
        ("glm", "zai"),
        ("minimax", "minimax"),
        ("mistral", "mistral"),
        ("codestral", "mistral"),
        ("devstral", "mistral"),
    ];
    let model = model.to_ascii_lowercase();
    // "anthropic/claude-sonnet-4.5" and "us.anthropic.claude-sonnet-4-5"
    let starts = |start: &str| model.split(['/', '.']).any(|part| part.starts_with(start));
    MAKERS.iter().find(|(start, _)| starts(start)).map_or(UNKNOWN, |(_, maker)| *maker)
}

fn add_call(
    tool: &LocalTool,
    call: Call,
    usage: &mut Vec<UsageRecord>,
    sessions: &mut BTreeMap<String, UsageSession>,
    models: &mut BTreeMap<(String, String), DiscoveredModel>,
) {
    let provider = ProviderId::new(call.provider_id.as_str());
    let project = call.folder.as_deref().map(project_label_from_cwd);
    let model_name = crate::models::friendly_display_name(&call.provider_id, &call.model_id);
    let at = Some(call.timestamp.clone());

    let session = sessions.entry(call.session_id.clone()).or_insert_with(|| UsageSession {
        session_id: call.session_id.clone(),
        tool_id: ToolId::new(tool.id),
        provider_id: provider.clone(),
        project: None,
        title: None,
        started_at: at.clone(),
        last_activity_at: at.clone(),
        models: Vec::new(),
    });
    session.project = session.project.take().or(project.clone());
    session.title = session.title.take().or(call.title);
    session.started_at = session.started_at.take().min(at.clone());
    session.last_activity_at = session.last_activity_at.take().max(at.clone());
    if !session.models.contains(&call.model_id) {
        session.models.push(call.model_id.clone());
    }

    let model = models.entry((call.provider_id, call.model_id.clone())).or_insert_with(|| DiscoveredModel {
        provider_id: provider.clone(),
        model_id: call.model_id.clone(),
        display_name: model_name.clone(),
        first_seen_at: at.clone(),
        last_seen_at: at.clone(),
    });
    model.first_seen_at = model.first_seen_at.take().min(at.clone());
    model.last_seen_at = model.last_seen_at.take().max(at);

    usage.push(UsageRecord {
        dedupe_key: format!("{}:{}", tool.id, call.key),
        tool_id: ToolId::new(tool.id),
        via_tool_id: None,
        provider_id: provider,
        model_id: call.model_id,
        model_display_name: model_name,
        session_id: Some(call.session_id),
        request_id: Some(call.key),
        project,
        timestamp: call.timestamp,
        tokens: call.tokens,
        reported_cost_usd: call.cost_usd,
        estimated_cost_usd: None, // filled by the cost engine
        cost_source: QuotaSource::Unavailable,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;
    use crate::providers::common::http::MockHttpClient;
    use crate::security::MemorySecretStore;
    use crate::settings::AppSettings;

    /// Lines of "key model output time".
    fn read_test_file(file: &Path, _: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
        let text = std::fs::read_to_string(file).map_err(|e| crate::error::AimError::io(file, e))?;
        let call = |line: &str| {
            let part: Vec<&str> = line.split(' ').collect();
            Call {
                key: part[0].into(),
                provider_id: "google".into(),
                model_id: part[1].into(),
                session_id: "s".into(),
                folder: Some("C:\\code\\shop".into()),
                timestamp: format!("2026-12-28T{}:00Z", part[3]),
                tokens: TokenCounts { output: part[2].parse().unwrap(), ..Default::default() },
                ..Default::default()
            }
        };
        Ok(text.lines().map(call).collect())
    }

    static TEST_TOOL: LocalTool = LocalTool {
        id: "test-tool",
        name: "Test Tool",
        description: "",
        docs_url: "",
        folders: |env| vec![env.home.join("tool"), env.home.join("tool"), env.home.join("missing")],
        files: |folder| vec![folder.join("a.txt"), folder.join("b.txt")],
        read: read_test_file,
    };

    fn collect(home: &Path, known: &[FileCursor]) -> CollectionResult {
        let env = PathEnv::for_test(HostOs::Windows, home.to_str().unwrap());
        LocalAdapter(&TEST_TOOL).collect(&CollectContext {
            env: &env,
            settings: &AppSettings::default(),
            config: Default::default(),
            http: &MockHttpClient::new(),
            secrets: &MemorySecretStore::new(),
            now: Utc::now(),
            cursors: &known.iter().map(|c| (c.path.clone(), c.clone())).collect(),
        })
    }

    #[test]
    fn counts_and_makers() {
        let value = serde_json::json!({"a": 5, "b": 7.0, "c": -3, "d": "x"});
        assert_eq!(["a", "b", "c", "d", "e"].map(|field| count(&value, field)), [5, 7, 0, 0, 0]);
        assert_eq!(maker("anthropic/claude-sonnet-4.5"), "anthropic");
        assert_eq!(maker("us.anthropic.claude-sonnet-4-5-v1:0"), "anthropic");
        assert_eq!(maker("gpt-5.5"), "openai");
        assert_eq!(maker("my-own-model"), "unknown");
    }

    #[test]
    fn a_tool_that_is_not_installed_is_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        let result = collect(dir.path(), &[]);
        assert!(!result.detected);
        assert_eq!(result.state, Some(IntegrationState::NotDetected));
    }

    #[test]
    fn requests_become_usage_sessions_and_models() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("tool");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "1 gemini-2.5-pro 10 12:00\n2 gemini-2.5-flash 0 12:30").unwrap();
        std::fs::write(folder.join("b.txt"), "1 gemini-2.5-pro 7 12:00\n3 gemini-2.5-flash 5 11:00").unwrap();
        let first = collect(dir.path(), &[]);
        let mut used: Vec<_> = first.usage.iter().map(|u| (u.dedupe_key.as_str(), u.tokens.output)).collect();
        used.sort();
        assert_eq!(used, [("test-tool:1", 10), ("test-tool:3", 5)], "no repeated and no empty requests");
        assert_eq!(first.usage[0].project.as_deref(), Some("shop"));
        assert_eq!(first.models.len(), 2);
        let session = &first.sessions[0];
        assert_eq!(session.started_at.as_deref(), Some("2026-12-28T11:00:00Z"));
        assert_eq!(session.last_activity_at.as_deref(), Some("2026-12-28T12:00:00Z"));

        // Only a changed file is read again.
        std::fs::write(folder.join("b.txt"), "4 gemini-2.5-pro 1 13:00\n").unwrap();
        let second = collect(dir.path(), &first.cursors);
        assert_eq!(second.usage.len(), 1);
        assert_eq!(second.usage[0].request_id.as_deref(), Some("4"));
    }
}
