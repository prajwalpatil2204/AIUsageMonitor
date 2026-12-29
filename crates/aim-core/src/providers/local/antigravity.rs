//! Google Antigravity local conversation databases.
//!
//! Antigravity writes one SQLite database per conversation under
//! `~/.gemini/antigravity*/conversations/*.db`. Token counts live in protobuf
//! blobs in `gen_metadata` (one generation per row) and `steps` (linked step
//! metadata, including retries); `trajectory_metadata_blob` holds the workspace
//! folder. The field numbers and their meanings were taken from these two
//! independent open-source readers:
//!
//! * ccusage `rust/adapters/antigravity/src/parser/{proto,sqlite,model}.rs`
//!   (<https://github.com/ccusage/ccusage/tree/main/rust/adapters/antigravity/src/parser>)
//! * tokscale `crates/tokscale-core/src/sessions/antigravity_cli.rs`
//!   (<https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/antigravity_cli.rs>)
//!
//! Fields both readers agree on:
//!
//! * `gen_metadata.#1` is the chat model message:
//!   * `#19` (string) response model id, `#21` (string) display label
//!   * `#4` (message) usage, `#17` (repeated message) retry info
//!   * `#9.#4` (message) generation timestamp
//!   * `#3` (varint) model id, root `#2` (repeated varint) linked step indices
//! * `steps.metadata` (step type 15) has `#8`/`#1` timestamp, `#9` usage,
//!   `#28` retry info, `#24` model info and `#20.#3` generation index.
//! * usage: `#2` input (without cache), `#3` total output, `#4` cache write,
//!   `#5` cache read, `#9` reasoning, `#10` visible output, `#7`/`#11`/`#12`
//!   message, response and provider-assigned message ids.
//! * `trajectory_metadata_blob.#1.#1`: workspace file URI.
//!
//! Where they differ, this reader takes only what is directly evidenced: step
//! rows are read only for `step_type` 15 (the model turn), and the unconfirmed
//! agy 1.1.18 `#9.#10` timestamp layout that tokscale infers is not read at
//! all. The trajectory created-at time is not used to date a request, because
//! it is the conversation start, not the time of the request. Saved model
//! names and placeholder texts are kept verbatim instead of resolving aliases.
//!
//! Malformed rows and blobs are skipped; a database without `gen_metadata` is
//! reported as an error so the caller can show that the file was not read.

use super::{Call, LocalTool};
use crate::db::Database;
use crate::error::{AimError, Result};
use crate::paths::PathEnv;
use crate::types::TokenCounts;
use crate::util_time::from_unix_millis;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Used only when no model text and no model enum were saved anywhere.
const DEFAULT_MODEL: &str = "unknown";
/// Unresolved model labels. These are kept as text, never mapped to aliases.
const PLACEHOLDER_PREFIX: &str = "model_placeholder_m";
const UNRESOLVED_ID_PREFIX: &str = "antigravity-model-";

pub static TOOL: LocalTool = LocalTool {
    id: "antigravity",
    name: "Antigravity",
    description: "Reads the tokens of each request from the conversations Antigravity saves on this PC.",
    docs_url: "https://antigravity.google/docs",
    folders: conversation_folders,
    files: database_files,
    read: read_database,
};

fn conversation_folders(env: &PathEnv) -> Vec<PathBuf> {
    ["antigravity", "antigravity-cli", "antigravity-ide", "antigravity-acp"]
        .into_iter()
        .map(|name| env.home.join(".gemini").join(name).join("conversations"))
        .collect()
}

fn database_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("db"))
        })
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_none_or(|name| !name.eq_ignore_ascii_case("conversation_summaries.db"))
        })
        .collect();
    files.sort();
    files
}

// ---------------------------------------------------------------------------
// Bounds-checked protobuf field walker (no schema or dependency).
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed32,
    Fixed64,
}

#[derive(Clone, Copy)]
struct Field<'a> {
    number: u32,
    value: Value<'a>,
}

struct FieldReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> FieldReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            let payload = u64::from(byte & 0x7f);
            if shift == 63 && payload > 1 {
                return None;
            }
            value |= payload << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
            if shift >= 64 {
                return None;
            }
        }
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(length)?;
        if end > self.data.len() {
            return None;
        }
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Some(bytes)
    }

    fn next_field(&mut self) -> Option<Field<'a>> {
        let tag = self.read_varint()?;
        let number = u32::try_from(tag >> 3).ok()?;
        if number == 0 {
            return None;
        }
        let value = match tag & 7 {
            0 => Value::Varint(self.read_varint()?),
            1 => {
                self.take(8)?;
                Value::Fixed64
            }
            2 => {
                let length = usize::try_from(self.read_varint()?).ok()?;
                Value::Bytes(self.take(length)?)
            }
            5 => {
                self.take(4)?;
                Value::Fixed32
            }
            _ => return None,
        };
        Some(Field { number, value })
    }
}

/// Decodes all fields, returning `None` for a truncated or malformed message.
fn fields(data: &[u8]) -> Option<Vec<Field<'_>>> {
    let mut reader = FieldReader::new(data);
    let mut out = Vec::new();
    while reader.pos < data.len() {
        out.push(reader.next_field()?);
    }
    Some(out)
}

fn bytes_field<'a>(fields: &[Field<'a>], number: u32) -> Option<&'a [u8]> {
    fields.iter().rev().find_map(|field| match field {
        Field { number: field_number, value: Value::Bytes(value) } if *field_number == number => Some(*value),
        _ => None,
    })
}

fn bytes_fields<'a>(fields: &[Field<'a>], number: u32) -> Vec<&'a [u8]> {
    fields
        .iter()
        .filter_map(|field| match field {
            Field { number: field_number, value: Value::Bytes(value) } if *field_number == number => Some(*value),
            _ => None,
        })
        .collect()
}

fn varint_field(fields: &[Field<'_>], number: u32) -> Option<u64> {
    fields.iter().rev().find_map(|field| match field {
        Field { number: field_number, value: Value::Varint(value) } if *field_number == number => Some(*value),
        _ => None,
    })
}

fn text_field(fields: &[Field<'_>], number: u32) -> Option<String> {
    let bytes = bytes_field(fields, number)?;
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.trim().is_empty()).then(|| text.to_string())
}

// ---------------------------------------------------------------------------
// Protobuf readers.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct UsageStats {
    model_id: Option<u64>,
    input: i64,
    total_output: i64,
    cache_write: i64,
    cache_read: i64,
    reasoning: i64,
    visible_output: i64,
    message_id: Option<String>,
    response_id: Option<String>,
    provider_assigned_message_id: Option<String>,
}

impl UsageStats {
    fn is_token_bearing(&self) -> bool {
        self.input > 0
            || self.total_output > 0
            || self.cache_write > 0
            || self.cache_read > 0
            || self.reasoning > 0
            || self.visible_output > 0
    }

    fn same_token_counts(&self, other: &Self) -> bool {
        self.model_id == other.model_id
            && self.input == other.input
            && self.total_output == other.total_output
            && self.cache_write == other.cache_write
            && self.cache_read == other.cache_read
            && self.reasoning == other.reasoning
            && self.visible_output == other.visible_output
    }

    fn identities(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(value) = self.response_id.as_deref().filter(|text| !text.trim().is_empty()) {
            out.push(format!("response:{value}"));
        }
        if let Some(value) = self
            .provider_assigned_message_id
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            out.push(format!("provider:{value}"));
        }
        if let Some(value) = self.message_id.as_deref().filter(|text| !text.trim().is_empty()) {
            out.push(format!("message:{value}"));
        }
        out
    }

    fn is_mirror_of(&self, primary: &Self) -> bool {
        self.same_token_counts(primary)
            && self
                .identities()
                .iter()
                .all(|identity| primary.identities().contains(identity))
    }

    /// Input already excludes cache, so only output needs the reasoning added.
    fn tokens(&self) -> TokenCounts {
        let output = self.total_output.max(self.visible_output.saturating_add(self.reasoning));
        TokenCounts {
            input: self.input,
            output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            reasoning: self.reasoning.min(output),
        }
    }
}

#[derive(Default)]
struct GenMetadata {
    model: Option<String>,
    model_id: Option<u64>,
    usage: Option<UsageStats>,
    retries: Vec<UsageStats>,
    timestamp_ms: Option<i64>,
    step_indices: Vec<i64>,
}

#[derive(Default)]
struct StepMetadata {
    model: Option<String>,
    model_id: Option<u64>,
    usage: Option<UsageStats>,
    retries: Vec<UsageStats>,
    timestamp_ms: Option<i64>,
    gen_idx: Option<i64>,
}

fn count(value: Option<u64>) -> i64 {
    value.map(|number| i64::try_from(number).unwrap_or(i64::MAX)).unwrap_or(0)
}

/// Decodes a protobuf Timestamp (`#1` seconds, `#2` nanos) to epoch millis.
fn timestamp_ms(blob: &[u8]) -> Option<i64> {
    let fields = fields(blob)?;
    let seconds = i64::try_from(varint_field(&fields, 1)?).ok()?;
    if seconds <= 0 {
        return None;
    }
    let nanos = i64::try_from(varint_field(&fields, 2).unwrap_or(0)).ok()?;
    if !(0..=999_999_999).contains(&nanos) {
        return None;
    }
    let milliseconds = seconds.checked_mul(1_000)?.checked_add(nanos / 1_000_000)?;
    (milliseconds > 0).then_some(milliseconds)
}

fn parse_usage(blob: &[u8]) -> Option<UsageStats> {
    let fields = fields(blob)?;
    Some(UsageStats {
        model_id: varint_field(&fields, 1).filter(|value| *value != 0),
        input: count(varint_field(&fields, 2)),
        total_output: count(varint_field(&fields, 3)),
        cache_write: count(varint_field(&fields, 4)),
        cache_read: count(varint_field(&fields, 5)),
        reasoning: count(varint_field(&fields, 9)),
        visible_output: count(varint_field(&fields, 10)),
        message_id: text_field(&fields, 7),
        response_id: text_field(&fields, 11),
        provider_assigned_message_id: text_field(&fields, 12),
    })
}

fn parse_retry_info(blob: &[u8]) -> Option<UsageStats> {
    let fields = fields(blob)?;
    let usage = bytes_field(&fields, 2)?;
    parse_usage(usage)
}

fn drop_primary_mirror(primary: Option<&UsageStats>, retries: &mut Vec<UsageStats>) {
    if let Some(primary) = primary {
        if let Some(position) = retries.iter().position(|retry| retry.is_mirror_of(primary)) {
            retries.remove(position);
        }
    }
}

fn parse_step_indices(root: &[Field<'_>]) -> Vec<i64> {
    let mut out = Vec::new();
    for field in root.iter().filter(|field| field.number == 2) {
        match field.value {
            Value::Varint(value) => {
                if let Ok(index) = i64::try_from(value) {
                    out.push(index);
                }
            }
            Value::Bytes(packed) => {
                let mut reader = FieldReader::new(packed);
                while reader.pos < packed.len() {
                    let Some(value) = reader.read_varint() else { break };
                    let Ok(index) = i64::try_from(value) else { break };
                    out.push(index);
                }
            }
            Value::Fixed32 | Value::Fixed64 => {}
        }
    }
    out
}

fn parse_generator_metadata(blob: &[u8]) -> Option<GenMetadata> {
    let root = fields(blob)?;
    let chat = bytes_field(&root, 1)?;
    let chat_fields = fields(chat)?;
    let usage = bytes_field(&chat_fields, 4).and_then(parse_usage);
    let mut retries: Vec<UsageStats> = bytes_fields(&chat_fields, 17)
        .into_iter()
        .filter_map(parse_retry_info)
        .collect();
    drop_primary_mirror(usage.as_ref(), &mut retries);
    let timestamp = bytes_field(&chat_fields, 9)
        .and_then(|info| fields(info))
        .and_then(|info| {
            let blob = bytes_field(&info, 4)?;
            timestamp_ms(blob)
        });
    let model = text_field(&chat_fields, 19).or_else(|| text_field(&chat_fields, 21));
    let model_id = varint_field(&chat_fields, 3).filter(|value| *value != 0);
    let step_indices = parse_step_indices(&root);
    Some(GenMetadata { model, model_id, usage, retries, timestamp_ms: timestamp, step_indices })
}

fn parse_step_metadata(blob: &[u8]) -> Option<StepMetadata> {
    let root = fields(blob)?;
    let usage = bytes_field(&root, 9).and_then(parse_usage);
    let mut retries: Vec<UsageStats> = bytes_fields(&root, 28)
        .into_iter()
        .filter_map(parse_retry_info)
        .collect();
    drop_primary_mirror(usage.as_ref(), &mut retries);
    let (model, model_id) = bytes_field(&root, 24)
        .and_then(|blob| fields(blob))
        .map(|info| {
            let model = text_field(&info, 12).or_else(|| text_field(&info, 8));
            let model_id = varint_field(&info, 1).filter(|value| *value != 0);
            (model, model_id)
        })
        .unwrap_or((None, None));
    let timestamp = bytes_field(&root, 8)
        .or_else(|| bytes_field(&root, 1))
        .and_then(timestamp_ms);
    let gen_idx = bytes_field(&root, 20)
        .and_then(|blob| fields(blob))
        .and_then(|meta| varint_field(&meta, 3))
        .and_then(|value| i64::try_from(value).ok());
    Some(StepMetadata { model, model_id, usage, retries, timestamp_ms: timestamp, gen_idx })
}

/// Workspace URI saved for the conversation: `#1` message, `#1` string.
fn parse_trajectory_folder(blob: &[u8]) -> Option<String> {
    let root = fields(blob)?;
    let folder = bytes_field(&root, 1)?;
    let folder_fields = fields(folder)?;
    let uri = text_field(&folder_fields, 1)?;
    file_uri_to_path(&uri)
}

fn file_uri_to_path(uri: &str) -> Option<String> {
    let decoded = percent_decode(uri.strip_prefix("file://")?);
    let bytes = decoded.as_bytes();
    let path = if bytes.first() == Some(&b'/') {
        if bytes.len() >= 3 && bytes[2] == b':' {
            decoded[1..].to_string()
        } else {
            decoded
        }
    } else {
        format!("//{decoded}")
    };
    (!path.trim().is_empty()).then_some(path)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Name for a row that saved only the numeric model enum and no model text.
///
/// The enum values come from ccusage's `model_name_from_id` table. Placeholder
/// names are kept as text (`model_placeholder_m132`); they are not mapped to a
/// real model. Unknown ids get the same stable label ccusage uses.
fn model_from_id(model_id: u64) -> Option<String> {
    if model_id == 0 {
        return None;
    }
    let name = match model_id {
        246 => "gemini-2.5-pro".to_string(),
        312 => "gemini-2.5-flash".to_string(),
        313 | 329 => "gemini-2.5-flash-thinking".to_string(),
        330 => "gemini-2.5-flash-lite".to_string(),
        281 | 282 => "claude-sonnet-4".to_string(),
        290 | 291 => "claude-opus-4".to_string(),
        333 | 334 => "claude-4.5-sonnet".to_string(),
        340 | 341 => "claude-4.5-haiku".to_string(),
        342 => "model_openai_gpt_oss_120b_medium".to_string(),
        1_000.. => format!("{}{}", PLACEHOLDER_PREFIX, model_id - 1_000),
        _ => format!("{}{}", UNRESOLVED_ID_PREFIX, model_id),
    };
    Some(name)
}

fn row_model(model: Option<&str>, model_id: Option<u64>) -> Option<String> {
    model
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| model_id.and_then(model_from_id))
}

/// Provider by model family: Claude is Anthropic, GPT is OpenAI, the rest is
/// Google (Gemini). The database stores its own provider enum, but the app
/// contract asks for this model-based mapping.
fn provider_for_model(model: &str) -> &'static str {
    let lower = model.to_ascii_lowercase();
    if lower.contains("claude") {
        "anthropic"
    } else if lower.contains("gpt") {
        "openai"
    } else {
        "google"
    }
}

/// Prefer a concrete saved model over a placeholder when copies are merged.
fn model_rank(model: &str) -> u8 {
    let lower = model.to_ascii_lowercase();
    if lower == DEFAULT_MODEL || lower == "gemini-internal-model" {
        0
    } else if lower.starts_with(PLACEHOLDER_PREFIX) || lower.starts_with(UNRESOLVED_ID_PREFIX) {
        1
    } else {
        2
    }
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let found: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    Ok(found != 0)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let found = names.any(|name| name.is_ok_and(|name| name.eq_ignore_ascii_case(column)));
    Ok(found)
}

fn read_generations(conn: &Connection) -> Result<Vec<(Option<i64>, GenMetadata)>> {
    let mut stmt = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx ASC")?;
    let rows = stmt.query_map([], |row| {
        let idx = row.get::<_, Option<i64>>(0).ok().flatten();
        let data = row.get::<_, Option<Vec<u8>>>(1).ok().flatten();
        Ok((idx, data))
    })?;
    let mut out = Vec::new();
    for (idx, data) in rows.flatten() {
        let Some(data) = data else { continue };
        if let Some(metadata) = parse_generator_metadata(&data) {
            out.push((idx, metadata));
        }
    }
    Ok(out)
}

fn read_steps(conn: &Connection) -> Result<Vec<(Option<i64>, StepMetadata)>> {
    let sql = if has_column(conn, "steps", "step_type")? {
        "SELECT idx, metadata FROM steps \
         WHERE metadata IS NOT NULL AND (step_type = 15 OR step_type IS NULL) ORDER BY idx ASC"
    } else {
        "SELECT idx, metadata FROM steps WHERE metadata IS NOT NULL ORDER BY idx ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        let idx = row.get::<_, Option<i64>>(0).ok().flatten();
        let data = row.get::<_, Option<Vec<u8>>>(1).ok().flatten();
        Ok((idx, data))
    })?;
    let mut out = Vec::new();
    for (idx, data) in rows.flatten() {
        let Some(data) = data else { continue };
        if let Some(metadata) = parse_step_metadata(&data) {
            out.push((idx, metadata));
        }
    }
    Ok(out)
}

/// Workspace folder from the first trajectory row that has one.
fn read_trajectory_folder(conn: &Connection) -> Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT data FROM trajectory_metadata_blob ORDER BY rowid ASC")?;
    let rows = stmt.query_map([], |row| row.get::<_, Option<Vec<u8>>>(0))?;
    for blob in rows.flatten().flatten() {
        if let Some(folder) = parse_trajectory_folder(&blob) {
            return Ok(Some(folder));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Events, identity joining and deduplication.
// ---------------------------------------------------------------------------

struct RawEvent {
    identities: Vec<String>,
    provider_id: String,
    model_id: String,
    session_id: String,
    folder: Option<String>,
    timestamp_ms: i64,
    timestamp_rank: u8,
    tokens: TokenCounts,
}

struct EventContext<'a> {
    session_id: &'a str,
    model: Option<&'a str>,
    timestamp: Option<(i64, u8)>,
    folder: Option<&'a str>,
    fallback_identities: &'a [String],
}

fn step_identity(session_id: &str, idx: Option<i64>, ordinal: usize) -> String {
    match idx {
        Some(idx) => format!("step:{session_id}:{idx}"),
        None => format!("step:{session_id}:ord:{ordinal}"),
    }
}

fn gen_identity(session_id: &str, idx: Option<i64>, ordinal: usize) -> String {
    match idx {
        Some(idx) => format!("gen:{session_id}:{idx}"),
        None => format!("gen:{session_id}:ord:{ordinal}"),
    }
}

fn generation_identities(
    session_id: &str,
    idx: Option<i64>,
    ordinal: usize,
    step_indices: &[i64],
) -> Vec<String> {
    if step_indices.is_empty() {
        vec![gen_identity(session_id, idx, ordinal)]
    } else {
        step_indices
            .iter()
            .map(|step| format!("step:{session_id}:{step}"))
            .collect()
    }
}

fn remember_identities(
    map: &mut HashMap<String, (i64, u8)>,
    identities: Vec<String>,
    timestamp_ms: i64,
) {
    for identity in identities {
        let entry = map.entry(identity).or_insert((timestamp_ms, 3));
        entry.0 = entry.0.min(timestamp_ms);
    }
}

fn build_identity_timestamps(
    session_id: &str,
    steps: &[(Option<i64>, StepMetadata)],
    generations: &[(Option<i64>, GenMetadata)],
) -> HashMap<String, (i64, u8)> {
    let mut map: HashMap<String, (i64, u8)> = HashMap::new();
    for (ordinal, (idx, meta)) in steps.iter().enumerate() {
        let Some(timestamp) = meta.timestamp_ms else { continue };
        let mut identities = vec![step_identity(session_id, *idx, ordinal)];
        if let Some(gen_idx) = meta.gen_idx {
            identities.push(format!("gen:{session_id}:{gen_idx}"));
        }
        for usage in meta.usage.iter().chain(meta.retries.iter()) {
            identities.extend(usage.identities());
        }
        remember_identities(&mut map, identities, timestamp);
    }
    for (ordinal, (idx, meta)) in generations.iter().enumerate() {
        let Some(timestamp) = meta.timestamp_ms else { continue };
        let mut identities = generation_identities(session_id, *idx, ordinal, &meta.step_indices);
        for usage in meta.usage.iter().chain(meta.retries.iter()) {
            identities.extend(usage.identities());
        }
        remember_identities(&mut map, identities, timestamp);
    }
    map
}

fn append_event(
    events: &mut Vec<RawEvent>,
    identity_timestamps: &mut HashMap<String, (i64, u8)>,
    usage: &UsageStats,
    context: &EventContext<'_>,
) {
    if !usage.is_token_bearing() {
        return;
    }
    let mut identities = usage.identities();
    if identities.is_empty() {
        identities.extend(context.fallback_identities.iter().cloned());
    }
    let timestamp = context.timestamp.or_else(|| {
        identities
            .iter()
            .chain(context.fallback_identities.iter())
            .find_map(|identity| identity_timestamps.get(identity).copied())
    });
    let Some((timestamp_ms, timestamp_rank)) = timestamp else { return };
    for identity in &identities {
        let should_update = identity_timestamps.get(identity).is_none_or(|(old_ms, old_rank)| {
            timestamp_rank > *old_rank || (timestamp_rank == *old_rank && timestamp_ms < *old_ms)
        });
        if should_update {
            identity_timestamps.insert(identity.clone(), (timestamp_ms, timestamp_rank));
        }
    }
    let model_id = context
        .model
        .map(str::to_owned)
        .or_else(|| usage.model_id.and_then(model_from_id))
        .unwrap_or_else(|| DEFAULT_MODEL.to_string());
    let tokens = usage.tokens();
    if tokens.is_empty() {
        return;
    }
    events.push(RawEvent {
        identities,
        provider_id: provider_for_model(&model_id).to_string(),
        model_id,
        session_id: context.session_id.to_string(),
        folder: context.folder.map(str::to_owned),
        timestamp_ms,
        timestamp_rank,
        tokens,
    });
}

fn merge_events(target: &mut RawEvent, other: RawEvent) {
    target.tokens.input = target.tokens.input.max(other.tokens.input);
    target.tokens.output = target.tokens.output.max(other.tokens.output);
    target.tokens.cache_read = target.tokens.cache_read.max(other.tokens.cache_read);
    target.tokens.cache_write = target.tokens.cache_write.max(other.tokens.cache_write);
    target.tokens.reasoning = target.tokens.reasoning.max(other.tokens.reasoning).min(target.tokens.output);
    if model_rank(&other.model_id) > model_rank(&target.model_id) {
        target.model_id = other.model_id;
        target.provider_id = provider_for_model(&target.model_id).to_string();
    }
    if target.folder.is_none() {
        target.folder = other.folder;
    }
    if other.timestamp_rank > target.timestamp_rank
        || (other.timestamp_rank == target.timestamp_rank && other.timestamp_ms < target.timestamp_ms)
    {
        target.timestamp_ms = other.timestamp_ms;
        target.timestamp_rank = other.timestamp_rank;
    }
    for identity in other.identities {
        if !target.identities.contains(&identity) {
            target.identities.push(identity);
        }
    }
}

fn dedupe_events(events: Vec<RawEvent>) -> Vec<RawEvent> {
    let mut slots: Vec<Option<RawEvent>> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for event in events {
        let mut matches: Vec<usize> = event
            .identities
            .iter()
            .filter_map(|identity| index.get(identity).copied())
            .collect();
        matches.sort_unstable();
        matches.dedup();
        if matches.is_empty() {
            let slot = slots.len();
            for identity in &event.identities {
                index.insert(identity.clone(), slot);
            }
            slots.push(Some(event));
            continue;
        }
        let target = matches[0];
        for duplicate_index in matches.into_iter().skip(1) {
            if let Some(duplicate) = slots[duplicate_index].take() {
                if let Some(base) = slots[target].as_mut() {
                    merge_events(base, duplicate);
                }
            }
        }
        if let Some(base) = slots[target].as_mut() {
            merge_events(base, event);
        }
        if let Some(base) = slots[target].as_ref() {
            for identity in &base.identities {
                index.insert(identity.clone(), target);
            }
        }
    }
    slots.into_iter().flatten().collect()
}

fn pick_key(identities: &[String]) -> String {
    for prefix in ["response:", "provider:", "message:"] {
        if let Some(identity) = identities
            .iter()
            .filter(|identity| identity.starts_with(prefix))
            .min()
        {
            return identity.clone();
        }
    }
    // Every saved event has at least a fallback identity; this only guards the
    // impossible empty case so the key type stays a plain string.
    identities
        .iter()
        .min()
        .cloned()
        .unwrap_or_else(|| "unknown".to_string())
}

/// Reads every request saved in one conversation database.
///
/// `_since` is deliberately not used to skip rows: a database is small, the
/// caller merges the returned calls by key, and skipping would hide requests
/// when a file is copied or rows are written out of timestamp order.
fn read_database(path: &Path, _since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let db = Database::open_read_only(path)?;
    let conn = db.connection();
    if !table_exists(conn, "gen_metadata")? {
        return Err(AimError::InvalidData(format!("{} has no gen_metadata table", path.display())));
    }
    let folder = if table_exists(conn, "trajectory_metadata_blob")? {
        read_trajectory_folder(conn)?
    } else {
        None
    };
    let folder = folder.as_deref();
    let generations = read_generations(conn)?;
    let steps = if table_exists(conn, "steps")? { read_steps(conn)? } else { Vec::new() };
    let session_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.trim().is_empty())
        .unwrap_or("unknown")
        .to_string();

    let generation_model = generations
        .iter()
        .rev()
        .find_map(|(_, meta)| row_model(meta.model.as_deref(), meta.model_id));
    let mut identity_timestamps = build_identity_timestamps(&session_id, &steps, &generations);
    let mut events = Vec::new();

    for (ordinal, (idx, meta)) in steps.iter().enumerate() {
        let model = row_model(meta.model.as_deref(), meta.model_id).or_else(|| generation_model.clone());
        let timestamp = meta.timestamp_ms.map(|ms| (ms, 3));
        let base = step_identity(&session_id, *idx, ordinal);
        if let Some(usage) = &meta.usage {
            let fallback = [base.clone()];
            let context = EventContext {
                session_id: &session_id,
                model: model.as_deref(),
                timestamp,
                folder,
                fallback_identities: &fallback,
            };
            append_event(&mut events, &mut identity_timestamps, usage, &context);
        }
        for (retry_index, usage) in meta.retries.iter().enumerate() {
            let fallback = [format!("{base}:retry:{retry_index}")];
            let context = EventContext {
                session_id: &session_id,
                model: model.as_deref(),
                timestamp,
                folder,
                fallback_identities: &fallback,
            };
            append_event(&mut events, &mut identity_timestamps, usage, &context);
        }
    }

    let mut current_model: Option<String> = None;
    for (ordinal, (idx, meta)) in generations.iter().enumerate() {
        let resolved = row_model(meta.model.as_deref(), meta.model_id)
            .or_else(|| meta.usage.as_ref().and_then(|usage| usage.model_id).and_then(model_from_id));
        if let Some(model) = resolved {
            current_model = Some(model);
        }
        let model = current_model.clone();
        let timestamp = meta.timestamp_ms.map(|ms| (ms, 3));
        let fallback_ids = generation_identities(&session_id, *idx, ordinal, &meta.step_indices);
        if let Some(usage) = &meta.usage {
            let context = EventContext {
                session_id: &session_id,
                model: model.as_deref(),
                timestamp,
                folder,
                fallback_identities: &fallback_ids,
            };
            append_event(&mut events, &mut identity_timestamps, usage, &context);
        }
        for (retry_index, usage) in meta.retries.iter().enumerate() {
            let base = gen_identity(&session_id, *idx, ordinal);
            let fallback = [format!("{base}:retry:{retry_index}")];
            let context = EventContext {
                session_id: &session_id,
                model: model.as_deref(),
                timestamp,
                folder,
                fallback_identities: &fallback,
            };
            append_event(&mut events, &mut identity_timestamps, usage, &context);
        }
    }

    let mut calls = Vec::new();
    for event in dedupe_events(events) {
        let Some(timestamp) = from_unix_millis(event.timestamp_ms) else { continue };
        calls.push(Call {
            key: pick_key(&event.identities),
            provider_id: event.provider_id,
            model_id: event.model_id,
            session_id: event.session_id,
            title: None,
            folder: event.folder,
            timestamp,
            tokens: event.tokens,
            cost_usd: None,
        });
    }
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Clone)]
    struct UsageFields {
        input: u64,
        output: u64,
        cache_write: u64,
        cache_read: u64,
        reasoning: u64,
        visible: u64,
        message_id: Option<&'static str>,
        response_id: Option<&'static str>,
        provider_message_id: Option<&'static str>,
    }

    fn write_varint(out: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            out.push((value as u8 & 0x7f) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn put_varint(out: &mut Vec<u8>, number: u32, value: u64) {
        write_varint(out, u64::from(number) << 3);
        write_varint(out, value);
    }

    fn put_bytes(out: &mut Vec<u8>, number: u32, payload: &[u8]) {
        write_varint(out, (u64::from(number) << 3) | 2);
        write_varint(out, payload.len() as u64);
        out.extend_from_slice(payload);
    }

    fn put_fixed32(out: &mut Vec<u8>, number: u32, value: u32) {
        write_varint(out, (u64::from(number) << 3) | 5);
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_fixed64(out: &mut Vec<u8>, number: u32, value: u64) {
        write_varint(out, (u64::from(number) << 3) | 1);
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn timestamp_bytes(seconds: u64, nanos: u64) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint(&mut out, 1, seconds);
        if nanos > 0 {
            put_varint(&mut out, 2, nanos);
        }
        out
    }

    fn usage_bytes(usage: &UsageFields) -> Vec<u8> {
        let mut out = Vec::new();
        for (number, value) in [
            (2, usage.input),
            (3, usage.output),
            (4, usage.cache_write),
            (5, usage.cache_read),
            (9, usage.reasoning),
            (10, usage.visible),
        ] {
            if value > 0 {
                put_varint(&mut out, number, value);
            }
        }
        if let Some(value) = usage.message_id {
            put_bytes(&mut out, 7, value.as_bytes());
        }
        if let Some(value) = usage.response_id {
            put_bytes(&mut out, 11, value.as_bytes());
        }
        if let Some(value) = usage.provider_message_id {
            put_bytes(&mut out, 12, value.as_bytes());
        }
        out
    }

    fn retry_bytes(usage: &UsageFields) -> Vec<u8> {
        let mut out = Vec::new();
        put_bytes(&mut out, 2, &usage_bytes(usage));
        out
    }

    fn chat_model(
        model: Option<&str>,
        usage: Option<&UsageFields>,
        timestamp: Option<(u64, u64)>,
        retries: &[UsageFields],
    ) -> Vec<u8> {
        let mut chat = Vec::new();
        if let Some(usage) = usage {
            put_bytes(&mut chat, 4, &usage_bytes(usage));
        }
        if let Some((seconds, nanos)) = timestamp {
            let mut generation_info = Vec::new();
            put_bytes(&mut generation_info, 4, &timestamp_bytes(seconds, nanos));
            put_bytes(&mut chat, 9, &generation_info);
        }
        for retry in retries {
            put_bytes(&mut chat, 17, &retry_bytes(retry));
        }
        if let Some(model) = model {
            put_bytes(&mut chat, 19, model.as_bytes());
        }
        chat
    }

    fn gen_blob(chat: Vec<u8>, step_indices: &[i64]) -> Vec<u8> {
        let mut root = Vec::new();
        put_bytes(&mut root, 1, &chat);
        for step in step_indices {
            put_varint(&mut root, 2, *step as u64);
        }
        root
    }

    fn gen_row(
        model: Option<&str>,
        usage: Option<&UsageFields>,
        timestamp: Option<(u64, u64)>,
        retries: &[UsageFields],
        step_indices: &[i64],
    ) -> Vec<u8> {
        gen_blob(chat_model(model, usage, timestamp, retries), step_indices)
    }

    fn step_blob(
        model: Option<&str>,
        usage: Option<&UsageFields>,
        timestamp: Option<(u64, u64)>,
        gen_idx: Option<u64>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some((seconds, nanos)) = timestamp {
            put_bytes(&mut out, 1, &timestamp_bytes(seconds, nanos));
        }
        if let Some(usage) = usage {
            put_bytes(&mut out, 9, &usage_bytes(usage));
        }
        if let Some(gen_idx) = gen_idx {
            let mut meta = Vec::new();
            put_varint(&mut meta, 3, gen_idx);
            put_bytes(&mut out, 20, &meta);
        }
        if let Some(model) = model {
            let mut info = Vec::new();
            put_bytes(&mut info, 12, model.as_bytes());
            put_bytes(&mut out, 24, &info);
        }
        out
    }

    fn trajectory_blob(seconds: u64, folder_uri: Option<&str>) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(uri) = folder_uri {
            let mut folder = Vec::new();
            put_bytes(&mut folder, 1, uri.as_bytes());
            put_bytes(&mut out, 1, &folder);
        }
        put_bytes(&mut out, 2, &timestamp_bytes(seconds, 0));
        out
    }

    fn write_db(
        path: &Path,
        generations: &[(i64, Vec<u8>)],
        steps: &[(i64, i64, Vec<u8>)],
        trajectory: Option<Vec<u8>>,
    ) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE gen_metadata (idx INTEGER, data BLOB, size INTEGER);
             CREATE TABLE steps (idx INTEGER, step_type INTEGER, metadata BLOB);
             CREATE TABLE trajectory_metadata_blob (id TEXT, data BLOB);",
        )
        .unwrap();
        for (idx, blob) in generations {
            conn.execute(
                "INSERT INTO gen_metadata (idx, data, size) VALUES (?1, ?2, 0)",
                rusqlite::params![idx, blob.as_slice()],
            )
            .unwrap();
        }
        for (idx, step_type, blob) in steps {
            conn.execute(
                "INSERT INTO steps (idx, step_type, metadata) VALUES (?1, ?2, ?3)",
                rusqlite::params![idx, step_type, blob.as_slice()],
            )
            .unwrap();
        }
        if let Some(blob) = trajectory {
            conn.execute(
                "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
                rusqlite::params![blob.as_slice()],
            )
            .unwrap();
        }
    }

    #[test]
    fn token_math_excludes_cached_input_and_includes_reasoning_in_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conv.db");
        let full = UsageFields {
            input: 4,
            output: 30,
            reasoning: 10,
            visible: 20,
            cache_write: 5,
            cache_read: 7,
            response_id: Some("resp-1"),
            ..Default::default()
        };
        let visible_only = UsageFields {
            input: 1,
            visible: 7,
            reasoning: 3,
            response_id: Some("resp-2"),
            ..Default::default()
        };
        write_db(
            &path,
            &[
                (0, gen_row(Some("gemini-2.5-pro"), Some(&full), Some((1_778_000_000, 0)), &[], &[])),
                (1, gen_row(Some("gemini-2.5-pro"), Some(&visible_only), Some((1_778_000_001, 0)), &[], &[])),
            ],
            &[],
            None,
        );
        let calls = read_database(&path, None).unwrap();
        assert_eq!(calls.len(), 2);
        let first = calls.iter().find(|call| call.key == "response:resp-1").unwrap();
        assert_eq!(first.provider_id, "google");
        assert_eq!(first.model_id, "gemini-2.5-pro");
        assert_eq!(
            first.tokens,
            TokenCounts { input: 4, output: 30, cache_read: 7, cache_write: 5, reasoning: 10 }
        );
        assert_eq!(first.timestamp, from_unix_millis(1_778_000_000_000).unwrap());
        let second = calls.iter().find(|call| call.key == "response:resp-2").unwrap();
        assert_eq!(
            second.tokens,
            TokenCounts { input: 1, output: 10, cache_read: 0, cache_write: 0, reasoning: 3 }
        );
    }

    #[test]
    fn keeps_saved_model_text_and_maps_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conv.db");
        let usage = UsageFields { input: 1, visible: 1, response_id: Some("r"), ..Default::default() };
        let mut rows = Vec::new();
        for (idx, model) in ["MODEL_PLACEHOLDER_M12", "claude-sonnet-4", "gpt-5"].into_iter().enumerate() {
            let key = match idx {
                0 => "r0",
                1 => "r1",
                _ => "r2",
            };
            let row_usage = UsageFields { response_id: Some(key), ..usage.clone() };
            rows.push((
                idx as i64,
                gen_row(Some(model), Some(&row_usage), Some((1_778_000_010 + idx as u64, 0)), &[], &[]),
            ));
        }
        write_db(&path, &rows, &[], None);
        let calls = read_database(&path, None).unwrap();
        let by_key: HashMap<_, _> = calls.iter().map(|call| (call.key.as_str(), call)).collect();
        assert_eq!(by_key["response:r0"].model_id, "MODEL_PLACEHOLDER_M12");
        assert_eq!(by_key["response:r0"].provider_id, "google");
        assert_eq!(by_key["response:r1"].provider_id, "anthropic");
        assert_eq!(by_key["response:r2"].provider_id, "openai");
    }

    #[test]
    fn folder_and_key_are_the_same_when_a_conversation_is_copied() {
        let dir = tempfile::tempdir().unwrap();
        let first_dir = dir.path().join("one");
        let second_dir = dir.path().join("two");
        std::fs::create_dir_all(&first_dir).unwrap();
        std::fs::create_dir_all(&second_dir).unwrap();
        let usage = UsageFields { input: 10, visible: 5, response_id: Some("shared"), ..Default::default() };
        let blob = gen_row(Some("gemini-3-pro"), Some(&usage), Some((1_778_000_100, 0)), &[], &[]);
        let trajectory = trajectory_blob(1_778_000_000, Some("file:///C:/code/shop"));
        let first_path = first_dir.join("session.db");
        let second_path = second_dir.join("session.db");
        write_db(&first_path, &[(0, blob.clone())], &[], Some(trajectory.clone()));
        write_db(&second_path, &[(0, blob)], &[], Some(trajectory));
        let first = read_database(&first_path, None).unwrap();
        let again = read_database(&first_path, None).unwrap();
        let second = read_database(&second_path, None).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].folder.as_deref(), Some("C:/code/shop"));
        assert_eq!(first[0].key, "response:shared");
        assert_eq!(first[0].key, again[0].key);
        assert_eq!(first[0].key, second[0].key);
    }

    #[test]
    fn merges_repeated_entries_and_drops_retry_mirrors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let primary = UsageFields {
            input: 100,
            output: 50,
            cache_write: 5,
            cache_read: 7,
            reasoning: 10,
            visible: 40,
            response_id: Some("primary"),
            ..Default::default()
        };
        let retry = UsageFields {
            input: 80,
            output: 30,
            reasoning: 5,
            visible: 25,
            response_id: Some("retry"),
            ..Default::default()
        };
        let repeated = UsageFields { input: 120, ..primary.clone() };
        write_db(
            &path,
            &[
                (
                    0,
                    gen_row(
                        Some("gemini-3-pro"),
                        Some(&primary),
                        Some((1_778_000_000, 0)),
                        &[primary.clone(), retry],
                        &[],
                    ),
                ),
                (1, gen_row(Some("gemini-3-pro"), Some(&repeated), Some((1_778_000_001, 0)), &[], &[])),
            ],
            &[],
            None,
        );
        let calls = read_database(&path, None).unwrap();
        assert_eq!(calls.len(), 2);
        let main = calls.iter().find(|call| call.key == "response:primary").unwrap();
        assert_eq!(main.tokens.input, 120);
        assert_eq!(main.tokens.output, 50);
        assert_eq!(main.tokens.reasoning, 10);
        let other = calls.iter().find(|call| call.key == "response:retry").unwrap();
        assert_eq!(other.tokens.input, 80);
        assert_eq!(other.tokens.output, 30);
    }

    #[test]
    fn links_unkeyed_generation_and_step_mirror_by_step_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let usage = UsageFields { input: 10, output: 20, visible: 20, ..Default::default() };
        write_db(
            &path,
            &[(0, gen_row(Some("gemini-3-pro"), Some(&usage), Some((1_778_000_000, 0)), &[], &[1]))],
            &[(1, 15, step_blob(None, Some(&usage), Some((1_778_000_000, 0)), None))],
            None,
        );
        let calls = read_database(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].key, "step:session:1");
        assert_eq!(calls[0].tokens.input, 10);
    }

    #[test]
    fn uses_step_timestamp_by_generation_index_when_generation_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let usage = UsageFields { input: 12, visible: 4, response_id: Some("modern"), ..Default::default() };
        let step_usage = UsageFields { response_id: Some("other"), ..Default::default() };
        let step_time = (1_778_500_000, 250_000_000);
        write_db(
            &path,
            &[(3, gen_row(Some("gemini-3-pro"), Some(&usage), None, &[], &[]))],
            &[(1, 15, step_blob(None, Some(&step_usage), Some(step_time), Some(3)))],
            None,
        );
        let calls = read_database(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].timestamp, from_unix_millis(1_778_500_000_250).unwrap());
    }

    #[test]
    fn truncated_and_garbage_blobs_are_skipped_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let mut usage = Vec::new();
        put_fixed64(&mut usage, 8, 123);
        put_fixed32(&mut usage, 13, 456);
        put_varint(&mut usage, 2, 9);
        put_varint(&mut usage, 3, 12);
        put_bytes(&mut usage, 11, b"r-fixed");
        let mut chat = Vec::new();
        put_bytes(&mut chat, 4, &usage);
        put_bytes(&mut chat, 19, b"gemini-3-pro");
        let mut chat_ts = Vec::new();
        put_bytes(&mut chat_ts, 4, &timestamp_bytes(1_778_000_000, 0));
        put_bytes(&mut chat, 9, &chat_ts);
        let mut valid = Vec::new();
        put_bytes(&mut valid, 1, &chat);
        write_db(
            &path,
            &[
                (0, vec![0x0a, 0x64, 0x01]),
                (1, vec![0x80; 11]),
                (2, valid),
            ],
            &[(1, 15, vec![0x0a, 0x64])],
            Some(vec![0x12, 0x64, 0x01]),
        );
        let calls = read_database(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].key, "response:r-fixed");
        assert_eq!(calls[0].tokens.input, 9);
        assert_eq!(calls[0].tokens.output, 12);
        assert_eq!(calls[0].timestamp, from_unix_millis(1_778_000_000_000).unwrap());
    }

    #[test]
    fn skips_request_without_its_own_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let usage = UsageFields { input: 3, visible: 2, response_id: Some("undated"), ..Default::default() };
        write_db(
            &path,
            &[(0, gen_row(Some("gemini-3-pro"), Some(&usage), None, &[], &[]))],
            &[],
            // The conversation created-at must not stand in for the request time.
            Some(trajectory_blob(1_778_600_000, Some("file:///C:/code/shop"))),
        );
        assert!(read_database(&path, None).unwrap().is_empty());
    }

    #[test]
    fn database_without_gen_metadata_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE notes (body TEXT);").unwrap();
        assert!(read_database(&path, None).is_err());

        let empty = dir.path().join("empty.db");
        rusqlite::Connection::open(&empty).unwrap();
        assert!(read_database(&empty, None).is_err());
    }
}


