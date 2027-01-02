//! Secret handling.
//!
//! Rules implemented here:
//! * API keys are **never** stored in SQLite, configuration JSON, logs or
//!   exports. The database only stores a `secret_ref` (a lookup key).
//! * On Windows, secrets are encrypted with **DPAPI** (user scope) and stored
//!   in the application data directory; only the owning Windows account can
//!   decrypt them.
//! * On other platforms (development/CI) an in-memory store is used, so nothing
//!   is ever written to disk in plaintext.
//! * [`redact`] is used by the logging layer so that even an accidentally logged
//!   header or URL cannot leak a credential.

use crate::error::Result;
use std::collections::HashMap;
use std::sync::Mutex;

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
    /// Human description shown in Settings → Security.
    fn description(&self) -> String;
    /// True when secrets survive an application restart.
    fn persistent(&self) -> bool;
}

/// Non-persistent store used on non-Windows hosts and in tests.
#[derive(Default)]
pub struct MemorySecretStore {
    inner: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.inner.lock().ok().and_then(|m| m.get(key).cloned()))
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        if let Ok(mut m) = self.inner.lock() {
            m.insert(key.to_string(), value.to_string());
        }
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        if let Ok(mut m) = self.inner.lock() {
            m.remove(key);
        }
        Ok(())
    }
    fn description(&self) -> String {
        "In-memory (development host — secrets are not persisted)".into()
    }
    fn persistent(&self) -> bool {
        false
    }
}

/// Creates the platform-appropriate secret store.
pub fn default_secret_store(app_data_dir: &std::path::Path) -> Box<dyn SecretStore> {
    #[cfg(windows)]
    {
        Box::new(windows_dpapi::DpapiSecretStore::new(app_data_dir.join("secrets.dpapi")))
    }
    #[cfg(unix)]
    {
        // The desktop keyring when one is running and unlocked; the encrypted file
        // otherwise, and always as the fallback.
        let primary = linux_keyring::KeyringStore::open().ok().map(|k| Box::new(k) as Box<dyn SecretStore>);
        let fallback = match linux_file::LinuxSecretStore::open(&app_data_dir.join("secrets")) {
            Ok(store) => Some(Box::new(store) as Box<dyn SecretStore>),
            Err(e) => {
                tracing::error!(error = %e, "the encrypted secret file could not be opened");
                None
            }
        };
        if primary.is_none() && fallback.is_none() {
            // Without either, the keys would be lost on exit, so say so.
            tracing::error!("no secret store could be opened; keys last this session only");
            return Box::new(MemorySecretStore::new());
        }
        if primary.is_none() {
            tracing::info!("no unlocked desktop keyring; saved keys use the encrypted file");
        }
        Box::new(linux_keyring::LayeredStore::new(primary, fallback))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = app_data_dir;
        Box::new(MemorySecretStore::new())
    }
}

/// Saved keys used to be stored under the pre-rename prefix "ai-usage-monitor/".
/// Moves each one to the current name, once, and removes the old entry.
/// Returns how many keys were moved.
pub fn migrate_legacy_secret_refs(store: &dyn SecretStore) -> crate::error::Result<usize> {
    let mut ids: Vec<&'static str> = crate::providers::registry().iter().map(|a| a.id()).collect();
    ids.push(crate::types::ProviderId::CUSTOM);
    let mut moved = 0;
    for id in ids {
        let old = format!("ai-usage-monitor/{id}");
        if let Some(value) = store.get(&old)? {
            let new = secret_ref_for(id);
            if store.get(&new)?.is_none() {
                store.set(&new, &value)?;
                moved += 1;
            }
            store.delete(&old)?;
        }
    }
    Ok(moved)
}

/// Reference key used in the database for a provider's credential.
pub fn secret_ref_for(provider_id: &str) -> String {
    format!("tokenpulse/{provider_id}")
}

#[cfg(unix)]
pub mod linux_file;
#[cfg(unix)]
pub mod linux_keyring;

#[cfg(windows)]
pub mod windows_dpapi {
    //! DPAPI-backed secret storage (user scope).

    use super::*;
    use crate::error::AimError;
    use std::path::PathBuf;

    pub struct DpapiSecretStore {
        path: PathBuf,
        cache: Mutex<HashMap<String, String>>,
        /// Entries Windows could not decrypt, as they are in the file. They are
        /// kept, because it may work again later.
        unreadable: Mutex<HashMap<String, String>>,
    }

    impl DpapiSecretStore {
        pub fn new(path: PathBuf) -> Self {
            let store = DpapiSecretStore { path, cache: Mutex::default(), unreadable: Mutex::default() };
            store.load();
            store
        }

        fn load(&self) {
            let Ok(raw) = std::fs::read_to_string(&self.path) else { return };
            let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&raw) else {
                // The next saved key writes the file again, so keep this one.
                let kept = self.path.with_extension("damaged");
                tracing::warn!(kept = %kept.display(), "the file with the saved keys is damaged");
                let _ = std::fs::copy(&self.path, kept);
                return;
            };
            let (Ok(mut cache), Ok(mut unreadable)) = (self.cache.lock(), self.unreadable.lock()) else { return };
            for (k, v) in map {
                match unprotect(&v) {
                    Some(plain) => {
                        cache.insert(k, plain);
                    }
                    None => {
                        tracing::warn!(key = %k, "Windows could not decrypt a saved key; enter it again");
                        unreadable.insert(k, v);
                    }
                }
            }
        }

        fn persist(&self) -> Result<()> {
            let snapshot = match self.cache.lock() {
                Ok(c) => c.clone(),
                Err(_) => return Err(AimError::Secret("secret store lock poisoned".into())),
            };
            let mut encrypted = self.unreadable.lock().map(|u| u.clone()).unwrap_or_default();
            for (k, v) in snapshot {
                encrypted.insert(k, protect(&v)?);
            }
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| AimError::io(parent.to_path_buf(), e))?;
            }
            let json = serde_json::to_string(&encrypted)?;
            std::fs::write(&self.path, json).map_err(|e| AimError::io(self.path.clone(), e))?;
            Ok(())
        }
    }

    impl SecretStore for DpapiSecretStore {
        fn get(&self, key: &str) -> Result<Option<String>> {
            Ok(self.cache.lock().ok().and_then(|c| c.get(key).cloned()))
        }
        fn set(&self, key: &str, value: &str) -> Result<()> {
            if let Ok(mut c) = self.cache.lock() {
                c.insert(key.to_string(), value.to_string());
            }
            self.persist()
        }
        fn delete(&self, key: &str) -> Result<()> {
            if let Ok(mut c) = self.cache.lock() {
                c.remove(key);
            }
            if let Ok(mut u) = self.unreadable.lock() {
                u.remove(key);
            }
            self.persist()
        }
        fn description(&self) -> String {
            "Windows DPAPI (user scope) encrypted store".into()
        }
        fn persistent(&self) -> bool {
            true
        }
    }

    /// Encrypts `value` with DPAPI and returns base64 ciphertext.
    pub fn protect(value: &str) -> Result<String> {
        use windows::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
        use windows::Win32::Foundation::{LocalFree, HLOCAL};

        let bytes = value.as_bytes();
        let in_blob = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        unsafe {
            CryptProtectData(&in_blob, None, None, None, None, 0, &mut out_blob)
                .map_err(|e| AimError::Secret(format!("DPAPI encrypt failed: {e}")))?;
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let encoded = crate::providers::common::http::base64_encode(slice);
            LocalFree(Some(HLOCAL(out_blob.pbData as *mut core::ffi::c_void)));
            Ok(encoded)
        }
    }

    /// Decrypts base64 DPAPI ciphertext.
    pub fn unprotect(encoded: &str) -> Option<String> {
        use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
        use windows::Win32::Foundation::{LocalFree, HLOCAL};

        let bytes = base64_decode(encoded)?;
        let in_blob = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        unsafe {
            CryptUnprotectData(&in_blob, None, None, None, None, 0, &mut out_blob).ok()?;
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let s = String::from_utf8_lossy(slice).to_string();
            LocalFree(Some(HLOCAL(out_blob.pbData as *mut core::ffi::c_void)));
            Some(s)
        }
    }

    pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
        fn val(c: u8) -> Option<u32> {
            match c {
                b'A'..=b'Z' => Some((c - b'A') as u32),
                b'a'..=b'z' => Some((c - b'a' + 26) as u32),
                b'0'..=b'9' => Some((c - b'0' + 52) as u32),
                b'+' => Some(62),
                b'/' => Some(63),
                _ => None,
            }
        }
        let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=').collect();
        let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
        for chunk in cleaned.chunks(4) {
            let mut n = 0u32;
            for (i, b) in chunk.iter().enumerate() {
                n |= val(*b)? << (18 - 6 * i);
            }
            out.push((n >> 16) as u8);
            if chunk.len() > 2 {
                out.push((n >> 8) as u8);
            }
            if chunk.len() > 3 {
                out.push(n as u8);
            }
        }
        Some(out)
    }
}

/// Redacts anything that looks like a credential inside a free-form string.
pub fn redact(input: &str) -> String {
    let mut out = input.to_string();
    for marker in ["sk-", "sk_", "ghp_", "gho_", "github_pat_", "Bearer ", "bearer ", "api_key=", "token=", "key="] {
        // Scan left to right, advancing past each replacement. Searching from
        // a fixed point would loop forever: the `***` we insert never matches
        // the terminator set, so `find(marker)` would hit the same spot again.
        let mut search_from = 0usize;
        while search_from < out.len() {
            let Some(rel) = out[search_from..].find(marker) else { break };
            let pos = search_from + rel;
            let start = pos + marker.len();
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == '&')
                .map(|i| start + i)
                .unwrap_or(out.len());
            if end <= start {
                // Marker at the very end with nothing after it — skip past it.
                search_from = start;
                continue;
            }
            out.replace_range(start..end, "***");
            search_from = start + 3; // just past the inserted `***`
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip() {
        let s = MemorySecretStore::new();
        assert_eq!(s.get("k").unwrap(), None);
        s.set("k", "secret").unwrap();
        assert_eq!(s.get("k").unwrap().as_deref(), Some("secret"));
        s.delete("k").unwrap();
        assert_eq!(s.get("k").unwrap(), None);
        assert!(!s.persistent());
    }

    #[cfg(windows)]
    #[test]
    fn saved_keys_are_encrypted_and_can_be_read_back() {
        use windows_dpapi::DpapiSecretStore;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.dpapi");
        let store = DpapiSecretStore::new(path.clone());
        store.set("a", "plain-text-key").unwrap();
        store.set("b", "schl\u{fc}ssel").unwrap();

        let file = std::fs::read_to_string(&path).unwrap();
        assert!(!file.contains("plain-text-key"));

        // A new store reads the file, as after a restart of the app.
        let reopened = DpapiSecretStore::new(path.clone());
        assert_eq!(reopened.get("a").unwrap().as_deref(), Some("plain-text-key"));
        assert_eq!(reopened.get("b").unwrap().as_deref(), Some("schl\u{fc}ssel"));

        reopened.delete("a").unwrap();
        let reopened = DpapiSecretStore::new(path);
        assert_eq!(reopened.get("a").unwrap(), None);
        assert_eq!(reopened.get("b").unwrap().as_deref(), Some("schl\u{fc}ssel"));
    }

    #[cfg(windows)]
    #[test]
    fn a_key_that_cannot_be_decrypted_stays_in_the_file() {
        use windows_dpapi::DpapiSecretStore;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.dpapi");
        std::fs::write(&path, r#"{"a":"AAAA","b":"BBBB"}"#).unwrap();
        let store = DpapiSecretStore::new(path.clone());
        assert_eq!(store.get("a").unwrap(), None);
        store.set("c", "new").unwrap();
        let file = || serde_json::from_str::<HashMap<String, String>>(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file()["a"], "AAAA");
        store.set("a", "entered again").unwrap();
        store.delete("b").unwrap();
        assert_ne!(file()["a"], "AAAA");
        assert!(!file().contains_key("b"));
        assert_eq!(DpapiSecretStore::new(path.clone()).get("a").unwrap().as_deref(), Some("entered again"));
    }

    #[test]
    fn saved_keys_move_to_the_new_names_once() {
        let store = MemorySecretStore::new();
        store.set("ai-usage-monitor/openrouter", "old").unwrap();
        store.set("ai-usage-monitor/cursor", "old").unwrap();
        store.set("tokenpulse/cursor", "current").unwrap();
        assert_eq!(migrate_legacy_secret_refs(&store).unwrap(), 1);
        assert_eq!(store.get("tokenpulse/openrouter").unwrap().as_deref(), Some("old"));
        assert_eq!(store.get("tokenpulse/cursor").unwrap().as_deref(), Some("current"));
        assert_eq!(store.get("ai-usage-monitor/openrouter").unwrap(), None);
        assert_eq!(migrate_legacy_secret_refs(&store).unwrap(), 0);
    }

    #[test]
    fn redacts_bearer_tokens() {
        assert_eq!(redact("Authorization: Bearer abc123"), "Authorization: Bearer ***");
        assert_eq!(redact("key sk-abcdefghij more"), "key sk-*** more");
        assert_eq!(redact("no secrets here"), "no secrets here");
    }

    #[test]
    fn secret_refs_are_stable_and_non_secret() {
        assert_eq!(secret_ref_for("openrouter"), "tokenpulse/openrouter");
    }
}
