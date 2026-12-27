//! Runs only the Claude Code, Codex and OpenCode readers, without the app's
//! database, so their speed and memory can be compared with the Blood trial.

use aim_core::paths::PathEnv;
use aim_core::providers::common::http::UreqClient;
use aim_core::providers::{registry, CollectContext};
use aim_core::security::default_secret_store;
use aim_core::settings::AppSettings;
use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let env = PathEnv::from_process();
    let settings = AppSettings::default();
    let http = UreqClient::default();
    let secrets = default_secret_store(&env.app_data_dir());
    let cursors = BTreeMap::new();
    let mut records = 0;
    for adapter in registry() {
        if !["anthropic", "openai-codex", "opencode"].contains(&adapter.id()) {
            continue;
        }
        let ctx = CollectContext {
            env: &env,
            settings: &settings,
            config: Default::default(),
            http: &http,
            secrets: secrets.as_ref(),
            now: chrono::Utc::now(),
            cursors: &cursors,
        };
        let started = Instant::now();
        let result = adapter.collect(&ctx);
        records += result.usage.len();
        print!("{} {} us, ", adapter.id(), started.elapsed().as_micros());
    }
    println!("{records} records");
}
