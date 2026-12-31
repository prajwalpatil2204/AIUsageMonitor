//! Looks for a newer version of this app on GitHub, once a day.
//!
//! The request names no user, version or usage. Only the version number of the
//! answer is used: installing stays the choice of the user.

use crate::db::Database;
use crate::error::{AimError, Result};
use crate::providers::common::http::{HttpClient, UreqClient};
use crate::util_time::parse_ts;
use crate::APP_VERSION;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const LATEST_RELEASE: &str = "https://api.github.com/repos/prajwalpatil2204/TokenPulse/releases/latest";

/// Where the newest release is looked up. `TOKENPULSE_UPDATE_URL` replaces it, so the
/// update can be tested against a local server (see tools/update-test-server.py).
fn latest_release_url() -> String {
    std::env::var("TOKENPULSE_UPDATE_URL")
        .ok()
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| LATEST_RELEASE.to_string())
}
/// Where the user gets the installer.
pub const DOWNLOAD_PAGE: &str = "https://github.com/prajwalpatil2204/TokenPulse/releases/latest";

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
    let url = latest_release_url();
    let response = http.get(&url, &[("User-Agent", "TokenPulse")])?;
    if !response.is_success() {
        return Err(AimError::HttpStatus { status: response.status, url });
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

// ---------------------------------------------------------------------------
// The installer, downloaded in the background
// ---------------------------------------------------------------------------

/// Largest installer accepted. A bigger download is refused.
const MAX_INSTALLER_BYTES: u64 = 200 * 1024 * 1024;
/// The connection is only used for the download, so it may take longer.
const DOWNLOAD_TIMEOUT_SECS: u64 = 120;

/// The installer of the newest release, as GitHub describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    pub version: String,
    pub url: String,
    /// Lower-case hex, from the digest GitHub lists for the file.
    pub sha256: String,
}

/// Where the installer of one version stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Downloading,
    Ready(PathBuf),
    Failed,
}

/// Only the newest version is kept, so one entry is enough.
static PROGRESS: Mutex<Option<(String, Progress)>> = Mutex::new(None);

/// The version and file of an installer that can be run now.
pub fn ready_installer() -> Option<(String, PathBuf)> {
    match PROGRESS.lock().ok()?.clone()? {
        (version, Progress::Ready(path)) => Some((version, path)),
        _ => None,
    }
}

/// How far the download of `version` has got, if it was started.
pub fn progress(version: &str) -> Option<Progress> {
    let guard = PROGRESS.lock().ok()?;
    guard.as_ref().filter(|(known, _)| known == version).map(|(_, state)| state.clone())
}

fn set_progress(version: &str, state: Progress) {
    if let Ok(mut guard) = PROGRESS.lock() {
        *guard = Some((version.to_string(), state));
    }
}

pub fn installer_name(version: &str) -> String {
    format!("TokenPulse_{version}_x64-setup.exe")
}

/// Reads the newest release: its installer, and GitHub's checksum for it.
pub fn latest_installer(http: &dyn HttpClient) -> Result<Installer> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
        digest: Option<String>,
    }
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        assets: Vec<Asset>,
    }
    let url = latest_release_url();
    let response = http.get(&url, &[("User-Agent", "TokenPulse")])?;
    if !response.is_success() {
        return Err(AimError::HttpStatus { status: response.status, url });
    }
    let release: Release = serde_json::from_str(&response.body)?;
    let [major, minor, patch] = numbers(&release.tag_name)
        .ok_or_else(|| AimError::InvalidData("the newest release has no version number".into()))?;
    let version = format!("{major}.{minor}.{patch}");
    let wanted = installer_name(&version);
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == wanted)
        .ok_or_else(|| AimError::InvalidData(format!("the newest release has no {wanted}")))?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or_else(|| AimError::InvalidData("GitHub gives no checksum for the installer".into()))?;
    Ok(Installer { version, url: asset.browser_download_url, sha256: sha256.to_ascii_lowercase() })
}

/// Downloads the installer into `dir`. The file is kept only when its checksum
/// matches the one GitHub lists.
pub fn download(http: &dyn HttpClient, dir: &Path, installer: &Installer) -> Result<PathBuf> {
    let bytes = http.get_bytes(&installer.url, &[("User-Agent", "TokenPulse")], MAX_INSTALLER_BYTES)?;
    if sha256_hex(&bytes) != installer.sha256 {
        return Err(AimError::InvalidData(
            "the downloaded installer does not match GitHub's checksum, so it was not kept".into(),
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| AimError::io(dir, e))?;
    let name = installer_name(&installer.version);
    let path = dir.join(&name);
    let partial = dir.join(format!("{name}.part"));
    std::fs::write(&partial, &bytes).map_err(|e| AimError::io(&partial, e))?;
    std::fs::rename(&partial, &path).map_err(|e| AimError::io(&path, e))?;
    Ok(path)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Downloads the installer of `version` in the background. Does nothing when it
/// is already here, or when it was tried and failed (the next start tries again).
/// `changed` is called when the outcome is known.
pub fn start_download(version: &str, dir: PathBuf, changed: fn()) {
    if progress(version).is_some() {
        return;
    }
    set_progress(version, Progress::Downloading);
    let version = version.to_string();
    std::thread::spawn(move || {
        let http = UreqClient::new(DOWNLOAD_TIMEOUT_SECS);
        let outcome = latest_installer(&http).and_then(|installer| {
            if installer.version != version {
                return Err(AimError::InvalidData("a newer release came out during the download".into()));
            }
            download(&http, &dir, &installer)
        });
        match outcome {
            Ok(path) => {
                remove_other_installers(&dir, &path);
                tracing::info!(version = %version, "update downloaded");
                set_progress(&version, Progress::Ready(path));
            }
            Err(e) => {
                tracing::warn!(error = %e, "update download failed");
                set_progress(&version, Progress::Failed);
            }
        }
        changed();
    });
}

/// Removes installers and partial downloads of other versions.
fn remove_other_installers(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let file = entry.file_name();
        let file = file.to_string_lossy();
        let ours = file.starts_with("TokenPulse_") && (file.ends_with("_x64-setup.exe") || file.ends_with(".part"));
        if ours && path.as_path() != keep {
            let _ = std::fs::remove_file(&path);
        }
    }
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
    fn the_installer_of_the_newest_release_comes_with_its_checksum() {
        let body = r#"{"tag_name":"v999.1.0","assets":[{"name":"TokenPulse_999.1.0_x64-setup.exe","browser_download_url":"https://example.invalid/setup.exe","digest":"sha256:ABCDEF"}]}"#;
        let installer = latest_installer(&answer(200, body)).unwrap();
        assert_eq!(installer.version, "999.1.0");
        assert_eq!(installer.url, "https://example.invalid/setup.exe");
        assert_eq!(installer.sha256, "abcdef");
    }

    #[test]
    fn an_installer_without_a_checksum_is_not_used() {
        let body = r#"{"tag_name":"v999.1.0","assets":[{"name":"TokenPulse_999.1.0_x64-setup.exe","browser_download_url":"https://example.invalid/setup.exe"}]}"#;
        assert!(latest_installer(&answer(200, body)).is_err());
    }

    #[test]
    fn the_checksum_is_sha256() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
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
