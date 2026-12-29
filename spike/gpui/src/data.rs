//! Reads TokenPulse's own database through aim-core, the same calls the Slint
//! app's backend makes. Opened read-only, so the running app is not disturbed.
//! Numbers are turned into display strings here so the UI stays simple.

use aim_core::db::Database;
use aim_core::db::repo::queries::{self, ProviderUsageRow, UsageFilter};
use aim_core::paths::PathEnv;
use aim_core::quota::{self, EvaluatedQuota};
use aim_core::settings::AppSettings;
use aim_core::types::Availability;
use aim_core::usage::{self, DashboardSummary};
use chrono::{Duration, SecondsFormat, Utc};

#[derive(Default)]
pub struct Snapshot {
    /// Set when the database could not be opened, e.g. before the first collection.
    pub error: Option<String>,
    pub loaded_at: String,
    pub summary: Option<DashboardSummary>,
    pub providers: Vec<ProviderView>,
    pub limits: Vec<LimitView>,
    pub models: Vec<ModelView>,
    pub sessions: Vec<SessionView>,
    /// Daily total tokens for the last 30 days, in millions.
    pub series30: Vec<f32>,
    /// (name, "tokens · cost") for the last 30 days.
    pub by_provider: Vec<(String, String)>,
    /// (project, tokens) for the last 30 days.
    pub projects: Vec<(String, String)>,
    /// OpenCode totals for the last 30 days: (tokens, cost, requests).
    pub opencode: Option<(String, String, String)>,
    pub refresh_secs: u64,
    pub start_with_windows: bool,
    pub data_dir: String,
}

pub struct ProviderView {
    pub id: String,
    pub name: String,
    pub state: String,
    pub last: String,
    pub tokens7: String,
    pub requests7: String,
    pub cost7: String,
}

pub struct LimitView {
    pub provider_id: String,
    pub title: String,
    pub value: String,
    pub detail: String,
    pub fraction: f32,
}

pub struct ModelView {
    pub name: String,
    pub tool: String,
    pub input: f32,
    pub output: f32,
    pub cache: f32,
    pub tokens: f32,
    pub cost: f64,
}

pub struct SessionView {
    pub title: String,
    pub tool: String,
    pub project: String,
    pub when: String,
    pub tokens: String,
    pub models: String,
    pub cost: String,
}

pub fn load() -> Snapshot {
    let env = PathEnv::from_process();
    let data_dir = env.app_data_dir();
    let mut snap = Snapshot {
        loaded_at: chrono::Local::now().format("%H:%M:%S").to_string(),
        data_dir: data_dir.display().to_string(),
        ..Default::default()
    };
    let path = data_dir.join("tokenpulse.db");
    let db = match Database::open_read_only(&path) {
        Ok(db) => db,
        Err(e) => {
            snap.error = Some(format!("Could not open the TokenPulse database ({}): {e}", path.display()));
            return snap;
        }
    };

    let now = Utc::now();
    let settings = AppSettings::load(&db);
    snap.refresh_secs = settings.refresh_interval_secs;
    snap.start_with_windows = settings.start_with_windows;

    let summary = usage::dashboard_summary(&db).ok();
    let providers7: &[ProviderUsageRow] = summary.as_ref().map(|s| s.providers_7d.as_slice()).unwrap_or(&[]);

    let integrations = queries::list_integrations(&db).unwrap_or_default();
    snap.providers = integrations
        .iter()
        .map(|i| {
            let row7 = providers7.iter().find(|r| r.provider_id == i.provider_id);
            ProviderView {
                id: i.provider_id.clone(),
                name: i.display_name.clone(),
                state: i.state.clone(),
                last: i.last_success_at.as_deref().map(short_time).unwrap_or_else(|| "never".into()),
                tokens7: row7.map(|r| fmt_tokens(r.total_tokens)).unwrap_or_else(|| "—".into()),
                requests7: row7.map(|r| r.requests.to_string()).unwrap_or_else(|| "—".into()),
                cost7: row7.map(|r| fmt_cost(r.estimated_cost_usd)).unwrap_or_else(|| "—".into()),
            }
        })
        .collect();

    snap.limits = queries::latest_quotas(&db)
        .unwrap_or_default()
        .into_iter()
        .map(|q| quota::evaluate_record(q, now, settings.stale_after_secs))
        .map(|q| limit_view(&q))
        .collect();

    snap.models = usage::model_directory(&db, &UsageFilter::default())
        .unwrap_or_default()
        .into_iter()
        .map(|m| ModelView {
            tokens: m.total_tokens as f32 / 1e6,
            input: m.input_tokens as f32 / 1e6,
            output: m.output_tokens as f32 / 1e6,
            cache: m.cache_read_tokens as f32 / 1e6,
            cost: m.estimated_cost_usd,
            name: m.display_name,
            tool: m.provider_display_name,
        })
        .collect();

    snap.sessions = queries::list_sessions(&db, None, 50)
        .unwrap_or_default()
        .into_iter()
        // A continued session starts as a copy with no requests; hide it, as the app does.
        .filter(|s| s.requests > 0)
        .map(|s| SessionView {
            title: s.title.clone().unwrap_or_else(|| "Untitled session".into()),
            tool: s.tool_name.clone(),
            project: s.project.clone().unwrap_or_else(|| "no project".into()),
            when: s.last_activity_at.as_deref().or(s.started_at.as_deref()).map(short_time).unwrap_or_default(),
            tokens: fmt_tokens(s.total_tokens),
            models: if s.models.is_empty() { "—".into() } else { s.models.join(", ") },
            cost: fmt_cost(s.estimated_cost_usd),
        })
        .collect();

    let filter30 = UsageFilter { from: Some(days_ago(30)), ..Default::default() };
    snap.series30 = queries::usage_series(&db, &filter30, "day")
        .unwrap_or_default()
        .iter()
        .map(|p| p.total_tokens as f32 / 1e6)
        .collect();

    let by_provider = queries::usage_by_provider(&db, &filter30).unwrap_or_default();
    snap.opencode = by_provider
        .iter()
        .find(|r| r.provider_id == "opencode")
        .map(|r| (fmt_tokens(r.total_tokens), fmt_cost(r.estimated_cost_usd), r.requests.to_string()));
    snap.by_provider = by_provider
        .iter()
        .map(|r| (r.display_name.clone(), format!("{} · {}", fmt_tokens(r.total_tokens), fmt_cost(r.estimated_cost_usd))))
        .collect();

    snap.projects = queries::usage_by_project(&db, &filter30)
        .unwrap_or_default()
        .into_iter()
        .map(|p| (p.project.unwrap_or_else(|| "no project".into()), fmt_tokens(p.totals.total_tokens)))
        .collect();

    snap.summary = summary;
    snap
}

fn limit_view(q: &EvaluatedQuota) -> LimitView {
    // After a reset the last reading says nothing about the new period.
    let reset = q.record.availability == Availability::Reset;
    let known = !reset && q.record.availability != Availability::Unavailable;
    let used = q.record.used_percent.filter(|_| known);
    LimitView {
        provider_id: q.record.provider_id.as_str().to_string(),
        title: format!("{} · {}", q.record.provider_name, q.record.label),
        value: used.map(|u| format!("{:.0}%", u)).unwrap_or_else(|| "—".into()),
        detail: match &q.reset_countdown {
            _ if reset => "Reset, no new reading".into(),
            _ if !known => "Not available".into(),
            Some(c) => format!("Resets in {c}"),
            None => "Reset time not reported".into(),
        },
        fraction: used.map(|u| (u / 100.0).clamp(0.0, 1.0) as f32).unwrap_or(0.0),
    }
}

fn days_ago(days: i64) -> String {
    (Utc::now() - Duration::days(days)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// "2026-12-29T10:14:00Z" -> "2026-12-29 10:14"
fn short_time(t: &str) -> String {
    t.get(..16).unwrap_or(t).replace('T', " ")
}

pub fn fmt_tokens(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.0}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

pub fn fmt_cost(v: f64) -> String {
    format!("${:.2}", v)
}
