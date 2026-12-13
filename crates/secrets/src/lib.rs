//! Credential storage. The OS keyring when available; otherwise (headless Linux) a file
//! encrypted with an Argon2id-derived key. Secrets never touch SQLite, config or logs.
//!
//! The keyring is the desktop's: on the phone (iOS, Android) there is no `KeyringStore`, and
//! `default_store` is the encrypted file. The phone keys that file from its own keystore
//! (`mobile-ffi`).

mod file;

use std::collections::HashMap;
use std::sync::Mutex;

pub use file::EncryptedFileStore;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("keyring: {0}")]
    Keyring(String),
    #[error("secret file: {0}")]
    Io(#[from] std::io::Error),
    #[error("secret file is corrupt or the passphrase is wrong")]
    Decrypt,
}

pub type Result<T> = std::result::Result<T, SecretError>;

/// A place to keep one secret per account name.
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn delete(&self, account: &str) -> Result<()>;
}

/// The OS credential store (Keychain, Credential Manager, Secret Service). Desktop only.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub struct KeyringStore {
    service: String,
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl KeyringStore {
    pub fn new(service: &str) -> Self {
        KeyringStore {
            service: service.into(),
        }
    }

    /// Whether the OS store can be used at all (false on headless Linux without a Secret Service).
    pub fn available() -> bool {
        keyring::Entry::store_status().is_ok()
    }

    fn entry(&self, account: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, account).map_err(|e| SecretError::Keyring(e.to_string()))
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        match self.entry(account)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Keyring(e.to_string())),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.entry(account)?
            .set_password(secret)
            .map_err(|e| SecretError::Keyring(e.to_string()))
    }

    fn delete(&self, account: &str) -> Result<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Keyring(e.to_string())),
        }
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.0.lock().expect("poisoned").get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.0
            .lock()
            .expect("poisoned")
            .insert(account.into(), secret.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<()> {
        self.0.lock().expect("poisoned").remove(account);
        Ok(())
    }
}

/// The OS keyring if it works, else (and always on the phone) an encrypted file at `fallback_path`.
///
/// The file fallback has no user passphrase, so its key comes from `machine_secret` (for
/// example `/etc/machine-id` plus the OS user name). That keeps the password out of plain
/// text and off other machines, but anyone who can read both files can decrypt it.
pub fn default_store(
    fallback_path: std::path::PathBuf,
    machine_secret: &str,
) -> Box<dyn SecretStore> {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if KeyringStore::available() {
        return Box::new(KeyringStore::new("shenavar"));
    }
    Box::new(EncryptedFileStore::new(fallback_path, machine_secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip() {
        let s = MemoryStore::default();
        assert_eq!(s.get("a").unwrap(), None);
        s.set("a", "x").unwrap();
        assert_eq!(s.get("a").unwrap().as_deref(), Some("x"));
        s.delete("a").unwrap();
        assert_eq!(s.get("a").unwrap(), None);
    }

    /// Needs a running Secret Service / Keychain; run with `cargo test -p secrets -- --ignored`.
    #[test]
    #[ignore]
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn keyring_round_trip() {
        let s = KeyringStore::new("shenavar-test");
        s.set("probe", "value").unwrap();
        assert_eq!(s.get("probe").unwrap().as_deref(), Some("value"));
        s.delete("probe").unwrap();
        assert_eq!(s.get("probe").unwrap(), None);
    }
}
