//! Dynamic model registry.
//!
//! Rules implemented here (they are product requirements, not style choices):
//! * The **original model identifier is always preserved** — we never rewrite
//!   `provider/model` strings, we only derive a *display* name from them.
//! * A model is never inferred from a provider name. Given `openrouter` alone we
//!   know nothing about the model; given `openrouter` + `deepseek/deepseek-v3`
//!   we know exactly what was used.
//! * New models are discovered from real usage records and registered
//!   automatically, so a model released tomorrow appears without a code change.
//! * Historical models stay in the registry even after they disappear from a
//!   provider's current configuration.

use serde::{Deserialize, Serialize};

/// Canonical registry key for a model.
pub fn registry_key(provider_id: &str, model_id: &str) -> String {
    format!("{provider_id}|{model_id}")
}

/// Normalises a raw identifier only for *matching* (pricing, family detection).
/// The original string is what gets stored and displayed in tooltips.
pub fn match_key(model_id: &str) -> String {
    let mut s = model_id.trim().to_lowercase();
    // `models/gemini-2.5-pro` (Google) and `anthropic/claude-x` (OpenRouter)
    // carry routing prefixes; the tail identifies the model.
    for prefix in ["models/", "models\\"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    s
}

/// The routing prefix of a model id, when it has one. OpenRouter uses
/// `vendor/model`; OpenCode forwards whatever the provider uses.
pub fn vendor_prefix(model_id: &str) -> Option<String> {
    let trimmed = model_id.trim();
    trimmed.split_once('/').map(|(v, _)| v.to_string()).filter(|v| !v.is_empty())
}

/// The part of the id after the routing prefix, e.g. `deepseek-v3` for
/// `deepseek/deepseek-v3`.
pub fn bare_model_name(model_id: &str) -> &str {
    let trimmed = model_id.trim();
    let after_vendor = match trimmed.rsplit_once('/') {
        Some((_, tail)) if !tail.is_empty() => tail,
        _ => trimmed,
    };
    // Drop any `:variant` suffix (`…:beta`, `…:free`) — callers that need the
    // suffix split it off themselves; the original id is never rewritten.
    match after_vendor.split_once(':') {
        Some((head, _)) if !head.is_empty() => head,
        _ => after_vendor,
    }
}

/// Best-effort family classification derived **only from the model id string**.
pub fn family_of(model_id: &str) -> String {
    let key = match_key(model_id);
    let bare = bare_model_name(&key);
    let candidates: [(&str, &str); 16] = [
        ("claude", "claude"),
        ("gpt", "gpt"),
        ("o1", "gpt"),
        ("o3", "gpt"),
        ("o4", "gpt"),
        ("codex", "gpt"),
        ("deepseek", "deepseek"),
        ("qwen", "qwen"),
        ("qwq", "qwen"),
        ("gemini", "gemini"),
        ("gemma", "gemini"),
        ("llama", "llama"),
        ("mistral", "mistral"),
        ("mixtral", "mistral"),
        ("grok", "grok"),
        ("kimi", "kimi"),
    ];
    for (needle, family) in candidates {
        if bare.contains(needle) {
            return family.to_string();
        }
    }
    if bare.contains("sonnet") || bare.contains("opus") || bare.contains("haiku") {
        return "claude".to_string();
    }
    if bare.contains("composer") || bare.contains("cursor") {
        return "cursor".to_string();
    }
    "other".to_string()
}

/// Formats a model identifier into a readable display name while keeping the
/// vendor prefix visible for routed models.
///
/// `claude-opus-4-5-20251101` → `Claude Opus 4.5`
/// `deepseek/deepseek-v3`      → `DeepSeek V3`  (vendor kept in `provider`)
/// `gpt-5-codex`                → `GPT-5 Codex`
/// `qwen/qwen3-coder:free`      → `Qwen3 Coder (free)`
pub fn display_name_for(provider_id: &str, model_id: &str) -> String {
    let _ = provider_id; // display name is derived from the model id itself
    let raw = model_id.trim();
    if raw.is_empty() {
        return "Unknown model".to_string();
    }
    let (base, suffix) = match raw.split_once(':') {
        Some((b, s)) => (b, Some(s)),
        None => (raw, None),
    };
    let bare = bare_model_name(base);
    let pretty = prettify(bare);
    match suffix {
        Some(s) if !s.is_empty() => format!("{pretty} ({s})"),
        _ => pretty,
    }
}

fn prettify(bare: &str) -> String {
    let lower = bare.to_lowercase();
    // Dated snapshots: claude-opus-4-5-20251101 → drop the date, join 4-5 → 4.5
    let mut parts: Vec<&str> = bare.split(['-', '_']).filter(|p| !p.is_empty()).collect();
    parts.retain(|p| !(p.len() == 8 && p.chars().all(|c| c.is_ascii_digit())));
    if parts.is_empty() {
        return bare.to_string();
    }
    // Merge trailing numeric components into a version number: ["4","5"] → "4.5"
    let mut merged: Vec<String> = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let cur = parts[i];
        let is_num = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        if is_num(cur) && i + 1 < parts.len() && is_num(parts[i + 1]) && cur.len() <= 2 && parts[i + 1].len() <= 2 {
            merged.push(format!("{cur}.{}", parts[i + 1]));
            i += 2;
            continue;
        }
        merged.push(cur.to_string());
        i += 1;
    }
    let words: Vec<String> = merged.iter().map(|w| capitalize_word(w, &lower)).collect();
    // GPT names keep a hyphen before the version: "GPT-5.5", "GPT-5.3 Codex".
    let mut name = String::new();
    let mut prev_was_gpt = false;
    for word in words {
        if name.is_empty() {
            name.push_str(&word);
        } else if prev_was_gpt {
            name.push('-');
            name.push_str(&word);
        } else {
            name.push(' ');
            name.push_str(&word);
        }
        prev_was_gpt = word == "GPT";
    }
    if name.is_empty() { bare.to_string() } else { name }
}

fn capitalize_word(word: &str, context_lower: &str) -> String {
    let w = word.to_lowercase();
    match w.as_str() {
        "gpt" => "GPT".to_string(),
        "api" => "API".to_string(),
        "ai" => "AI".to_string(),
        "llm" => "LLM".to_string(),
        "vl" => "VL".to_string(),
        "xl" => "XL".to_string(),
        "moe" => "MoE".to_string(),
        "it" => "IT".to_string(),
        "tts" => "TTS".to_string(),
        "oss" => "OSS".to_string(),
        "glm" => "GLM".to_string(),
        "yi" => "Yi".to_string(),
        "deepseek" => "DeepSeek".to_string(),
        "openai" => "OpenAI".to_string(),
        "xai" => "xAI".to_string(),
        _ => {
            // gpt-5 → "GPT-5" already handled; keep "v3" → "V3"
            if let Some(rest) = w.strip_prefix('v') {
                if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                    return format!("V{rest}");
                }
            }
            if w.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return w;
            }
            if context_lower.starts_with('o') && (w == "o1" || w == "o3" || w == "o4") {
                return w;
            }
            let mut c = w.chars();
            match c.next() {
                Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Provider display names. Used for headings in the overlay and dashboard.
pub fn provider_display_name(provider_id: &str) -> String {
    match provider_id {
        "anthropic" => "Anthropic".into(),
        "openai" => "OpenAI".into(),
        "openai-codex" => "OpenAI Codex".into(),
        "openai-api" => "OpenAI API".into(),
        "openrouter" => "OpenRouter".into(),
        "opencode" => "OpenCode".into(),
        "opencode-go" => "OpenCode Go".into(),
        "cursor" => "Cursor".into(),
        "windsurf" => "Windsurf".into(),
        "github-copilot" | "copilot" => "GitHub Copilot".into(),
        "google" | "gemini" => "Google".into(),
        "deepseek" => "DeepSeek".into(),
        "local" | "ollama" => "Local / Ollama".into(),
        "vercel" => "Vercel AI Gateway".into(),
        "groq" => "Groq".into(),
        "together" => "Together AI".into(),
        "mistral" => "Mistral".into(),
        "xai" => "xAI".into(),
        "custom-openai" => "Custom endpoint".into(),
        other => {
            // Unknown provider discovered at runtime: make it readable, never
            // guess what it is.
            let mut c = other.chars();
            match c.next() {
                Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                None => other.to_string(),
            }
        }
    }
}

/// A known-catalogue entry used only to enrich display names. The catalogue is
/// never used to *invent* usage: only models present in real records are shown.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownModel {
    pub pattern: String,
    pub display_name: String,
    pub family: String,
    pub vendor: String,
}

/// Seed catalogue of well-known model families (display names only).
pub fn known_catalogue() -> Vec<KnownModel> {
    let rows: [(&str, &str, &str, &str); 14] = [
        ("claude-opus-4-5", "Claude Opus 4.5", "claude", "Anthropic"),
        ("claude-sonnet-4-5", "Claude Sonnet 4.5", "claude", "Anthropic"),
        ("claude-haiku-4-5", "Claude Haiku 4.5", "claude", "Anthropic"),
        ("claude-opus-4-1", "Claude Opus 4.1", "claude", "Anthropic"),
        ("claude-3-7-sonnet", "Claude 3.7 Sonnet", "claude", "Anthropic"),
        ("gpt-5-codex", "GPT-5 Codex", "gpt", "OpenAI"),
        ("gpt-5", "GPT-5", "gpt", "OpenAI"),
        ("gpt-4.1", "GPT-4.1", "gpt", "OpenAI"),
        ("o4-mini", "o4-mini", "gpt", "OpenAI"),
        ("deepseek-v3", "DeepSeek V3", "deepseek", "DeepSeek"),
        ("deepseek-r1", "DeepSeek R1", "deepseek", "DeepSeek"),
        ("qwen3-coder", "Qwen3 Coder", "qwen", "Alibaba"),
        ("gemini-2.5-pro", "Gemini 2.5 Pro", "gemini", "Google"),
        ("grok-code", "Grok Code", "grok", "xAI"),
    ];
    rows.iter()
        .map(|(p, d, f, v)| KnownModel {
            pattern: p.to_string(),
            display_name: d.to_string(),
            family: f.to_string(),
            vendor: v.to_string(),
        })
        .collect()
}

/// True when `suffix` (the remainder after a catalogue pattern) is empty, a
/// date snapshot (`-YYYYMMDD`, `-YYYY-MM-DD`) or the `-latest` alias.
fn is_catalogue_suffix(suffix: &str) -> bool {
    if suffix.is_empty() || suffix == "-latest" {
        return true;
    }
    let Some(rest) = suffix.strip_prefix('-') else {
        return false;
    };
    let bytes = rest.as_bytes();
    if bytes.len() == 8 && bytes.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
}

/// Exact model-pattern rule shared by catalogue names and built-in prices:
/// `model` must equal `pattern`, optionally followed by a date snapshot
/// (`-YYYYMMDD`, `-YYYY-MM-DD`) or `-latest`. `.` and `-` in versions are
/// treated as equal on both sides; family prefixes do not match
/// (`gpt-5.5` is not `gpt-5`).
pub(crate) fn matches_model_pattern(bare: &str, pattern: &str) -> bool {
    let model = bare.trim().to_lowercase().replace('.', "-");
    let normalized_pattern = pattern.trim().to_lowercase().replace('.', "-");
    match model.strip_prefix(normalized_pattern.as_str()) {
        Some(rest) => is_catalogue_suffix(rest),
        None => false,
    }
}

/// Looks up a friendlier display name in the seed catalogue, falling back to
/// the derived name. Never returns a name for a model that was not observed.
pub fn friendly_display_name(provider_id: &str, model_id: &str) -> String {
    let key = match_key(model_id);
    let bare = bare_model_name(&key);
    for known in known_catalogue() {
        if matches_model_pattern(bare, &known.pattern) {
            let suffix = model_id.split_once(':').map(|(_, s)| s.to_string());
            return match suffix {
                Some(s) if !s.is_empty() => format!("{} ({s})", known.display_name),
                _ => known.display_name,
            };
        }
    }
    display_name_for(provider_id, model_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_are_readable() {
        assert_eq!(display_name_for("anthropic", "claude-opus-4-5-20251101"), "Claude Opus 4.5");
        assert_eq!(display_name_for("openrouter", "deepseek/deepseek-v3"), "DeepSeek V3");
        assert_eq!(display_name_for("openai", "gpt-5-codex"), "GPT-5 Codex");
        assert_eq!(display_name_for("openrouter", "qwen/qwen3-coder:free"), "Qwen3 Coder (free)");
    }

    #[test]
    fn unknown_models_get_a_derived_name_not_a_guess() {
        assert_eq!(display_name_for("openrouter", "brandnew/foo-9"), "Foo 9");
        assert_eq!(display_name_for("x", "totally-unknown-thing"), "Totally Unknown Thing");
    }

    #[test]
    fn original_identifier_is_never_rewritten() {
        let id = "anthropic/claude-3.7-sonnet:beta";
        assert_eq!(bare_model_name(id), "claude-3.7-sonnet");
        assert_eq!(vendor_prefix(id).as_deref(), Some("anthropic"));
        assert_eq!(registry_key("openrouter", id), format!("openrouter|{id}"));
    }

    #[test]
    fn families_come_from_model_id_only() {
        assert_eq!(family_of("claude-sonnet-4-5"), "claude");
        assert_eq!(family_of("deepseek/deepseek-chat"), "deepseek");
        assert_eq!(family_of("qwen/qwen3-coder"), "qwen");
        assert_eq!(family_of("mystery-model"), "other");
    }

    #[test]
    fn same_model_id_under_two_providers_stays_two_models() {
        assert_ne!(registry_key("openrouter", "gpt-5"), registry_key("openai", "gpt-5"));
    }

    #[test]
    fn friendly_names_use_catalogue_then_fallback() {
        assert_eq!(friendly_display_name("anthropic", "claude-sonnet-4-5-20250929"), "Claude Sonnet 4.5");
        assert_eq!(friendly_display_name("anthropic", "claude-sonnet-4-5-2025-09-29"), "Claude Sonnet 4.5");
        assert_eq!(friendly_display_name("anthropic", "claude-sonnet-4-5-latest"), "Claude Sonnet 4.5");
        assert_eq!(friendly_display_name("openrouter", "who/knows-9"), "Knows 9");
    }

    #[test]
    fn catalogue_matches_exactly_not_by_family_prefix() {
        // GPT-5.5 / 5.3-codex / 5.6-terra must not borrow the "GPT-5" or
        // "GPT-5 Codex" catalogue names just because they start with them.
        assert_eq!(friendly_display_name("openai", "gpt-5.5"), "GPT-5.5");
        assert_eq!(friendly_display_name("openai", "gpt-5.3-codex"), "GPT-5.3 Codex");
        assert_eq!(friendly_display_name("openai", "gpt-5.6-terra"), "GPT-5.6 Terra");
        // A non-date suffix is not a snapshot of the pattern.
        assert_eq!(friendly_display_name("anthropic", "claude-opus-4-5-preview"), "Claude Opus 4.5 Preview");
    }
}
