//! Linux secret storage: an encrypted file in the application data folder.
//!
//! Every value is encrypted with ChaCha20-Poly1305 under a random 32-byte key
//! kept in `secrets.key`. Both files are readable only by the owner (mode 0600).
//! The secret's name is the associated data, so a value copied to another name
//! will not decrypt.
//!
//! Limit: anyone who can read both files as the same user can decrypt them. A
//! system keyring would be stronger, but it needs a running Secret Service.

use super::SecretStore;
use crate::error::{AimError, Result};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const NONCE_LEN: usize = 12;
const FILE_NAME: &str = "secrets.enc";
const KEY_FILE: &str = "secrets.key";

pub struct LinuxSecretStore {
    dir: PathBuf,
    key: [u8; 32],
    /// Values that decrypted, by name.
    cache: Mutex<HashMap<String, String>>,
    /// Stored values that could not be decrypted, kept as they are in the file,
    /// because they may work again later and must not be lost.
    unreadable: Mutex<HashMap<String, String>>,
}

fn err(message: impl Into<String>) -> AimError {
    AimError::Secret(message.into())
}

impl LinuxSecretStore {
    /// Opens the store in `dir`, creating the key and the folder on first use.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|e| err(format!("cannot create {}: {e}", dir.display())))?;
        let key = load_or_create_key(&dir.join(KEY_FILE))?;
        let store = LinuxSecretStore {
            dir: dir.to_path_buf(),
            key,
            cache: Mutex::default(),
            unreadable: Mutex::default(),
        };
        store.load()?;
        Ok(store)
    }

    fn file(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn load(&self) -> Result<()> {
        let Ok(raw) = std::fs::read_to_string(self.file()) else { return Ok(()) };
        let map: HashMap<String, String> = match serde_json::from_str(&raw) {
            Ok(map) => map,
            Err(_) => {
                // Keep the damaged file for inspection, then start empty.
                let kept = self.dir.join("secrets.damaged");
                tracing::warn!(kept = %kept.display(), "the file with the saved keys is damaged");
                let _ = std::fs::copy(self.file(), kept);
                return Ok(());
            }
        };
        let (Ok(mut cache), Ok(mut unreadable)) = (self.cache.lock(), self.unreadable.lock()) else {
            return Ok(());
        };
        for (name, stored) in map {
            match self.decrypt(&name, &stored) {
                Some(plain) => {
                    cache.insert(name, plain);
                }
                None => {
                    unreadable.insert(name, stored);
                }
            }
        }
        Ok(())
    }

    fn encrypt(&self, name: &str, plain: &str) -> Result<String> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|e| err(format!("no random numbers: {e}")))?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.key));
        let body = cipher
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain.as_bytes(), aad: name.as_bytes() })
            .map_err(|_| err("encryption failed"))?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        Ok(B64.encode(out))
    }

    fn decrypt(&self, name: &str, stored: &str) -> Option<String> {
        let bytes = B64.decode(stored).ok()?;
        if bytes.len() < NONCE_LEN {
            return None;
        }
        let (nonce, body) = bytes.split_at(NONCE_LEN);
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.key));
        let plain = cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: body, aad: name.as_bytes() }).ok()?;
        String::from_utf8(plain).ok()
    }

    /// Writes all values to disk. The file is replaced in one step, so a crash
    /// leaves either the old or the new contents.
    fn persist(&self) -> Result<()> {
        let mut map = HashMap::new();
        {
            let cache = self.cache.lock().map_err(|_| err("secret store lock poisoned"))?;
            for (name, plain) in cache.iter() {
                map.insert(name.clone(), self.encrypt(name, plain)?);
            }
        }
        {
            let unreadable = self.unreadable.lock().map_err(|_| err("secret store lock poisoned"))?;
            for (name, stored) in unreadable.iter() {
                map.entry(name.clone()).or_insert_with(|| stored.clone());
            }
        }
        let json = serde_json::to_string(&map)?;
        let tmp = self.dir.join("secrets.enc.tmp");
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| err(format!("cannot write the secret file: {e}")))?;
            f.write_all(json.as_bytes()).map_err(|e| err(format!("cannot write the secret file: {e}")))?;
            f.sync_all().map_err(|e| err(format!("cannot save the secret file: {e}")))?;
        }
        std::fs::rename(&tmp, self.file()).map_err(|e| err(format!("cannot replace the secret file: {e}")))
    }
}

fn load_or_create_key(path: &Path) -> Result<[u8; 32]> {
    if let Ok(text) = std::fs::read_to_string(path) {
        let bytes = B64.decode(text.trim()).map_err(|_| err("the key file is damaged"))?;
        return bytes.try_into().map_err(|_| err("the key file has the wrong length"));
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| err(format!("no random numbers: {e}")))?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| err(format!("cannot create the key file: {e}")))?;
    f.write_all(B64.encode(key).as_bytes()).map_err(|e| err(format!("cannot write the key file: {e}")))?;
    Ok(key)
}

impl SecretStore for LinuxSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let cache = self.cache.lock().map_err(|_| err("secret store lock poisoned"))?;
        Ok(cache.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        {
            let mut cache = self.cache.lock().map_err(|_| err("secret store lock poisoned"))?;
            cache.insert(key.to_string(), value.to_string());
        }
        if let Ok(mut unreadable) = self.unreadable.lock() {
            unreadable.remove(key);
        }
        self.persist()
    }

    fn delete(&self, key: &str) -> Result<()> {
        {
            let mut cache = self.cache.lock().map_err(|_| err("secret store lock poisoned"))?;
            cache.remove(key);
        }
        if let Ok(mut unreadable) = self.unreadable.lock() {
            unreadable.remove(key);
        }
        self.persist()
    }

    fn description(&self) -> String {
        "Encrypted file in the application data folder (Linux)".into()
    }

    fn persistent(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn values_survive_a_restart_and_are_not_plain_text() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = LinuxSecretStore::open(dir.path()).unwrap();
            store.set("tokenpulse/openai", "sk-test-secret-123").unwrap();
        }
        let raw = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(!raw.contains("sk-test-secret-123"), "the value must not be stored in plain text");
        let store = LinuxSecretStore::open(dir.path()).unwrap();
        assert_eq!(store.get("tokenpulse/openai").unwrap().as_deref(), Some("sk-test-secret-123"));
        assert!(store.persistent());
    }

    #[test]
    fn key_and_secret_files_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = LinuxSecretStore::open(dir.path()).unwrap();
        store.set("a", "b").unwrap();
        for file in [KEY_FILE, FILE_NAME] {
            let mode = std::fs::metadata(dir.path().join(file)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{file} must be readable only by its owner");
        }
    }

    #[test]
    fn a_value_moved_to_another_name_does_not_decrypt() {
        let dir = tempfile::tempdir().unwrap();
        let store = LinuxSecretStore::open(dir.path()).unwrap();
        store.set("first", "one").unwrap();
        let stored = store.encrypt("first", "one").unwrap();
        assert!(store.decrypt("second", &stored).is_none());
        assert_eq!(store.decrypt("first", &stored).as_deref(), Some("one"));
    }

    #[test]
    fn delete_removes_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let store = LinuxSecretStore::open(dir.path()).unwrap();
        store.set("k", "v").unwrap();
        store.delete("k").unwrap();
        drop(store);
        let store = LinuxSecretStore::open(dir.path()).unwrap();
        assert_eq!(store.get("k").unwrap(), None);
    }

    #[test]
    fn a_value_that_cannot_be_decrypted_is_kept_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = LinuxSecretStore::open(dir.path()).unwrap();
            store.set("keep", "me").unwrap();
        }
        // Replace the key: the stored value can no longer be decrypted.
        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        {
            let store = LinuxSecretStore::open(dir.path()).unwrap();
            assert_eq!(store.get("keep").unwrap(), None);
            store.set("other", "x").unwrap();
        }
        let raw = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(raw.contains("\"keep\""), "the unreadable value must stay in the file");
    }
}
