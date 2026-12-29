//! `aim-cli` — headless companion to the TokenPulse desktop app.
//!
//! It uses exactly the same engine (`aim-core`) as the GUI, which makes it a
//! portable diagnostic and automation tool: scheduled tasks, scripted exports,
//! remote support, and verifying provider collection on a machine without
//! opening the dashboard.

use aim_core::db::repo::queries::{self, UsageFilter};
use aim_core::db::Database;
use aim_core::engine::Engine;
use aim_core::paths::PathEnv;
use aim_core::providers::common::http::UreqClient;
use aim_core::quota::{build_overview, Forecast};
use aim_core::security::default_secret_store;
use aim_core::settings::AppSettings;
use aim_core::usage;
use aim_core::util_time::{human_countdown, seconds_until};
use aim_core::APP_VERSION;
use std::path::PathBuf;

fn print_help() {
    println!(
        "TokenPulse CLI v{APP_VERSION}

USAGE:
    aim-cli <COMMAND> [OPTIONS]

COMMANDS:
    collect [--provider <id>] [--trigger <name>]   Run provider collection once
    status                                         Show integrations and quota windows
    report [--days <n>]                            Print a usage report
    models                                         List every model seen in usage data
    opencode [--days <n>]                          OpenCode overall / provider / model views
    sessions [--tool <id>] [--limit <n>]           List recorded sessions
    export --out <file> [--format json|csv]        Export usage records
    paths                                          Show the provider data locations we inspect
    doctor                                         Environment + database diagnostics
    db <backup <file>|restore <file>|check>        Database maintenance
    providers                                      List built-in provider integrations
    help                                           Show this help

All commands are read-only with respect to provider data: TokenPulse never
writes to Claude Code, Codex or OpenCode files or configuration."
    );
}

fn open_db(env: &PathEnv) -> Result<Database, String> {
    env.migrate_legacy_dirs().map_err(|e| format!("cannot move the data of AI Usage Monitor: {e}"))?;
    let dir = env.app_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join("tokenpulse.db");
    Database::open(&path).map_err(|e| format!("cannot open database: {e}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let env = PathEnv::from_process();

    if cmd == "help" || cmd == "--help" || cmd == "-h" {
        print_help();
        return;
    }
    if cmd == "--version" || cmd == "-V" {
        println!("aim-cli {APP_VERSION}");
        return;
    }

    let db = match open_db(&env) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    let settings = AppSettings::load(&db);
    let http = UreqClient::default();
    let secrets = default_secret_store(&env.app_data_dir());
    let engine = Engine::new(&db, settings.clone(), env.clone(), &http, secrets.as_ref());
    if let Err(e) = engine.ensure_reference_data() {
        eprintln!("warning: could not initialise reference data: {e}");
    }

    let code = match cmd {
        "collect" => cmd_collect(&engine, &args),
        "status" => cmd_status(&engine, &db),
        "report" => cmd_report(&db, &args),
        "models" => cmd_models(&db),
        "opencode" => cmd_opencode(&db, &args),
        "sessions" => cmd_sessions(&db, &args),
        "export" => cmd_export(&db, &args),
        "paths" => cmd_paths(&env, &settings),
        "doctor" => cmd_doctor(&env, &db, &settings),
        "db" => cmd_db(&db, &args),
        "providers" => cmd_providers(),
        other => {
            eprintln!("unknown command: {other}\n");
            print_help();
            2
        }
    };
    std::process::exit(code);
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn cmd_collect(engine: &Engine<'_>, args: &[String]) -> i32 {
    let trigger = arg_value(args, "--trigger").unwrap_or_else(|| "manual".into());
    if let Some(provider) = arg_value(args, "--provider") {
        match engine.collect_provider(&provider, &trigger) {
            Ok(Some((outcome, notifications))) => {
                println!(
                    "{:<16} {:<14} detected={:<5} usage+{} quota+{} ({} ms)",
                    outcome.provider_id,
                    outcome.state.as_str(),
                    outcome.detected,
                    outcome.usage_added,
                    outcome.quotas_added,
                    outcome.duration_ms
                );
                if let Some(m) = outcome.message {
                    println!("  {m}");
                }
                if let Some(e) = outcome.error {
                    println!("  error: {e}");
                }
                for n in notifications {
                    println!("  notification: {} — {}", n.title, n.body);
                }
                0
            }
            Ok(None) => {
                eprintln!("unknown provider id: {provider}");
                2
            }
            Err(e) => {
                eprintln!("collection failed: {e}");
                1
            }
        }
    } else {
        match engine.collect_all(&trigger) {
            Ok(summary) => {
                println!("Collection finished in {} ms (trigger: {})", summary.duration_ms, summary.trigger);
                for p in &summary.providers {
                    println!(
                        "  {:<16} {:<22} detected={:<5} usage+{} quota+{}",
                        p.provider_id,
                        p.state.as_str(),
                        p.detected,
                        p.usage_added,
                        p.quotas_added
                    );
                    if let Some(m) = &p.message {
                        println!("      {m}");
                    }
                    if let Some(e) = &p.error {
                        println!("      error: {e}");
                    }
                }
                println!(
                    "\nTotals: {} new usage record(s), {} new quota snapshot(s)",
                    summary.total_usage_added, summary.total_quotas_added
                );
                for n in &summary.notifications {
                    println!("notification: {} — {}", n.title, n.body);
                }
                0
            }
            Err(e) => {
                eprintln!("collection failed: {e}");
                1
            }
        }
    }
}

fn cmd_status(engine: &Engine<'_>, db: &Database) -> i32 {
    match engine.quota_overview() {
        Ok(overview) => {
            println!("Quota windows (generated {})", overview.generated_at);
            if overview.providers.is_empty() {
                println!("  no quota data collected yet — run `aim-cli collect`");
            }
            for block in &overview.providers {
                println!("\n{}{}", block.provider_name, block.plan.as_deref().map(|p| format!(" · {p}")).unwrap_or_default());
                for q in &block.quotas {
                    let value = match q.record.clamped_used() {
                        Some(used) => format!("{:>5.1}% used", used),
                        None => "  n/a      ".to_string(),
                    };
                    println!(
                        "  {:<24} {}  [{} / {}]{}",
                        q.record.label,
                        value,
                        q.record.source.as_str(),
                        q.record.availability.as_str(),
                        q.reset_countdown.as_deref().map(|c| format!("  resets in {c}")).unwrap_or_default()
                    );
                    match &q.forecast {
                        Some(Forecast::RunsOut { at }) => {
                            let left = seconds_until(at, chrono::Utc::now()).map(human_countdown).unwrap_or_default();
                            println!("      estimate: runs out in {left} at the recent pace");
                        }
                        Some(Forecast::LastsUntilReset) => {
                            println!("      estimate: lasts until the reset at the recent pace");
                        }
                        None => {}
                    }
                    if let Some(d) = &q.record.detail {
                        println!("      {d}");
                    }
                }
                if let Some(note) = &block.availability_note {
                    println!("      {note}");
                }
            }
            match queries::list_integrations(db) {
                Ok(rows) => {
                    println!("\nIntegrations:");
                    for r in rows {
                        println!(
                            "  {:<16} {:<22} {}",
                            r.provider_id,
                            r.state,
                            r.message.as_deref().unwrap_or("")
                        );
                    }
                }
                Err(e) => eprintln!("could not list integrations: {e}"),
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_report(db: &Database, args: &[String]) -> i32 {
    let days: i64 = arg_value(args, "--days").and_then(|d| d.parse().ok()).unwrap_or(7);
    let filter = queries::filter_last_days(days);
    match (
        queries::usage_totals(db, &filter),
        queries::usage_by_model(db, &filter),
        queries::usage_by_provider(db, &filter),
    ) {
        (Ok(totals), Ok(models), Ok(providers)) => {
            println!("Usage over the last {days} day(s)");
            println!(
                "  requests: {}   tokens: {} (in {} / out {} / cache read {} / cache write {})",
                totals.requests, totals.total_tokens, totals.input_tokens, totals.output_tokens, totals.cache_read_tokens, totals.cache_write_tokens
            );
            println!("  estimated API-equivalent cost: ${:.4}", totals.estimated_cost_usd);
            println!("\nBy provider:");
            for p in providers {
                println!(
                    "  {:<18} {:>7} req  {:>12} tokens  {:>3} model(s)  ${:.4}",
                    p.provider_id, p.requests, p.total_tokens, p.model_count, p.estimated_cost_usd
                );
            }
            println!("\nBy model:");
            for m in models {
                println!(
                    "  {:<40} {:<14} {:>7} req  {:>12} tokens  ${:.4}",
                    m.model_id, m.provider_id, m.requests, m.total_tokens, m.estimated_cost_usd
                );
            }
            println!("\nCosts are API-equivalent estimates from list prices, not your subscription bill.");
            0
        }
        _ => {
            eprintln!("could not read usage data");
            1
        }
    }
}

fn cmd_models(db: &Database) -> i32 {
    match usage::model_directory(db, &UsageFilter::default()) {
        Ok(models) => {
            println!("{} model(s) seen in real usage data:", models.len());
            for m in models {
                println!(
                    "  {:<38} {:<14} {:>7} req  {:>12} tokens  {}",
                    m.model_id,
                    m.provider_id,
                    m.requests,
                    m.total_tokens,
                    if m.has_price { "" } else { "(no price configured)" }
                );
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_opencode(db: &Database, args: &[String]) -> i32 {
    let days: i64 = arg_value(args, "--days").and_then(|d| d.parse().ok()).unwrap_or(30);
    let stale_after_secs = aim_core::settings::AppSettings::load(db).stale_after_secs;
    match usage::opencode_overview(db, days, stale_after_secs) {
        Ok(ov) => {
            println!("OpenCode usage — overall");
            println!(
                "  {} request(s), {} token(s), ${:.4} estimated ({} days: {} request(s))",
                ov.overall.requests, ov.overall.total_tokens, ov.overall.estimated_cost_usd, days, ov.last_7_days.requests
            );
            println!("\nProvider-wise:");
            if ov.providers.is_empty() {
                println!("  no OpenCode usage recorded yet");
            }
            for p in &ov.providers {
                println!("  {:<16} {:>7} req  {:>12} tokens  ${:.4}", p.provider_id, p.requests, p.total_tokens, p.estimated_cost_usd);
            }
            println!("\nModel-wise (each model tracked independently):");
            for m in &ov.models {
                println!(
                    "  {:<34} {:<14} {:>7} req  {:>12} tokens  ${:.4}",
                    m.model_id, m.provider_id, m.requests, m.total_tokens, m.estimated_cost_usd
                );
            }
            println!("\nSessions with more than one model:");
            for s in &ov.model_change_sessions {
                println!("  {} ({}): {}", s.session_id, s.project.clone().unwrap_or_else(|| "-".into()), s.models.join(" → "));
            }
            println!("\n{}", ov.quota_note);
            for q in ov.provider_quotas.iter().flat_map(|b| &b.quotas) {
                println!(
                    "  [{}] {} — {}",
                    q.record.provider_name,
                    q.record.label,
                    q.record.clamped_used().map(|u| format!("{u:.1}% used")).unwrap_or_else(|| "n/a".into())
                );
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_sessions(db: &Database, args: &[String]) -> i32 {
    let tool = arg_value(args, "--tool");
    let limit: i64 = arg_value(args, "--limit").and_then(|l| l.parse().ok()).unwrap_or(20);
    match queries::list_sessions(db, tool.as_deref(), limit) {
        Ok(rows) => {
            println!("{} session(s):", rows.len());
            for s in rows {
                println!(
                    "  {:<14} {:<38} {:>5} req  {:>10} tokens  models: {}",
                    s.tool_id,
                    s.session_id,
                    s.requests,
                    s.total_tokens,
                    s.models.join(", ")
                );
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_export(db: &Database, args: &[String]) -> i32 {
    let Some(out) = arg_value(args, "--out") else {
        eprintln!("--out <file> is required");
        return 2;
    };
    let format = arg_value(args, "--format").unwrap_or_else(|| "json".into());
    let filter = UsageFilter::default();
    let records = match queries::usage_by_model(db, &filter) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let result = match format.as_str() {
        "csv" => {
            let mut csv = String::from("provider,model,requests,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,estimated_cost_usd,reported_cost_usd\n");
            for r in &records {
                csv.push_str(&format!(
                    "{},{},{},{},{},{},{},{:.6},{:.6}\n",
                    r.provider_id, r.model_id, r.requests, r.input_tokens, r.output_tokens, r.cache_read_tokens, r.cache_write_tokens, r.estimated_cost_usd, r.reported_cost_usd
                ));
            }
            std::fs::write(&out, csv)
        }
        _ => {
            let json = serde_json::json!({
                "exportedAt": aim_core::util_time::now_utc(),
                "application": format!("{} {}", aim_core::APP_NAME, APP_VERSION),
                "models": records,
                "disclaimer": "Cost figures are API-equivalent estimates unless reported by the provider."
            });
            std::fs::write(&out, serde_json::to_string_pretty(&json).unwrap_or_default())
        }
    };
    match result {
        Ok(_) => {
            println!("exported {} model row(s) to {out}", records.len());
            0
        }
        Err(e) => {
            eprintln!("could not write {out}: {e}");
            1
        }
    }
}

fn cmd_paths(env: &PathEnv, settings: &AppSettings) -> i32 {
    let mut probes: Vec<(&str, PathBuf)> = vec![
        ("Claude Code config dir", env.claude_dir()),
        ("Claude Code projects", env.claude_projects_dir()),
        ("Claude Code state file", env.claude_state_file()),
        ("Codex home", env.codex_dir()),
        ("Codex sessions", env.codex_sessions_dir()),
        ("Application data", env.app_data_dir()),
        ("Application config", env.app_config_dir()),
    ];
    for (i, d) in env.opencode_dirs().into_iter().enumerate() {
        probes.push((if i == 0 { "OpenCode data dir" } else { "OpenCode data dir (alt)" }, d));
    }
    for (i, d) in env.cursor_dirs().into_iter().enumerate() {
        probes.push((if i == 0 { "Cursor data dir" } else { "Cursor data dir (alt)" }, d));
    }
    for (i, d) in env.windsurf_dirs().into_iter().enumerate() {
        probes.push((if i == 0 { "Windsurf data dir" } else { "Windsurf data dir (alt)" }, d));
    }
    println!("Provider data locations inspected by TokenPulse (read-only):");
    for (label, path) in probes {
        println!("  {:<28} {:<70} {}", label, path.display(), if path.exists() { "found" } else { "not found" });
    }
    if settings.claude_dir_override.is_some() || settings.codex_dir_override.is_some() || settings.opencode_dir_override.is_some() {
        println!("\nConfigured overrides:");
        println!("  claude:   {:?}", settings.claude_dir_override);
        println!("  codex:    {:?}", settings.codex_dir_override);
        println!("  opencode: {:?}", settings.opencode_dir_override);
    }
    0
}

fn cmd_doctor(env: &PathEnv, db: &Database, settings: &AppSettings) -> i32 {
    println!("TokenPulse {APP_VERSION} — diagnostics");
    println!("  host os:            {:?}", env.os);
    println!("  home:               {}", env.home.display());
    println!("  app data dir:       {}", env.app_data_dir().display());
    println!("  database:           {}", db.path().map(|p| p.display().to_string()).unwrap_or_else(|| "in-memory".into()));
    println!("  schema version:     {}", db.schema_version().unwrap_or(-1));
    println!("  integrity check:    {}", db.integrity_check().unwrap_or_else(|e| e.to_string()));
    println!("  refresh interval:   {}s", settings.refresh_interval_secs);
    println!("  stale after:        {}s", settings.stale_after_secs);
    println!("  usage retention:    {}", if settings.retention.usage_days == 0 { "keep forever".to_string() } else { format!("{} days", settings.retention.usage_days) });
    println!("  quota retention:    {}", if settings.retention.quota_days == 0 { "keep forever".to_string() } else { format!("{} days", settings.retention.quota_days) });
    println!("  notifications:      {}", if settings.notifications.enabled { "enabled" } else { "disabled" });
    println!("  table row counts:");
    for (t, c) in db.table_counts().unwrap_or_default() {
        println!("    {t:<28} {c}");
    }
    println!("\nRun `aim-cli paths` to see the provider locations that are inspected.");
    0
}

fn cmd_db(db: &Database, args: &[String]) -> i32 {
    match args.get(1).map(|s| s.as_str()) {
        Some("backup") => {
            let Some(dest) = args.get(2) else {
                eprintln!("usage: aim-cli db backup <file>");
                return 2;
            };
            match db.backup_to(std::path::Path::new(dest)) {
                Ok(size) => {
                    println!("backup written to {dest} ({size} bytes)");
                    0
                }
                Err(e) => {
                    eprintln!("backup failed: {e}");
                    1
                }
            }
        }
        Some("restore") => {
            let Some(src) = args.get(2) else {
                eprintln!("usage: aim-cli db restore <file>");
                return 2;
            };
            let mut db = match db.path() {
                Some(p) => match Database::open(p) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                },
                None => {
                    eprintln!("cannot restore into an in-memory database");
                    return 1;
                }
            };
            match db.restore_from(std::path::Path::new(src)) {
                Ok(_) => {
                    println!("restored from {src}");
                    0
                }
                Err(e) => {
                    eprintln!("restore failed: {e}");
                    1
                }
            }
        }
        Some("check") => {
            println!("integrity: {}", db.integrity_check().unwrap_or_else(|e| e.to_string()));
            println!("schema version: {}", db.schema_version().unwrap_or(-1));
            0
        }
        _ => {
            eprintln!("usage: aim-cli db <backup <file>|restore <file>|check>");
            2
        }
    }
}

fn cmd_providers() -> i32 {
    println!("Built-in provider integrations:");
    for adapter in aim_core::providers::registry() {
        let caps = adapter.capabilities();
        println!(
            "  {:<16} {:<34} quota={:<5} usage={:<5} sessions={:<5} models={:<5} network={}",
            adapter.id(),
            adapter.display_name(),
            caps.provider_reported_quota,
            caps.local_usage_records,
            caps.session_history,
            caps.model_breakdown,
            caps.requires_network
        );
        println!("      {}", adapter.description());
    }
    let overview = build_overview(Vec::new(), chrono::Utc::now(), 1800);
    let _ = overview;
    0
}
