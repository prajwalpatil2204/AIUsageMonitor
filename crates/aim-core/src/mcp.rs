//! MCP server: lets AI tools on this PC ask how much of their limits is left.
//!
//! The AI tool starts the app with `--mcp` and talks to it over the standard
//! input and output, one JSON-RPC message per line. The server only reads the
//! app's own database. It changes nothing and has no network access.
//!
//! There are two generations of clients. Until version 2025-11-25 they open with
//! `initialize`; since 2026-07-28 every request names its version in `_meta`.

use crate::db::repo::queries::{self, UsageFilter, UsageTotals};
use crate::db::Database;
use crate::error::Result;
use crate::quota::{add_forecasts, build_overview, most_room, EvaluatedQuota, Forecast};
use crate::settings::AppSettings;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const MODERN: &str = "2026-07-28";
/// Newest first: the first one is the answer to a version we do not know.
const LEGACY: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_KEY: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

const INSTRUCTIONS: &str = "TokenPulse knows how much of the user's AI subscription limits is left on this PC, and \
how many tokens their AI tools used. Percentages come from the providers; a limit without one is unknown, not empty. \
Run-out times are estimates.";

const DEFAULT_DAYS: i64 = 7;
const MAX_DAYS: i64 = 365;
/// Rows of one answer: it goes into the context of an AI model.
const MAX_ROWS: usize = 20;

/// Why a request itself was wrong.
struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}

fn failure(code: i64, message: impl Into<String>) -> Failure {
    Failure { code, message: message.into(), data: None }
}

/// Answers requests until the client closes the input. `open` is called for each
/// question, so a database that is created or moved later is found.
pub fn serve(input: impl BufRead, mut output: impl Write, open: impl Fn() -> Result<Database>) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = answer(&line, &open) {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// The response to one message, or nothing if it does not expect one.
fn answer(line: &str, open: &dyn Fn() -> Result<Database>) -> Option<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(respond(None, Err(failure(PARSE_ERROR, "Not valid JSON"))));
    };
    let id = message.get("id").filter(|id| id.is_string() || id.is_number());
    match (id, message.get("method").and_then(Value::as_str)) {
        (Some(id), Some(method)) => {
            let params = message.get("params").unwrap_or(&Value::Null);
            Some(respond(Some(id), handle(method, params, open)))
        }
        // A notification.
        (None, Some(_)) if message.get("id").is_none() => None,
        _ => Some(respond(id, Err(failure(INVALID_REQUEST, "Not a request")))),
    }
}

fn respond(id: Option<&Value>, result: std::result::Result<Value, Failure>) -> Value {
    let mut response = match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "result": result }),
        Err(f) => {
            let mut error = json!({ "code": f.code, "message": f.message });
            if let Some(data) = f.data {
                error["data"] = data;
            }
            json!({ "jsonrpc": "2.0", "error": error })
        }
    };
    if let Some(id) = id {
        response["id"] = id.clone();
    }
    response
}

fn handle(method: &str, params: &Value, open: &dyn Fn() -> Result<Database>) -> std::result::Result<Value, Failure> {
    let modern = is_modern(params)?;
    let mut result = match method {
        "initialize" if !modern => {
            let wanted = params["protocolVersion"].as_str().unwrap_or_default();
            let version = LEGACY.into_iter().find(|known| *known == wanted).unwrap_or(LEGACY[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS,
            })
        }
        "server/discover" if modern => json!({
            "supportedVersions": [MODERN],
            "capabilities": { "tools": {} },
            "instructions": INSTRUCTIONS,
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => call(params, open)?,
        _ => return Err(failure(METHOD_NOT_FOUND, format!("Unknown method: {method}"))),
    };
    if modern {
        result["resultType"] = "complete".into();
        result["_meta"] = json!({ SERVER_KEY: server_info() });
        if method != "tools/call" {
            // The tools only change with an update of the app.
            result["ttlMs"] = 3_600_000.into();
            result["cacheScope"] = "public".into();
        }
    }
    Ok(result)
}

/// Whether the request is of the newer generation, which says so in every request.
fn is_modern(params: &Value) -> std::result::Result<bool, Failure> {
    let meta = &params["_meta"];
    let version = &meta[VERSION_KEY];
    if version.is_null() {
        return Ok(false);
    }
    if version != MODERN {
        let data = Some(json!({ "supported": [MODERN], "requested": version }));
        return Err(Failure { data, ..failure(UNSUPPORTED_VERSION, "Unsupported protocol version") });
    }
    if !meta[CAPABILITIES_KEY].is_object() {
        return Err(failure(INVALID_PARAMS, format!("Missing in _meta: {CAPABILITIES_KEY}")));
    }
    Ok(true)
}

fn server_info() -> Value {
    json!({ "name": "tokenpulse", "title": crate::APP_NAME, "version": crate::APP_VERSION })
}

fn tools() -> Value {
    let annotations = json!({ "readOnlyHint": true, "idempotentHint": true, "openWorldHint": false });
    json!([
        {
            "name": "get_limits",
            "title": "AI subscription limits",
            "description": "How much of each AI subscription limit is used and left, when it resets, whether it \
probably runs out before that, and which provider has the most room now. Use it before long tasks.",
            "inputSchema": { "type": "object", "additionalProperties": false },
            "annotations": annotations,
        },
        {
            "name": "get_usage",
            "title": "AI token usage",
            "description": "Tokens and requests of the user's AI tools in the last days, added up by provider, model \
or project folder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_DAYS,
                        "default": DEFAULT_DAYS,
                        "description": "How many days to look back",
                    },
                    "group_by": { "type": "string", "enum": ["provider", "model", "project"], "default": "model" },
                },
                "additionalProperties": false,
            },
            "annotations": annotations,
        },
    ])
}

fn call(params: &Value, open: &dyn Fn() -> Result<Database>) -> std::result::Result<Value, Failure> {
    let arguments = &params["arguments"];
    let answer = match params["name"].as_str().unwrap_or_default() {
        "get_limits" => ask(open, |db| limits(db, Utc::now())),
        "get_usage" => usage_arguments(arguments).and_then(|(days, group)| ask(open, |db| usage(db, days, group))),
        unknown => return Err(failure(INVALID_PARAMS, format!("Unknown tool: {unknown}"))),
    };
    Ok(match answer {
        Ok(data) => json!({
            "content": [{ "type": "text", "text": data.to_string() }],
            "structuredContent": data,
            "isError": false,
        }),
        // The model reads this and can try again or tell the user.
        Err(message) => json!({ "content": [{ "type": "text", "text": message }], "isError": true }),
    })
}

fn ask(
    open: &dyn Fn() -> Result<Database>,
    question: impl Fn(&Database) -> Result<Value>,
) -> std::result::Result<Value, String> {
    let db = open().map_err(|e| format!("TokenPulse has no data yet. Start the app once. ({e})"))?;
    question(&db).map_err(|e| format!("The data could not be read: {e}"))
}

fn limits(db: &Database, now: DateTime<Utc>) -> Result<Value> {
    let settings = AppSettings::load(db);
    let mut overview = build_overview(queries::latest_quotas(db)?, now, settings.stale_after_secs);
    overview.providers.retain(|p| settings.provider_enabled(&p.provider_id));
    add_forecasts(db, overview.providers.iter_mut().flat_map(|p| &mut p.quotas), now)?;
    let best = most_room(overview.providers.iter());
    let providers: Vec<Value> = overview
        .providers
        .iter()
        .map(|p| {
            json!({
                "provider": p.provider_name,
                "plan": p.plan,
                "limits": p.quotas.iter().map(limit).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({
        "providers": providers,
        "most_room_now": best.map(|(name, left)| json!({ "provider": name, "left_percent": left })),
        "last_checked": queries::last_collection_at(db)?,
    }))
}

fn limit(q: &EvaluatedQuota) -> Value {
    let r = &q.record;
    // After a reset the old percentage is wrong and there is no new one yet.
    let known = q.record.clamped_used().filter(|_| r.availability != crate::types::Availability::Reset);
    let runs_out = match &q.forecast {
        Some(Forecast::RunsOut { at }) => Some(at),
        _ => None,
    };
    json!({
        "limit": r.label,
        "model": r.model_id,
        "used_percent": known,
        "left_percent": known.map(|used| 100.0 - used),
        "status": r.availability,
        "resets_at": r.resets_at,
        "resets_in": q.reset_countdown,
        "estimated_run_out_before_reset": runs_out,
        "reading_age_minutes": q.observation_age_secs.or(q.collection_age_secs).map(|secs| secs / 60),
    })
}

fn usage_arguments(arguments: &Value) -> std::result::Result<(i64, &str), String> {
    let days = match &arguments["days"] {
        Value::Null => Some(DEFAULT_DAYS),
        days => days.as_i64().filter(|days| (1..=MAX_DAYS).contains(days)),
    };
    let group = match &arguments["group_by"] {
        Value::Null => Some("model"),
        group => group.as_str().filter(|group| ["provider", "model", "project"].contains(group)),
    };
    Ok((
        days.ok_or_else(|| format!("days must be a whole number from 1 to {MAX_DAYS}"))?,
        group.ok_or("group_by must be provider, model or project")?,
    ))
}

fn usage(db: &Database, days: i64, group: &str) -> Result<Value> {
    let filter: UsageFilter = queries::filter_last_days(days);
    let total = queries::usage_totals(db, &filter)?;
    let row = |name: &str, requests: i64, tokens: i64| json!({ group: name, "requests": requests, "tokens": tokens });
    let rows: Vec<Value> = match group {
        "provider" => queries::usage_by_provider(db, &filter)?
            .iter()
            .map(|p| row(&p.display_name, p.requests, p.total_tokens))
            .collect(),
        "project" => queries::usage_by_project(db, &filter)?
            .iter()
            .map(|p| row(p.project.as_deref().unwrap_or("unknown"), p.totals.requests, p.totals.total_tokens))
            .collect(),
        _ => queries::usage_by_model(db, &filter)?
            .iter()
            .map(|m| row(&m.display_name, m.requests, m.total_tokens))
            .collect(),
    };
    Ok(json!({
        "days": days,
        "total": totals(&total),
        "rows": rows.iter().take(MAX_ROWS).collect::<Vec<_>>(),
        "rows_left_out": rows.len().saturating_sub(MAX_ROWS),
    }))
}

fn totals(t: &UsageTotals) -> Value {
    json!({
        "requests": t.requests,
        "tokens": t.total_tokens,
        "input_tokens": t.input_tokens,
        "output_tokens": t.output_tokens,
        "cache_read_tokens": t.cache_read_tokens,
        "cache_write_tokens": t.cache_write_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo;
    use crate::types::*;

    /// What the server writes for these lines.
    fn talk(lines: &[Value]) -> Vec<Value> {
        let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output, database).unwrap();
        String::from_utf8(output).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    fn database() -> Result<Database> {
        let db = Database::open_in_memory()?;
        repo::ensure_provider(&db, "anthropic", "Anthropic", "subscription")?;
        repo::insert_usage_record_counted(
            &db,
            &UsageRecord {
                dedupe_key: "k1".into(),
                tool_id: ToolId::new("claude-code"),
                provider_id: ProviderId::new("anthropic"),
                model_id: "claude-opus-4-5".into(),
                model_display_name: "Claude Opus 4.5".into(),
                session_id: None,
                request_id: None,
                project: Some("demo".into()),
                timestamp: crate::util_time::now_utc(),
                tokens: TokenCounts { input: 100, output: 20, ..Default::default() },
                reported_cost_usd: None,
                estimated_cost_usd: None,
                via_tool_id: None,
                cost_source: QuotaSource::ApiEquivalentCost,
            },
        )?;
        Ok(db)
    }

    fn modern(id: i64, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({ VERSION_KEY: MODERN, CAPABILITIES_KEY: {} });
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    #[test]
    fn older_clients_open_with_a_handshake() {
        let open = |version: &str| json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": version, "capabilities": {} } });
        let answers = talk(&[
            open("2025-06-18"),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/list" }),
            open("1999-01-01"),
        ]);
        assert_eq!(answers.len(), 3, "a notification gets no answer");
        assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(answers[0]["result"]["serverInfo"]["name"], "tokenpulse");
        assert_eq!(answers[1]["id"], "a");
        assert_eq!(answers[1]["result"]["tools"][0]["name"], "get_limits");
        assert!(answers[1]["result"].get("resultType").is_none());
        assert_eq!(answers[2]["result"]["protocolVersion"], LEGACY[0]);
    }

    #[test]
    fn newer_clients_name_their_version_in_every_request() {
        let mut unknown = modern(3, "tools/list", json!({}));
        unknown["params"]["_meta"][VERSION_KEY] = "2099-01-01".into();
        let mut incomplete = modern(4, "tools/list", json!({}));
        incomplete["params"]["_meta"] = json!({ VERSION_KEY: MODERN });
        let answers = talk(&[
            modern(1, "server/discover", json!({})),
            modern(2, "tools/list", json!({})),
            unknown,
            incomplete,
            modern(5, "initialize", json!({})),
        ]);
        assert_eq!(answers[0]["result"]["supportedVersions"], json!([MODERN]));
        assert_eq!(answers[0]["result"]["_meta"][SERVER_KEY]["name"], "tokenpulse");
        assert_eq!(answers[1]["result"]["resultType"], "complete");
        assert_eq!(answers[2]["error"]["code"], UNSUPPORTED_VERSION);
        assert_eq!(answers[2]["error"]["data"], json!({ "supported": [MODERN], "requested": "2099-01-01" }));
        assert_eq!(answers[3]["error"]["code"], INVALID_PARAMS);
        assert_eq!(answers[4]["error"]["code"], METHOD_NOT_FOUND);
    }

    #[test]
    fn usage_is_added_up_by_the_wanted_group() {
        let answers = talk(&[
            modern(1, "tools/call", json!({ "name": "get_usage", "arguments": { "group_by": "project", "days": 1 } })),
            modern(2, "tools/call", json!({ "name": "get_usage" })),
            modern(3, "tools/call", json!({ "name": "get_usage", "arguments": { "days": 0 } })),
            modern(4, "tools/call", json!({ "name": "delete_everything" })),
        ]);
        let data = &answers[0]["result"]["structuredContent"];
        assert_eq!(data["rows"], json!([{ "project": "demo", "requests": 1, "tokens": 120 }]));
        assert_eq!(data["total"]["tokens"], 120);
        assert_eq!(answers[0]["result"]["content"][0]["text"], data.to_string());
        assert_eq!(answers[1]["result"]["structuredContent"]["days"], DEFAULT_DAYS);
        assert_eq!(answers[2]["result"]["isError"], true);
        assert_eq!(answers[3]["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn a_limit_never_shows_the_percentage_from_before_a_reset() {
        let db = database().unwrap();
        let now = Utc::now();
        let record = |label: &str, resets: chrono::Duration| QuotaRecord {
            provider_id: ProviderId::new("anthropic"),
            provider_name: "Claude Code".into(),
            account_id: None,
            plan: None,
            tool_id: None,
            model_id: None,
            label: label.into(),
            window_type: WindowType::FiveHour,
            window_minutes: Some(300),
            used_percent: Some(40.0),
            remaining_percent: Some(60.0),
            resets_at: Some((now + resets).to_rfc3339()),
            collected_at: now.to_rfc3339(),
            observed_at: Some(now.to_rfc3339()),
            source: QuotaSource::ProviderReported,
            availability: Availability::Available,
            freshness: DataFreshness::Fresh,
            detail: None,
        };
        let read = |record: QuotaRecord| limit(&crate::quota::evaluate_record(record, now, 1800));
        let current = read(record("5-hour limit", chrono::Duration::hours(2)));
        assert_eq!((&current["used_percent"], &current["left_percent"]), (&json!(40.0), &json!(60.0)));
        let reset = read(record("5-hour limit", chrono::Duration::hours(-1)));
        assert_eq!((&reset["used_percent"], &reset["status"]), (&Value::Null, &json!("reset")));
        assert_eq!(limits(&db, now).unwrap()["providers"], json!([]), "nothing was reported");
    }

    #[test]
    fn broken_messages_and_a_missing_database_are_reported() {
        let mut output = Vec::new();
        serve("{oops\n\n[]\n".as_bytes(), &mut output, database).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("-32700") && text.contains("-32600"), "{text}");

        let missing = || Database::open_read_only(std::path::Path::new("no such folder/tokenpulse.db"));
        let request = modern(1, "tools/call", json!({ "name": "get_limits" })).to_string();
        let answer = answer(&request, &missing).unwrap();
        assert_eq!(answer["result"]["isError"], true);
    }
}