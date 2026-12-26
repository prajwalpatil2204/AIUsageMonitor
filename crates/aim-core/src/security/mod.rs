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
//! * [`redact`] and [`redact_json`] are used by the logging layer so that even
//!   accidental logging of a config blob cannot leak a credential.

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
    #[cfg(not(windows))]
    {
        let _ = app_data_dir;
        Box::new(MemorySecretStore::new())
    }
}

/// Reference key used in the database for a provider's credential.
pub fn secret_ref_for(provider_id: &str) -> String {
    format!("ai-usage-monitor/{provider_id}")
}

#[cfg(windows)]
pub mod windows_dpapi {
    //! DPAPI-backed secret storage (user scope).

    use super::*;
    use crate::error::AimError;
    use std::path::PathBuf;

    pub struct DpapiSecretStore {
        path: PathBuf,
        cache: Mutex<HashMap<String, String>>,
    }

    impl DpapiSecretStore {
        pub fn new(path: PathBuf) -> Self {
            let store = DpapiSecretStore { path, cache: Mutex::new(HashMap::new()) };
            store.load();
            store
        }

        fn load(&self) {
            let Ok(raw) = std::fs::read_to_string(&self.path) else { return };
            let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&raw) else { return };
            let mut decrypted = HashMap::new();
            for (k, v) in map {
                if let Some(plain) = unprotect(&v) {
                    decrypted.insert(k, plain);
                }
            }
            if let Ok(mut c) = self.cache.lock() {
                *c = decrypted;
            }
        }

        fn persist(&self) -> Result<()> {
            let snapshot = match self.cache.lock() {
                Ok(c) => c.clone(),
                Err(_) => return Err(AimError::Secret("secret store lock poisoned".into())),
            };
            let mut encrypted: HashMap<String, String> = HashMap::new();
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
        use windows::Win32::Foundation::LocalFree;

        let bytes = value.as_bytes();
        let in_blob = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        unsafe {
            CryptProtectData(&in_blob, None, None, None, None, 0, &mut out_blob)
                .map_err(|e| AimError::Secret(format!("DPAPI encrypt failed: {e}")))?;
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let encoded = crate::providers::common::http::base64_encode(slice);
            LocalFree(windows::Win32::Foundation::HLOCAL(out_blob.pbData as *mut core::ffi::c_void));
            Ok(encoded)
        }
    }

    /// Decrypts base64 DPAPI ciphertext.
    pub fn unprotect(encoded: &str) -> Option<String> {
        use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
        use windows::Win32::Foundation::LocalFree;

        let bytes = base64_decode(encoded)?;
        let in_blob = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        unsafe {
            CryptUnprotectData(&in_blob, None, None, None, None, 0, &mut out_blob).ok()?;
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let s = String::from_utf8_lossy(slice).to_string();
            LocalFree(windows::Win32::Foundation::HLOCAL(out_blob.pbData as *mut core::ffi::c_void));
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

/// Redacts credential-looking fields inside a JSON string.
pub fn redact_json(input: &str) -> String {
    const FIELDS: [&str; 8] = ["apiKey", "api_key", "token", "accessToken", "apiToken", "password", "secret", "authorization"];
    let mut out = input.to_string();
    for field in FIELDS {
        let pattern = format!("\"{field}\"");
        let mut search_from = 0usize;
        while let Some(found) = out[search_from..].find(&pattern) {
            let absolute = search_from + found;
            let after = absolute + pattern.len();
            if let Some(colon) = out[after..].find(':') {
                let value_start = after + colon + 1;
                if let Some(q1) = out[value_start..].find('"') {
                    let s = value_start + q1 + 1;
                    if let Some(q2) = out[s..].find('"') {
                        out.replace_range(s..s + q2, "***");
                        search_from = s + 3;
                        continue;
                    }
                }
            }
            search_from = after;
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

    #[test]
    fn redacts_bearer_tokens() {
        assert_eq!(redact("Authorization: Bearer abc123"), "Authorization: Bearer ***");
        assert_eq!(redact("key sk-abcdefghij more"), "key sk-*** more");
        assert_eq!(redact("no secrets here"), "no secrets here");
    }

    #[test]
    fn redacts_json_credentials() {
        let input = r#"{"apiKey":"sk-secret","username":"alice"}"#;
        let out = redact_json(input);
        assert!(out.contains("\"apiKey\":\"***\""));
        assert!(out.contains("\"username\":\"alice\""));
        assert!(!out.contains("sk-secret"));
    }

    #[test]
    fn secret_refs_are_stable_and_non_secret() {
        assert_eq!(secret_ref_for("openrouter"), "ai-usage-monitor/openrouter");
    }
}
