//! Pricing + API-equivalent cost engine.
//!
//! **Important product rule:** the numbers produced here are *API-equivalent
//! estimates* computed from published list prices. They are **not** a
//! subscription bill and they are **not** a subscription quota. Every cost the
//! application shows is labelled as an estimate, and if no price is known for a
//! model we return `None` (displayed as "no price data") rather than inventing
//! a figure.
//!
//! Prices live in `pricing_history` (effective-dated, user-editable) and are
//! seeded from a small built-in table of public list prices.

use crate::db::Database;
use crate::error::Result;
use crate::models::{bare_model_name, match_key};
use crate::types::{QuotaSource, TokenCounts};
use crate::util_time::now_utc;
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Price {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    pub cache_write_per_mtok: f64,
    pub cache_read_per_mtok: f64,
    pub currency: [u8; 3],
}

impl Price {
    pub const fn usd(input: f64, output: f64, cache_write: f64, cache_read: f64) -> Price {
        Price {
            input_per_mtok: input,
            output_per_mtok: output,
            cache_write_per_mtok: cache_write,
            cache_read_per_mtok: cache_read,
            currency: *b"USD",
        }
    }

    /// API-equivalent cost of `tokens` at this price.
    pub fn cost_of(&self, tokens: &TokenCounts) -> f64 {
        let mtok = |n: i64| (n as f64) / 1_000_000.0;
        mtok(tokens.input) * self.input_per_mtok
            + mtok(tokens.output) * self.output_per_mtok
            + mtok(tokens.cache_write) * self.cache_write_per_mtok
            + mtok(tokens.cache_read) * self.cache_read_per_mtok
    }
}

/// Where a price came from; surfaced in the UI tooltip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PriceOrigin {
    /// Seeded built-in list price (dated, may become outdated).
    Builtin,
    /// Added/edited by the user in Settings → Pricing.
    User,
    /// Reported by the tool itself (e.g. OpenCode records a cost per message).
    Reported,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPrice {
    pub price: Price,
    pub origin: PriceOrigin,
    pub matched_pattern: String,
    pub effective_from: String,
    pub note: Option<String>,
}

/// Built-in list prices, USD per million tokens, effective 2026-01-01.
///
/// These are public list prices used *only* to render "what this would cost on
/// the API" estimates. They are dated and overridable, and every derived number
/// is labelled an estimate in the UI.
pub const BUILTIN_PRICE_DATE: &str = "2026-01-01T00:00:00Z";

pub fn builtin_prices() -> Vec<(&'static str, &'static str, Price)> {
    vec![
        // (model pattern, note, price)
        ("claude-opus-4-5", "Anthropic list price", Price::usd(5.0, 25.0, 6.25, 0.50)),
        ("claude-opus-4-1", "Anthropic list price", Price::usd(15.0, 75.0, 18.75, 1.50)),
        ("claude-opus-4", "Anthropic list price", Price::usd(15.0, 75.0, 18.75, 1.50)),
        ("claude-sonnet-4-5", "Anthropic list price", Price::usd(3.0, 15.0, 3.75, 0.30)),
        ("claude-sonnet-4", "Anthropic list price", Price::usd(3.0, 15.0, 3.75, 0.30)),
        ("claude-3-7-sonnet", "Anthropic list price", Price::usd(3.0, 15.0, 3.75, 0.30)),
        ("claude-haiku-4-5", "Anthropic list price", Price::usd(1.0, 5.0, 1.25, 0.10)),
        ("claude-3-5-haiku", "Anthropic list price", Price::usd(0.80, 4.0, 1.0, 0.08)),
        ("gpt-5-codex", "OpenAI list price", Price::usd(1.25, 10.0, 0.0, 0.125)),
        ("gpt-5-mini", "OpenAI list price", Price::usd(0.25, 2.0, 0.0, 0.025)),
        ("gpt-5", "OpenAI list price", Price::usd(1.25, 10.0, 0.0, 0.125)),
        ("gpt-4.1-mini", "OpenAI list price", Price::usd(0.40, 1.60, 0.0, 0.10)),
        ("gpt-4.1", "OpenAI list price", Price::usd(2.0, 8.0, 0.0, 0.50)),
        ("o4-mini", "OpenAI list price", Price::usd(1.10, 4.40, 0.0, 0.275)),
        ("o3", "OpenAI list price", Price::usd(2.0, 8.0, 0.0, 0.50)),
        ("codex-mini-latest", "OpenAI list price", Price::usd(1.50, 6.0, 0.0, 0.375)),
        ("deepseek-reasoner", "DeepSeek list price", Price::usd(0.55, 2.19, 0.0, 0.14)),
        ("deepseek-r1", "DeepSeek list price", Price::usd(0.55, 2.19, 0.0, 0.14)),
        ("deepseek-chat", "DeepSeek list price", Price::usd(0.27, 1.10, 0.0, 0.07)),
        ("deepseek-v3", "DeepSeek list price", Price::usd(0.27, 1.10, 0.0, 0.07)),
        ("qwen3-coder", "Alibaba list price", Price::usd(0.30, 1.50, 0.0, 0.05)),
        ("gemini-2.5-pro", "Google list price", Price::usd(1.25, 10.0, 0.0, 0.31)),
        ("gemini-2.5-flash", "Google list price", Price::usd(0.30, 2.50, 0.0, 0.075)),
        ("grok-code", "xAI list price", Price::usd(0.20, 1.50, 0.0, 0.05)),
        ("kimi-k2", "Moonshot list price", Price::usd(0.60, 2.50, 0.0, 0.15)),
        ("mistral-large", "Mistral list price", Price::usd(2.0, 6.0, 0.0, 0.20)),
        ("devstral", "Mistral list price", Price::usd(0.40, 2.0, 0.0, 0.04)),
    ]
}

/// Seeds the built-in prices into `pricing_history` (idempotent).
pub fn seed_builtin_prices(db: &Database) -> Result<usize> {
    let mut inserted = 0;
    for (pattern, note, price) in builtin_prices() {
        let changed = db.connection().execute(
            "INSERT INTO pricing_history(provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok,
                 cache_write_per_mtok, cache_read_per_mtok, currency, source, note)
             VALUES ('*', ?1, ?2, ?3, ?4, ?5, ?6, 'USD', 'builtin', ?7)
             ON CONFLICT(provider_id, model_pattern, effective_from) DO NOTHING",
            params![pattern, BUILTIN_PRICE_DATE, price.input_per_mtok, price.output_per_mtok, price.cache_write_per_mtok, price.cache_read_per_mtok, note],
        )?;
        inserted += changed;
    }
    Ok(inserted)
}

/// Resolves the price for a model at a point in time.
///
/// Order: user-defined price for this provider → user-defined wildcard price →
/// built-in table. Returns `None` when nothing matches, in which case the cost
/// is reported as unavailable (never zero-by-accident, never guessed).
pub fn resolve_price(db: &Database, provider_id: &str, model_id: &str, at: Option<&str>) -> Result<Option<ResolvedPrice>> {
    let when = at.unwrap_or(&now_utc()).to_string();
    let key = match_key(model_id);
    let bare = bare_model_name(&key).to_string();

    let mut stmt = db.connection().prepare(
        "SELECT provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok, cache_write_per_mtok,
                cache_read_per_mtok, source, note
         FROM pricing_history
         WHERE effective_from <= ?1 AND (provider_id = ?2 OR provider_id = '*')
         ORDER BY CASE WHEN provider_id = ?2 THEN 0 ELSE 1 END,
                  CASE WHEN source = 'user' THEN 0 ELSE 1 END,
                  LENGTH(model_pattern) DESC,
                  effective_from DESC",
    )?;
    let rows = stmt.query_map(params![when, provider_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            Price::usd(r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?),
            r.get::<_, String>(7)?,
            r.get::<_, Option<String>>(8)?,
        ))
    })?;
    let mut candidates = Vec::new();
    for row in rows {
        candidates.push(row?);
    }
    for (_, pattern, effective_from, price, source, note) in candidates {
        let p = pattern.to_lowercase();
        if key.contains(&p) || bare.contains(&p) {
            return Ok(Some(ResolvedPrice {
                price,
                origin: if source == "user" { PriceOrigin::User } else { PriceOrigin::Builtin },
                matched_pattern: pattern,
                effective_from,
                note,
            }));
        }
    }
    Ok(None)
}

/// Full cost resolution for one usage record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostEstimate {
    pub cost_usd: Option<f64>,
    pub source: QuotaSource,
    pub origin: PriceOrigin,
    pub detail: Option<String>,
}

/// Computes the API-equivalent cost of `tokens`.
///
/// `reported_cost` (when a tool such as OpenCode records its own cost) always
/// wins, and is marked as provider/tool reported rather than estimated.
pub fn estimate_cost(
    db: &Database,
    provider_id: &str,
    model_id: &str,
    tokens: &TokenCounts,
    reported_cost: Option<f64>,
    at: Option<&str>,
) -> Result<CostEstimate> {
    if let Some(c) = reported_cost {
        if c > 0.0 {
            return Ok(CostEstimate {
                cost_usd: Some(c),
                source: QuotaSource::ProviderReported,
                origin: PriceOrigin::Reported,
                detail: Some("Cost reported by the tool itself".into()),
            });
        }
    }
    if tokens.is_empty() {
        return Ok(CostEstimate { cost_usd: None, source: QuotaSource::Unavailable, origin: PriceOrigin::Unknown, detail: None });
    }
    match resolve_price(db, provider_id, model_id, at)? {
        Some(resolved) => Ok(CostEstimate {
            cost_usd: Some(resolved.price.cost_of(tokens)),
            source: QuotaSource::ApiEquivalentCost,
            origin: resolved.origin,
            detail: Some(format!(
                "API-equivalent estimate from {} price '{}' (effective {})",
                match resolved.origin {
                    PriceOrigin::User => "your configured",
                    _ => "built-in list",
                },
                resolved.matched_pattern,
                resolved.effective_from.split('T').next().unwrap_or(&resolved.effective_from)
            )),
        }),
        None => Ok(CostEstimate {
            cost_usd: None,
            source: QuotaSource::Unavailable,
            origin: PriceOrigin::Unknown,
            detail: Some("No price known for this model — add one in Settings → Pricing".into()),
        }),
    }
}

/// Adds or updates a user-defined price.
pub fn upsert_user_price(db: &Database, provider_id: &str, model_pattern: &str, price: Price) -> Result<()> {
    db.connection().execute(
        "INSERT INTO pricing_history(provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok,
             cache_write_per_mtok, cache_read_per_mtok, currency, source, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'USD', 'user', 'Added by user')
         ON CONFLICT(provider_id, model_pattern, effective_from) DO UPDATE SET
             input_per_mtok = excluded.input_per_mtok,
             output_per_mtok = excluded.output_per_mtok,
             cache_write_per_mtok = excluded.cache_write_per_mtok,
             cache_read_per_mtok = excluded.cache_read_per_mtok",
        params![provider_id, model_pattern, now_utc(), price.input_per_mtok, price.output_per_mtok, price.cache_write_per_mtok, price.cache_read_per_mtok],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceRow {
    pub id: i64,
    pub provider_id: String,
    pub model_pattern: String,
    pub effective_from: String,
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    pub cache_write_per_mtok: f64,
    pub cache_read_per_mtok: f64,
    pub source: String,
    pub note: Option<String>,
}

pub fn list_prices(db: &Database) -> Result<Vec<PriceRow>> {
    let mut stmt = db.connection().prepare(
        "SELECT id, provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok,
                cache_write_per_mtok, cache_read_per_mtok, source, note
         FROM pricing_history ORDER BY source DESC, model_pattern",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(PriceRow {
            id: r.get(0)?,
            provider_id: r.get(1)?,
            model_pattern: r.get(2)?,
            effective_from: r.get(3)?,
            input_per_mtok: r.get(4)?,
            output_per_mtok: r.get(5)?,
            cache_write_per_mtok: r.get(6)?,
            cache_read_per_mtok: r.get(7)?,
            source: r.get(8)?,
            note: r.get(9)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn delete_price(db: &Database, id: i64) -> Result<()> {
    db.connection().execute("DELETE FROM pricing_history WHERE id = ?1 AND source = 'user'", [id])?;
    Ok(())
}

/// Formats a USD amount for display; keeps small amounts readable.
pub fn format_usd(amount: f64) -> String {
    if amount == 0.0 {
        "$0.00".to_string()
    } else if amount < 0.01 {
        format!("${amount:.4}")
    } else if amount < 1000.0 {
        format!("${amount:.2}")
    } else {
        format!("${amount:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn cost_math_uses_per_token_class_rates() {
        let p = Price::usd(5.0, 25.0, 6.25, 0.50);
        let t = TokenCounts { input: 1_000_000, output: 1_000_000, cache_write: 1_000_000, cache_read: 1_000_000, reasoning: 0 };
        assert!((p.cost_of(&t) - (5.0 + 25.0 + 6.25 + 0.50)).abs() < 1e-9);
    }

    #[test]
    fn builtin_prices_seed_once() {
        let db = Database::open_in_memory().unwrap();
        let n = seed_builtin_prices(&db).unwrap();
        assert!(n > 10);
        assert_eq!(seed_builtin_prices(&db).unwrap(), 0, "seeding is idempotent");
    }

    #[test]
    fn resolves_known_model_price() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let resolved = resolve_price(&db, "anthropic", "claude-opus-4-5-20251101", None).unwrap().unwrap();
        assert_eq!(resolved.matched_pattern, "claude-opus-4-5");
        assert!((resolved.price.input_per_mtok - 5.0).abs() < 1e-9);
    }

    #[test]
    fn openrouter_prefixed_models_still_resolve() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let resolved = resolve_price(&db, "openrouter", "deepseek/deepseek-v3", None).unwrap().unwrap();
        assert!(resolved.matched_pattern.contains("deepseek"));
    }

    #[test]
    fn unknown_model_has_no_price_and_no_cost() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let t = TokenCounts { input: 1000, output: 100, ..Default::default() };
        let est = estimate_cost(&db, "somewhere", "brand-new-model-9000", &t, None, None).unwrap();
        assert!(est.cost_usd.is_none(), "we never invent a price");
        assert_eq!(est.source, QuotaSource::Unavailable);
    }

    #[test]
    fn reported_cost_wins_and_is_labelled() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let t = TokenCounts { input: 1000, output: 100, ..Default::default() };
        let est = estimate_cost(&db, "opencode", "anything", &t, Some(0.42), None).unwrap();
        assert_eq!(est.cost_usd, Some(0.42));
        assert_eq!(est.source, QuotaSource::ProviderReported);
    }

    #[test]
    fn user_price_overrides_builtin() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        upsert_user_price(&db, "anthropic", "claude-opus-4-5", Price::usd(1.0, 2.0, 0.5, 0.1)).unwrap();
        let resolved = resolve_price(&db, "anthropic", "claude-opus-4-5", None).unwrap().unwrap();
        assert_eq!(resolved.origin, PriceOrigin::User);
        assert!((resolved.price.input_per_mtok - 1.0).abs() < 1e-9);
    }

    #[test]
    fn empty_tokens_yield_no_cost() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let est = estimate_cost(&db, "anthropic", "claude-opus-4-5", &TokenCounts::default(), None, None).unwrap();
        assert!(est.cost_usd.is_none());
    }

    #[test]
    fn formats_amounts() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(0.0034), "$0.0034");
        assert_eq!(format_usd(12.345), "$12.35");
        assert_eq!(format_usd(1500.0), "$1500");
    }
}
