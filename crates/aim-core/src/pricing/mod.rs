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
use crate::error::{AimError, Result};
use crate::models::{bare_model_name, match_key, matches_model_pattern};
use crate::types::{QuotaSource, TokenCounts};
use crate::util_time::now_utc;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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

/// Effective date of user prices: before any usage, and different from
/// [`BUILTIN_PRICE_DATE`] so a user price is stored next to the built-in row for
/// the same model instead of colliding with it, and can be removed again.
pub const USER_PRICE_DATE: &str = "2020-01-01T00:00:00Z";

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
        // Base-tier list prices below: 5-minute cache writes, short context.
        // (claude-haiku-5-5 is intentionally absent: its price depends on
        // prompt size, so there is no single list price.)
        ("claude-fable-5-2", "Anthropic list price", Price::usd(8.0, 40.0, 10.0, 0.20)),
        ("claude-fable-5-1", "Anthropic list price", Price::usd(10.0, 50.0, 12.5, 0.25)),
        ("claude-fable-5", "Anthropic list price", Price::usd(10.0, 50.0, 12.5, 1.0)),
        ("claude-opus-5-6", "Anthropic list price", Price::usd(4.0, 20.0, 5.0, 0.20)),
        ("claude-opus-5-5", "Anthropic list price", Price::usd(4.0, 20.0, 5.0, 0.20)),
        ("claude-opus-5", "Anthropic list price", Price::usd(5.0, 25.0, 6.25, 0.50)),
        ("claude-opus-4-8", "Anthropic list price", Price::usd(5.0, 25.0, 6.25, 0.50)),
        ("claude-opus-4-7", "Anthropic list price", Price::usd(5.0, 25.0, 6.25, 0.50)),
        ("claude-opus-4-6", "Anthropic list price", Price::usd(5.0, 25.0, 6.25, 0.50)),
        ("claude-sonnet-5-6", "Anthropic list price", Price::usd(2.0, 10.0, 2.5, 0.10)),
        ("claude-sonnet-5-5", "Anthropic list price", Price::usd(2.0, 10.0, 2.5, 0.10)),
        ("claude-sonnet-5", "Anthropic list price", Price::usd(2.0, 10.0, 2.5, 0.20)),
        ("claude-sonnet-4-6", "Anthropic list price", Price::usd(3.0, 15.0, 3.75, 0.30)),
        ("gpt-5.3-codex", "OpenAI list price", Price::usd(1.75, 14.0, 0.0, 0.175)),
        ("gpt-5.5", "OpenAI list price", Price::usd(5.0, 30.0, 0.0, 0.50)),
        ("gpt-5.4", "OpenAI list price", Price::usd(2.5, 15.0, 0.0, 0.25)),
        ("gpt-5.4-mini", "OpenAI list price", Price::usd(0.75, 4.5, 0.0, 0.075)),
        ("gpt-5.2", "OpenAI list price", Price::usd(1.75, 14.0, 0.0, 0.175)),
        ("gpt-5.1", "OpenAI list price", Price::usd(1.25, 10.0, 0.0, 0.125)),
        ("gpt-5.6-sol", "OpenAI list price", Price::usd(5.0, 30.0, 6.25, 0.50)),
        ("gpt-5.6-terra", "OpenAI list price", Price::usd(2.0, 12.0, 2.5, 0.20)),
        ("gpt-5.6-luna", "OpenAI list price", Price::usd(0.2, 1.2, 0.25, 0.02)),
        ("gpt-6.3-astra", "OpenAI list price", Price::usd(8.0, 40.0, 10.0, 0.40)),
        ("gpt-6.2-astra", "OpenAI list price", Price::usd(8.0, 40.0, 10.0, 0.40)),
        ("gpt-6-astra", "OpenAI list price", Price::usd(10.0, 50.0, 12.5, 1.0)),
        ("gpt-6.2-sol", "OpenAI list price", Price::usd(2.0, 10.0, 2.5, 0.10)),
        ("gpt-6.1-sol", "OpenAI list price", Price::usd(2.0, 10.0, 2.5, 0.10)),
        ("gpt-6-sol", "OpenAI list price", Price::usd(2.0, 10.0, 2.5, 0.20)),
        ("gpt-6.1-terra", "OpenAI list price", Price::usd(1.0, 5.0, 1.25, 0.05)),
        ("gpt-6-luna", "OpenAI list price", Price::usd(0.1, 0.5, 0.125, 0.01)),
    ]
}

/// Writes the built-in prices into `pricing_history` and corrects the ones an
/// earlier version stored differently. Returns the number of changed prices.
pub fn seed_builtin_prices(db: &Database) -> Result<usize> {
    let mut changed = 0;
    for (pattern, note, price) in builtin_prices() {
        changed += db.connection().execute(
            "INSERT INTO pricing_history(provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok,
                 cache_write_per_mtok, cache_read_per_mtok, currency, source, note)
             VALUES ('*', ?1, ?2, ?3, ?4, ?5, ?6, 'USD', 'builtin', ?7)
             ON CONFLICT(provider_id, model_pattern, effective_from) DO UPDATE SET
                 input_per_mtok = excluded.input_per_mtok, output_per_mtok = excluded.output_per_mtok,
                 cache_write_per_mtok = excluded.cache_write_per_mtok, cache_read_per_mtok = excluded.cache_read_per_mtok
             WHERE source = 'builtin'
               AND (input_per_mtok, output_per_mtok, cache_write_per_mtok, cache_read_per_mtok)
                <> (excluded.input_per_mtok, excluded.output_per_mtok, excluded.cache_write_per_mtok, excluded.cache_read_per_mtok)",
            params![pattern, BUILTIN_PRICE_DATE, price.input_per_mtok, price.output_per_mtok, price.cache_write_per_mtok, price.cache_read_per_mtok, note],
        )?;
    }
    Ok(changed)
}

/// Resolves the price for a model at a point in time.
///
/// Order: user-defined prices (this provider, then wildcard) → built-in
/// table. User patterns keep `contains` matching; built-in patterns must match
/// exactly (optionally with a date/`-latest` suffix, `.`/`-` equivalent), so
/// `gpt-5.5` is never priced as `gpt-5`. Returns `None` when nothing matches,
/// in which case the cost is reported as unavailable (never zero-by-accident,
/// never guessed).
pub fn resolve_price(db: &Database, provider_id: &str, model_id: &str, at: Option<&str>) -> Result<Option<ResolvedPrice>> {
    let when = at.unwrap_or(&now_utc()).to_string();
    let key = match_key(model_id);
    let bare = bare_model_name(&key).to_string();

    let mut stmt = db.connection().prepare(
        "SELECT provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok, cache_write_per_mtok,
                cache_read_per_mtok, source, note
         FROM pricing_history
         WHERE effective_from <= ?1 AND (provider_id = ?2 OR provider_id = '*')
         ORDER BY CASE WHEN source = 'user' THEN 0 ELSE 1 END,
                  CASE WHEN provider_id = ?2 THEN 0 ELSE 1 END,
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
        let user = source == "user";
        let matched = if user {
            let p = pattern.to_lowercase();
            key.contains(&p) || bare.contains(&p)
        } else {
            matches_model_pattern(&bare, &pattern)
        };
        if matched {
            return Ok(Some(ResolvedPrice {
                price,
                origin: if user { PriceOrigin::User } else { PriceOrigin::Builtin },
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

/// Adds or replaces a user-defined price. It applies to all recorded usage.
pub fn upsert_user_price(db: &Database, provider_id: &str, model_pattern: &str, price: Price) -> Result<()> {
    let model_pattern = model_pattern.trim();
    if model_pattern.is_empty() {
        // An empty name is part of every model name.
        return Err(AimError::InvalidData("the model name is empty".into()));
    }
    db.connection().execute(
        "DELETE FROM pricing_history WHERE source = 'user' AND provider_id = ?1 AND model_pattern = ?2",
        params![provider_id, model_pattern],
    )?;
    db.connection().execute(
        "INSERT INTO pricing_history(provider_id, model_pattern, effective_from, input_per_mtok, output_per_mtok,
             cache_write_per_mtok, cache_read_per_mtok, currency, source, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'USD', 'user', 'Added by user')",
        params![provider_id, model_pattern, USER_PRICE_DATE, price.input_per_mtok, price.output_per_mtok, price.cache_write_per_mtok, price.cache_read_per_mtok],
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

/// Recomputes `estimated_cost_usd` and `cost_source` for every usage record
/// without a positive reported cost, using the same rules as
/// `usage::enrich` (no estimate when the model has no price or no tokens).
/// Returns the number of records examined.
pub fn reprice_usage(db: &Database) -> Result<usize> {
    let tx = db.begin()?;
    let rows: Vec<(i64, String, String, String, i64, i64, i64, i64, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT id, provider_id, model_id, ts, input_tokens, output_tokens, cache_read_tokens,
                    cache_write_tokens, reasoning_tokens
             FROM usage_records
             WHERE COALESCE(reported_cost_usd, 0) <= 0",
        )?;
        let mapped = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row?);
        }
        out
    };
    if rows.is_empty() {
        tx.commit()?;
        return Ok(0);
    }

    // Prices are effective-dated, so cache a (provider, model) resolution only
    // when the earliest and latest usage of that model resolve to the same row.
    let mut bounds: HashMap<(String, String), (String, String)> = HashMap::new();
    for (_, provider_id, model_id, ts, ..) in &rows {
        let entry = bounds
            .entry((provider_id.clone(), model_id.clone()))
            .or_insert_with(|| (ts.clone(), ts.clone()));
        if *ts < entry.0 {
            entry.0 = ts.clone();
        }
        if *ts > entry.1 {
            entry.1 = ts.clone();
        }
    }
    let mut cache: HashMap<(String, String), Option<ResolvedPrice>> = HashMap::new();
    for ((provider_id, model_id), (min_ts, max_ts)) in &bounds {
        let earliest = resolve_price(db, provider_id.as_str(), model_id.as_str(), Some(min_ts.as_str()))?;
        let latest = resolve_price(db, provider_id.as_str(), model_id.as_str(), Some(max_ts.as_str()))?;
        let stable = match (&earliest, &latest) {
            (Some(a), Some(b)) => {
                a.matched_pattern == b.matched_pattern
                    && a.effective_from == b.effective_from
                    && a.origin == b.origin
                    && a.price == b.price
            }
            (None, None) => true,
            _ => false,
        };
        if stable {
            cache.insert((provider_id.clone(), model_id.clone()), earliest);
        }
    }

    let mut updated = 0usize;
    for (id, provider_id, model_id, ts, input, output, cache_read, cache_write, reasoning) in &rows {
        let key = (provider_id.clone(), model_id.clone());
        let resolved = match cache.get(&key) {
            Some(cached) => cached.as_ref().map(|r| r.price),
            None => resolve_price(db, provider_id, model_id, Some(ts))?.map(|r| r.price),
        };
        let tokens = TokenCounts {
            input: *input,
            output: *output,
            cache_read: *cache_read,
            cache_write: *cache_write,
            reasoning: *reasoning,
        };
        let (estimated_cost_usd, cost_source) = if tokens.is_empty() {
            (None, QuotaSource::Unavailable)
        } else if let Some(price) = resolved {
            (Some(price.cost_of(&tokens)), QuotaSource::ApiEquivalentCost)
        } else {
            (None, QuotaSource::Unavailable)
        };
        tx.execute(
            "UPDATE usage_records SET estimated_cost_usd = ?2, cost_source = ?3 WHERE id = ?1",
            params![id, estimated_cost_usd, cost_source.as_str()],
        )?;
        updated += 1;
    }
    tx.commit()?;
    Ok(updated)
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
    fn user_price_for_any_provider_sits_next_to_the_builtin_row() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let before = list_prices(&db).unwrap().len();
        upsert_user_price(&db, "*", "gpt-5.5", Price::usd(1.0, 2.0, 0.5, 0.1)).unwrap();
        upsert_user_price(&db, "*", "gpt-5.5", Price::usd(3.0, 4.0, 0.5, 0.1)).unwrap();
        let rows = list_prices(&db).unwrap();
        assert_eq!(rows.len(), before + 1, "saved again: replaced, and the built-in row is kept");
        let resolved = resolve_price(&db, "openai", "gpt-5.5", None).unwrap().unwrap();
        assert_eq!(resolved.origin, PriceOrigin::User);
        assert!((resolved.price.input_per_mtok - 3.0).abs() < 1e-9);

        let user = rows.iter().find(|r| r.source == "user").unwrap();
        delete_price(&db, user.id).unwrap();
        let resolved = resolve_price(&db, "openai", "gpt-5.5", None).unwrap().unwrap();
        assert_eq!(resolved.origin, PriceOrigin::Builtin);
        assert!((resolved.price.input_per_mtok - 5.0).abs() < 1e-9);
    }

    #[test]
    fn versions_are_not_priced_as_their_family() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let resolved = resolve_price(&db, "openai", "gpt-5.5", None).unwrap().unwrap();
        assert_eq!(resolved.matched_pattern, "gpt-5.5");
        assert!((resolved.price.output_per_mtok - 30.0).abs() < 1e-9);
        assert!(resolve_price(&db, "openai", "gpt-5.9-foo", None).unwrap().is_none());
    }

    #[test]
    fn repricing_corrects_existing_usage() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        crate::db::repo::ensure_provider(&db, "openai", "OpenAI", "api").unwrap();
        for (key, model, reported, estimated) in [
            ("a", "gpt-5.5", None, Some(1.25)),
            ("b", "gpt-5.9-foo", None, Some(1.25)),
            ("c", "gpt-5", Some(0.42), Some(0.42)),
        ] {
            let record = crate::types::UsageRecord {
                dedupe_key: key.into(),
                tool_id: crate::types::ToolId::new("codex-cli"),
                provider_id: crate::types::ProviderId::new("openai"),
                model_id: model.into(),
                model_display_name: model.into(),
                session_id: None,
                request_id: Some(key.into()),
                project: None,
                timestamp: "2026-12-25T10:00:00Z".into(),
                tokens: TokenCounts { input: 1_000_000, ..Default::default() },
                reported_cost_usd: reported,
                estimated_cost_usd: estimated,
                via_tool_id: None,
                cost_source: QuotaSource::ApiEquivalentCost,
            };
            crate::db::repo::insert_usage_record_counted(&db, &record).unwrap();
        }
        assert_eq!(reprice_usage(&db).unwrap(), 2, "a reported cost is left alone");
        let cost = |model: &str| -> Option<f64> {
            db.connection()
                .query_row("SELECT estimated_cost_usd FROM usage_records WHERE model_id = ?1", [model], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(cost("gpt-5.5"), Some(5.0));
        assert_eq!(cost("gpt-5.9-foo"), None, "no price instead of a borrowed one");
        assert_eq!(cost("gpt-5"), Some(0.42));
    }

    #[test]
    fn empty_tokens_yield_no_cost() {
        let db = Database::open_in_memory().unwrap();
        seed_builtin_prices(&db).unwrap();
        let est = estimate_cost(&db, "anthropic", "claude-opus-4-5", &TokenCounts::default(), None, None).unwrap();
        assert!(est.cost_usd.is_none());
    }

    #[test]
    fn corrected_builtin_prices_replace_the_stored_ones() {
        let db = Database::open_in_memory().unwrap();
        assert!(seed_builtin_prices(&db).unwrap() > 0);
        assert_eq!(seed_builtin_prices(&db).unwrap(), 0, "nothing to correct");
        db.connection().execute("UPDATE pricing_history SET input_per_mtok = 99 WHERE model_pattern = 'gpt-5'", []).unwrap();
        assert_eq!(seed_builtin_prices(&db).unwrap(), 1);
        let price = resolve_price(&db, "openai", "gpt-5", None).unwrap().unwrap().price;
        assert_eq!(price.input_per_mtok, 1.25);
    }

    #[test]
    fn a_price_needs_a_model_name() {
        let db = Database::open_in_memory().unwrap();
        assert!(upsert_user_price(&db, "*", "  ", Price::usd(7.0, 7.0, 7.0, 7.0)).is_err());
        upsert_user_price(&db, "*", " my-model ", Price::usd(7.0, 7.0, 7.0, 7.0)).unwrap();
        assert!(resolve_price(&db, "x", "my-model", None).unwrap().is_some());
        assert!(resolve_price(&db, "x", "other", None).unwrap().is_none());
    }
}
