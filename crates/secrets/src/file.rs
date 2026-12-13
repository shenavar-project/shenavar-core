//! File layout: `SHNV1` magic, 16-byte salt, 24-byte nonce, then XChaCha20-Poly1305 ciphertext
//! of a JSON map `{account: secret}`. The key is Argon2id(passphrase, salt).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

use crate::{Result, SecretError, SecretStore};

const MAGIC: &[u8] = b"SHNV1";
const SALT: usize = 16;
const NONCE: usize = 24;

pub struct EncryptedFileStore {
    path: PathBuf,
    passphrase: String,
    lock: Mutex<()>,
}

impl EncryptedFileStore {
    pub fn new(path: PathBuf, passphrase: &str) -> Self {
        EncryptedFileStore {
            path,
            passphrase: passphrase.into(),
            lock: Mutex::new(()),
        }
    }

    fn key(&self, salt: &[u8]) -> Result<[u8; 32]> {
        let mut key = [0u8; 32];
        argon2::Argon2::default()
            .hash_password_into(self.passphrase.as_bytes(), salt, &mut key)
            .map_err(|_| SecretError::Decrypt)?;
        Ok(key)
    }

    fn read(&self) -> Result<BTreeMap<String, String>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(e.into()),
        };
        let rest = bytes.strip_prefix(MAGIC).ok_or(SecretError::Decrypt)?;
        if rest.len() < SALT + NONCE {
            return Err(SecretError::Decrypt);
        }
        let (salt, rest) = rest.split_at(SALT);
        let (nonce, ciphertext) = rest.split_at(NONCE);
        let cipher = XChaCha20Poly1305::new(&self.key(salt)?.into());
        let plain = cipher
            .decrypt(XNonce::from_slice(nonce), ciphertext)
            .map_err(|_| SecretError::Decrypt)?;
        serde_json::from_slice(&plain).map_err(|_| SecretError::Decrypt)
    }

    fn write(&self, map: &BTreeMap<String, String>) -> Result<()> {
        let mut salt = [0u8; SALT];
        let mut nonce = [0u8; NONCE];
        getrandom::fill(&mut salt).map_err(|e| std::io::Error::other(e.to_string()))?;
        getrandom::fill(&mut nonce).map_err(|e| std::io::Error::other(e.to_string()))?;
        let cipher = XChaCha20Poly1305::new(&self.key(&salt)?.into());
        let plain = serde_json::to_vec(map).expect("map serializes");
        let ciphertext = cipher
            .encrypt(XNonce::from_slice(&nonce), plain.as_slice())
            .map_err(|_| SecretError::Decrypt)?;

        let mut out = Vec::with_capacity(MAGIC.len() + SALT + NONCE + ciphertext.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&salt);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, out)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(tmp, &self.path)?;
        Ok(())
    }
}

impl SecretStore for EncryptedFileStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        let _g = self.lock.lock().expect("poisoned");
        Ok(self.read()?.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        let _g = self.lock.lock().expect("poisoned");
        let mut map = self.read()?;
        map.insert(account.into(), secret.into());
        self.write(&map)
    }

    fn delete(&self, account: &str) -> Result<()> {
        let _g = self.lock.lock().expect("poisoned");
        let mut map = self.read()?;
        if map.remove(account).is_some() {
            self.write(&map)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &tempfile::TempDir, pass: &str) -> EncryptedFileStore {
        EncryptedFileStore::new(dir.path().join("secrets.bin"), pass)
    }

    #[test]
    fn round_trip_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir, "machine-1");
        assert_eq!(s.get("elmo").unwrap(), None);
        s.set("elmo", "p@ss-۱۲۳").unwrap();
        assert_eq!(
            store(&dir, "machine-1").get("elmo").unwrap().as_deref(),
            Some("p@ss-۱۲۳")
        );
        s.delete("elmo").unwrap();
        assert_eq!(s.get("elmo").unwrap(), None);
    }

    #[test]
    fn wrong_passphrase_fails_instead_of_returning_garbage() {
        let dir = tempfile::tempdir().unwrap();
        store(&dir, "right").set("elmo", "secret").unwrap();
        assert!(matches!(
            store(&dir, "wrong").get("elmo"),
            Err(SecretError::Decrypt)
        ));
    }

    #[test]
    fn file_holds_no_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir, "k");
        s.set("elmo-account", "very-secret-password").unwrap();
        let raw = std::fs::read(dir.path().join("secrets.bin")).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("very-secret-password"));
        assert!(!text.contains("elmo-account"));
    }

    #[test]
    fn truncated_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("secrets.bin"), b"SHNV1abc").unwrap();
        assert!(matches!(
            store(&dir, "k").get("x"),
            Err(SecretError::Decrypt)
        ));
    }
}
