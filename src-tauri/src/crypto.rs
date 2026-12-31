use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{AeadCore, ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::error::AppError;

const VAULT_VERSION: u32 = 1;
const VAULT_MODE_PORTABLE: &str = "portable";
const ENVELOPE_PREFIX: &str = "v1:";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VaultKeyFile {
    version: u32,
    mode: String,
    key_b64: String,
}

pub struct LocalVault {
    key_bytes: [u8; 32],
}

impl Drop for LocalVault {
    fn drop(&mut self) {
        self.key_bytes.zeroize();
    }
}

impl LocalVault {
    pub fn load_or_create(key_path: &Path) -> Result<Self, AppError> {
        if key_path.exists() {
            let content = fs::read_to_string(key_path)?;
            let parsed: VaultKeyFile = serde_json::from_str(&content)
                .map_err(|e| AppError::Crypto(format!("Invalid vault.key format: {e}")))?;

            if parsed.version != VAULT_VERSION {
                return Err(AppError::Crypto(format!(
                    "Unsupported vault key version: {}",
                    parsed.version
                )));
            }

            if parsed.mode != VAULT_MODE_PORTABLE {
                return Err(AppError::Crypto(format!(
                    "Unsupported vault key mode: {}",
                    parsed.mode
                )));
            }

            let mut decoded = BASE64
                .decode(parsed.key_b64.trim())
                .map_err(|e| AppError::Crypto(format!("Invalid base64 key: {e}")))?;
            let key_bytes: [u8; 32] = decoded
                .as_slice()
                .try_into()
                .map_err(|_| AppError::Crypto("Vault key must be exactly 32 bytes".into()))?;
            decoded.zeroize();

            return Ok(Self { key_bytes });
        }

        if let Some(parent) = key_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let key = ChaCha20Poly1305::generate_key(&mut OsRng);
        let key_bytes: [u8; 32] = key.into();
        let mut serialized = serde_json::to_string_pretty(&VaultKeyFile {
            version: VAULT_VERSION,
            mode: VAULT_MODE_PORTABLE.into(),
            key_b64: BASE64.encode(key_bytes),
        })
        .map_err(|e| AppError::Crypto(format!("Failed to serialize vault key: {e}")))?;

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(key_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        serialized.zeroize();

        Ok(Self { key_bytes })
    }

    pub fn encrypt_secret(&self, plaintext: &str) -> Result<String, AppError> {
        let key = Key::from_slice(&self.key_bytes);
        let cipher = ChaCha20Poly1305::new(key);
        let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);

        let ciphertext = cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|e| AppError::Crypto(format!("Encryption failed: {e}")))?;

        Ok(format!(
            "{ENVELOPE_PREFIX}{}:{}",
            BASE64.encode(nonce.as_slice()),
            BASE64.encode(ciphertext)
        ))
    }

    pub fn decrypt_secret(&self, encoded: &str) -> Result<String, AppError> {
        let rest = encoded
            .strip_prefix(ENVELOPE_PREFIX)
            .ok_or_else(|| AppError::Crypto("Unsupported secret envelope version".into()))?;
        let mut parts = rest.splitn(2, ':');
        let nonce_b64 = parts
            .next()
            .ok_or_else(|| AppError::Crypto("Missing nonce in secret envelope".into()))?;
        let ct_b64 = parts
            .next()
            .ok_or_else(|| AppError::Crypto("Missing ciphertext in secret envelope".into()))?;

        let nonce_bytes = BASE64
            .decode(nonce_b64)
            .map_err(|e| AppError::Crypto(format!("Invalid nonce encoding: {e}")))?;
        if nonce_bytes.len() != 12 {
            return Err(AppError::Crypto("Invalid nonce length".into()));
        }
        let ct_bytes = BASE64
            .decode(ct_b64)
            .map_err(|e| AppError::Crypto(format!("Invalid ciphertext encoding: {e}")))?;

        let key = Key::from_slice(&self.key_bytes);
        let cipher = ChaCha20Poly1305::new(key);
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ct_bytes.as_ref())
            .map_err(|e| AppError::Crypto(format!("Decryption failed: {e}")))?;

        String::from_utf8(plaintext)
            .map_err(|e| AppError::Crypto(format!("Decrypted secret is not valid UTF-8: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn temp_key_path() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("dbcat-crypto-{}", Uuid::new_v4()));
        let key_path = dir.join("vault.key");
        (dir, key_path)
    }

    #[test]
    fn round_trip_uses_fresh_nonce_and_persists_key() {
        let (dir, key_path) = temp_key_path();
        let vault = LocalVault::load_or_create(&key_path).unwrap();

        let e1 = vault.encrypt_secret("s3cr3t!").unwrap();
        let e2 = vault.encrypt_secret("s3cr3t!").unwrap();
        assert!(e1.starts_with(ENVELOPE_PREFIX));
        assert_ne!(e1, e2, "each encryption should generate a unique nonce");

        let reloaded = LocalVault::load_or_create(&key_path).unwrap();
        assert_eq!(reloaded.decrypt_secret(&e1).unwrap(), "s3cr3t!");
        assert_eq!(reloaded.decrypt_secret(&e2).unwrap(), "s3cr3t!");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_envelope_rejected() {
        let (dir, key_path) = temp_key_path();
        let vault = LocalVault::load_or_create(&key_path).unwrap();
        assert!(vault.decrypt_secret("plain:text").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsupported_vault_mode_rejected() {
        let (dir, key_path) = temp_key_path();
        fs::create_dir_all(&dir).unwrap();
        let invalid = VaultKeyFile {
            version: VAULT_VERSION,
            mode: "master_password".into(),
            key_b64: BASE64.encode([7u8; 32]),
        };
        fs::write(&key_path, serde_json::to_string(&invalid).unwrap()).unwrap();
        assert!(LocalVault::load_or_create(&key_path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
