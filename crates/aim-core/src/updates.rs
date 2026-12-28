//! Looks for a newer version of this app on GitHub, once a day.
//!
//! The request names no user, version or usage. Only the version number of the
//! answer is used: installing stays the choice of the user.

use crate::db::Database;
use crate::error::{AimError, Result};
use crate::providers::common::http::HttpClient;
use crate::util_time::parse_ts;
use crate::APP_VERSION;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

const LATEST_RELEASE: &str = "https://api.github.com/repos/prajwalpatil2204/AIUsageMonitor/releases/latest";
/// Where the user gets the installer.
pub const DOWNLOAD_PAGE: &str = "https://github.com/prajwalpatil2204/AIUsageMonitor/releases/latest";

const CHECK_EVERY: Duration = Duration::days(1);
/// After a failure, for example without an internet connection.
const RETRY_AFTER: Duration = Duration::hours(1);
const STATE_KEY: &str = "app.updates.v1";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct UpdateState {
    next_check_at: Option<String>,
    latest: Option<String>,
    /// The version the user was told about.
    announced: Option<String>,
}

impl UpdateState {
    fn load(db: &Database) -> UpdateState {
        let stored = db.get_setting(STATE_KEY).ok().flatten();
        stored.and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
    }

    fn save(&self, db: &Database) -> Result<()> {
        db.set_setting(STATE_KEY, &serde_json::to_string(self)?)
    }
}

/// The newer version found by the last check, if this is not already it.
pub fn available(db: &Database) -> Option<String> {
    UpdateState::load(db).latest.filter(|latest| is_newer(latest, APP_VERSION))
}

/// Asks GitHub when a day has passed. Returns a newer version only the first
/// time it is found, so the user is told about it once.
pub fn check_if_due(db: &Database, http: &dyn HttpClient, now: DateTime<Utc>) -> Result<Option<String>> {
    let mut state = UpdateState::load(db);
    // A time further away comes from a clock that was wrong.
    let waiting = |next: DateTime<Utc>| next > now && next - now <= CHECK_EVERY;
    if state.next_check_at.as_deref().and_then(parse_ts).is_some_and(waiting) {
        return Ok(None);
    }
    let latest = latest_version(http);
    let next = now + if latest.is_ok() { CHECK_EVERY } else { RETRY_AFTER };
    state.next_check_at = Some(next.to_rfc3339_opts(SecondsFormat::Secs, true));
    let mut news = None;
    if let Ok(latest) = &latest {
        state.latest = Some(latest.clone());
        if is_newer(latest, APP_VERSION) && state.announced.as_ref() != Some(latest) {
            state.announced = Some(latest.clone());
            news = Some(latest.clone());
        }
    }
    state.save(db)?;
    latest.map(|_| news)
}

fn latest_version(http: &dyn HttpClient) -> Result<String> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    // GitHub refuses requests without a user agent.
    let response = http.get(LATEST_RELEASE, &[("User-Agent", "AIUsageMonitor")])?;
    if !response.is_success() {
        return Err(AimError::HttpStatus { status: response.status, url: LATEST_RELEASE.into() });
    }
    let release: Release = serde_json::from_str(&response.body)?;
    let [major, minor, patch] = numbers(&release.tag_name)
        .ok_or_else(|| AimError::InvalidData("the newest release has no version number".into()))?;
    Ok(format!("{major}.{minor}.{patch}"))
}

fn is_newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// "v1.2.3" or "1.2.3"
fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.trim_start_matches('v').split('.').map(|part| part.parse().ok()).collect();
    parts?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::common::http::MockHttpClient;

    fn answer(status: u16, body: &str) -> MockHttpClient {
        MockHttpClient::new().with_json(LATEST_RELEASE, status, body)
    }

    fn at(time: &str) -> DateTime<Utc> {
        parse_ts(&format!("2026-12-{time}:00Z")).unwrap()
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("v2.0.0", "1.9.9"));
        assert!(!is_newer("1.2.2", "1.2.2"));
        assert!(!is_newer("1.2.1", "1.2.2"));
        for odd in ["", "1.3", "1.3.0-beta", "1.3.0.1", "latest"] {
            assert!(!is_newer(odd, "1.2.2"), "{odd}");
        }
    }

    #[test]
    fn a_new_version_is_announced_once_and_stays_available() {
        let db = Database::open_in_memory().unwrap();
        let http = answer(200, r#"{"tag_name":"v999.1.0","name":"x"}"#);
        assert_eq!(available(&db), None);
        assert_eq!(check_if_due(&db, &http, at("27T12:00")).unwrap().as_deref(), Some("999.1.0"));
        assert_eq!(check_if_due(&db, &http, at("28T11:00")).unwrap(), None);
        assert_eq!(http.request_count(), 1, "asked once a day");
        assert_eq!(check_if_due(&db, &http, at("28T12:00")).unwrap(), None);
        assert_eq!(http.request_count(), 2);
        assert_eq!(available(&db).as_deref(), Some("999.1.0"));
    }

    #[test]
    fn the_running_version_is_no_news() {
        let db = Database::open_in_memory().unwrap();
        let http = answer(200, &format!(r#"{{"tag_name":"v{APP_VERSION}"}}"#));
        assert_eq!(check_if_due(&db, &http, at("27T12:00")).unwrap(), None);
        assert_eq!(available(&db), None);
    }

    #[test]
    fn a_failed_check_is_repeated_after_an_hour() {
        let db = Database::open_in_memory().unwrap();
        for bad in [answer(403, "{}"), answer(200, "<html>"), answer(200, r#"{"tag_name":"nightly"}"#)] {
            db.set_setting(STATE_KEY, "{}").unwrap();
            assert!(check_if_due(&db, &bad, at("27T12:00")).is_err());
            assert_eq!(check_if_due(&db, &bad, at("27T12:59")).unwrap(), None);
            assert!(check_if_due(&db, &bad, at("27T13:00")).is_err());
        }
    }
}
