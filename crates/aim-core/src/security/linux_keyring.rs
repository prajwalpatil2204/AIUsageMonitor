//! Linux: saved keys in the desktop keyring (the Secret Service API).
//!
//! GNOME Keyring, KWallet (KDE Plasma) and KeePassXC all provide this API. The
//! keys are then locked with the login password and unlocked with the session.
//! When no keyring is running or it is locked, the encrypted file is used instead
//! (see [`LayeredStore`]).

use super::SecretStore;
use crate::error::{AimError, Result};
use secret_service::blocking::SecretService;
use secret_service::EncryptionType;
use std::collections::HashMap;

const ATTR_APP: &str = "application";
const ATTR_NAME: &str = "name";
const APP: &str = "tokenpulse";

fn keyring_error(e: impl std::fmt::Display) -> AimError {
    AimError::Secret(format!("desktop keyring: {e}"))
}

/// The desktop keyring. It never asks the user to unlock it: a locked keyring
/// counts as not available, and the encrypted file is used.
pub struct KeyringStore;

impl KeyringStore {
    /// Opens the keyring if one is running and unlocked.
    pub fn open() -> Result<Self> {
        let service = SecretService::connect(EncryptionType::Dh).map_err(keyring_error)?;
        let collection = service.get_default_collection().map_err(keyring_error)?;
        if collection.is_locked().map_err(keyring_error)? {
            return Err(AimError::Secret("desktop keyring: it is locked".into()));
        }
        Ok(KeyringStore)
    }

    fn attributes(key: &str) -> HashMap<&str, &str> {
        HashMap::from([(ATTR_APP, APP), (ATTR_NAME, key)])
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let service = SecretService::connect(EncryptionType::Dh).map_err(keyring_error)?;
        let found = service.search_items(Self::attributes(key)).map_err(keyring_error)?;
        let Some(item) = found.unlocked.first() else {
            return Ok(None);
        };
        let secret = item.get_secret().map_err(keyring_error)?;
        String::from_utf8(secret).map(Some).map_err(keyring_error)
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let service = SecretService::connect(EncryptionType::Dh).map_err(keyring_error)?;
        let collection = service.get_default_collection().map_err(keyring_error)?;
        // `replace` overwrites the item that has the same attributes.
        collection
            .create_item(
                &format!("TokenPulse: {key}"),
                Self::attributes(key),
                value.as_bytes(),
                true,
                "text/plain; charset=utf8",
            )
            .map_err(keyring_error)?;
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        let service = SecretService::connect(EncryptionType::Dh).map_err(keyring_error)?;
        let found = service.search_items(Self::attributes(key)).map_err(keyring_error)?;
        for item in found.unlocked.iter().chain(found.locked.iter()) {
            item.delete().map_err(keyring_error)?;
        }
        Ok(())
    }

    fn description(&self) -> String {
        "The desktop keyring (Secret Service)".into()
    }

    fn persistent(&self) -> bool {
        true
    }
}

/// Uses the primary store for new values, and reads the fallback when the primary
/// does not have a key. Writing a key to the primary removes the fallback copy, so
/// each value lives in one place.
pub struct LayeredStore {
    primary: Option<Box<dyn SecretStore>>,
    fallback: Option<Box<dyn SecretStore>>,
}

impl LayeredStore {
    pub fn new(primary: Option<Box<dyn SecretStore>>, fallback: Option<Box<dyn SecretStore>>) -> Self {
        LayeredStore { primary, fallback }
    }
}

impl SecretStore for LayeredStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        if let Some(primary) = &self.primary {
            // A keyring that cannot answer now does not hide the fallback copy.
            if let Ok(Some(value)) = primary.get(key) {
                return Ok(Some(value));
            }
        }
        match &self.fallback {
            Some(fallback) => fallback.get(key),
            None => Ok(None),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        if let Some(primary) = &self.primary {
            if primary.set(key, value).is_ok() {
                if let Some(fallback) = &self.fallback {
                    let _ = fallback.delete(key);
                }
                return Ok(());
            }
        }
        match &self.fallback {
            Some(fallback) => fallback.set(key, value),
            None => Err(AimError::Secret("no secret store is available".into())),
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        if let Some(primary) = &self.primary {
            let _ = primary.delete(key);
        }
        match &self.fallback {
            Some(fallback) => fallback.delete(key),
            None => Ok(()),
        }
    }

    fn description(&self) -> String {
        match (&self.primary, &self.fallback) {
            (Some(primary), _) => primary.description(),
            (None, Some(fallback)) => fallback.description(),
            (None, None) => "No secret store".into(),
        }
    }

    fn persistent(&self) -> bool {
        self.primary.is_some() || self.fallback.as_ref().is_some_and(|f| f.persistent())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::MemorySecretStore;
    use std::sync::Arc;

    /// Lets a test look at a store after it was handed to a `LayeredStore`.
    struct Shared(Arc<MemorySecretStore>);

    impl SecretStore for Shared {
        fn get(&self, key: &str) -> Result<Option<String>> {
            self.0.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<()> {
            self.0.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.0.delete(key)
        }
        fn description(&self) -> String {
            self.0.description()
        }
        fn persistent(&self) -> bool {
            self.0.persistent()
        }
    }

    /// A keyring that is there but refuses every request, like a locked one.
    struct Refusing;

    impl SecretStore for Refusing {
        fn get(&self, _: &str) -> Result<Option<String>> {
            Err(AimError::Secret("locked".into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            Err(AimError::Secret("locked".into()))
        }
        fn delete(&self, _: &str) -> Result<()> {
            Err(AimError::Secret("locked".into()))
        }
        fn description(&self) -> String {
            "refusing".into()
        }
        fn persistent(&self) -> bool {
            true
        }
    }

    fn layered(primary: Arc<MemorySecretStore>, fallback: Arc<MemorySecretStore>) -> LayeredStore {
        LayeredStore::new(Some(Box::new(Shared(primary))), Some(Box::new(Shared(fallback))))
    }

    #[test]
    fn a_new_value_goes_to_the_keyring_and_not_the_file() {
        let (primary, fallback) = (Arc::new(MemorySecretStore::new()), Arc::new(MemorySecretStore::new()));
        let store = layered(primary.clone(), fallback.clone());
        store.set("openai", "sk-1").unwrap();
        assert_eq!(primary.get("openai").unwrap().as_deref(), Some("sk-1"));
        assert_eq!(fallback.get("openai").unwrap(), None);
    }

    #[test]
    fn a_key_saved_in_the_file_is_still_read() {
        let (primary, fallback) = (Arc::new(MemorySecretStore::new()), Arc::new(MemorySecretStore::new()));
        fallback.set("openai", "old").unwrap();
        let store = layered(primary, fallback);
        assert_eq!(store.get("openai").unwrap().as_deref(), Some("old"));
    }

    #[test]
    fn saving_to_the_keyring_removes_the_old_file_copy() {
        let (primary, fallback) = (Arc::new(MemorySecretStore::new()), Arc::new(MemorySecretStore::new()));
        fallback.set("openai", "old").unwrap();
        let store = layered(primary.clone(), fallback.clone());
        store.set("openai", "new").unwrap();
        assert_eq!(fallback.get("openai").unwrap(), None);
        assert_eq!(store.get("openai").unwrap().as_deref(), Some("new"));
    }

    #[test]
    fn a_locked_keyring_uses_the_file_instead() {
        let fallback = Arc::new(MemorySecretStore::new());
        let store = LayeredStore::new(Some(Box::new(Refusing)), Some(Box::new(Shared(fallback.clone()))));
        store.set("openai", "sk-2").unwrap();
        assert_eq!(fallback.get("openai").unwrap().as_deref(), Some("sk-2"));
        assert_eq!(store.get("openai").unwrap().as_deref(), Some("sk-2"));
    }

    #[test]
    fn a_refusing_keyring_does_not_hide_a_key_in_the_file() {
        let fallback = Arc::new(MemorySecretStore::new());
        fallback.set("openai", "in-file").unwrap();
        let store = LayeredStore::new(Some(Box::new(Refusing)), Some(Box::new(Shared(fallback))));
        assert_eq!(store.get("openai").unwrap().as_deref(), Some("in-file"));
    }

    #[test]
    fn without_any_store_saving_is_an_error() {
        let store = LayeredStore::new(None, None);
        assert!(store.set("openai", "x").is_err());
        assert_eq!(store.get("openai").unwrap(), None);
    }

    /// Needs a running, unlocked keyring on the session bus. CI starts one
    /// (see .github/workflows/linux.yml, job "secrets").
    #[test]
    #[ignore]
    fn keyring_round_trip_with_a_real_keyring() {
        let store = KeyringStore::open().expect("a running, unlocked keyring");
        store.delete("tokenpulse-test").unwrap();
        assert_eq!(store.get("tokenpulse-test").unwrap(), None);
        store.set("tokenpulse-test", "first").unwrap();
        store.set("tokenpulse-test", "second").unwrap();
        assert_eq!(store.get("tokenpulse-test").unwrap().as_deref(), Some("second"));
        store.delete("tokenpulse-test").unwrap();
        assert_eq!(store.get("tokenpulse-test").unwrap(), None);
    }
}
