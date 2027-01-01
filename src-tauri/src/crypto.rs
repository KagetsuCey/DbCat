use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{AeadCore, ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::error::AppError;

const VAULT_VERSION: u32 = 1;
const VAULT_MODE_PORTABLE: &str = "portable";
const VAULT_MODE_MASTER: &str = "master_password";
const ENVELOPE_PREFIX: &str = "v1:";
const MIN_MASTER_PASSWORD_LEN: usize = 6;
const ARGON2_M_COST_KIB: u32 = 19_456;
const ARGON2_T_COST: u32 = 2;
const ARGON2_P_COST: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultStatus {
    pub mode: String,
    pub is_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "mode")]
enum VaultKeyFile {
    #[serde(rename = "portable")]
    Portable { version: u32, key_b64: String },
    #[serde(rename = "master_password")]
    MasterPassword {
        version: u32,
        kdf: String,
        #[serde(default)]
        m_cost_kib: Option<u32>,
        #[serde(default)]
        t_cost: Option<u32>,
        #[serde(default)]
        p_cost: Option<u32>,
        salt_b64: String,
        nonce_b64: String,
        wrapped_key_b64: String,
    },
}

struct VaultInner {
    key_path: PathBuf,
    mode: String,
    key_bytes: Option<[u8; 32]>,
    wrapped_file: Option<VaultKeyFile>,
}

impl Drop for VaultInner {
    fn drop(&mut self) {
        if let Some(ref mut kb) = self.key_bytes {
            kb.zeroize();
        }
    }
}

pub struct LocalVault {
    inner: RwLock<VaultInner>,
}

fn write_key_file(key_path: &Path, file: &VaultKeyFile, create_only: bool) -> Result<(), AppError> {
    if let Some(parent) = key_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut serialized = serde_json::to_string_pretty(file)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize vault key: {e}")))?;

    let target = if create_only {
        key_path.to_path_buf()
    } else {
        key_path.with_extension("key.tmp")
    };

    let mut opts = OpenOptions::new();
    opts.write(true);
    if create_only {
        opts.create_new(true);
    } else {
        opts.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_result = (|| -> Result<(), AppError> {
        let mut f = opts.open(&target)?;
        f.write_all(serialized.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    serialized.zeroize();

    if let Err(err) = write_result {
        if !create_only {
            let _ = fs::remove_file(&target);
        }
        return Err(err);
    }

    if !create_only {
        if let Err(err) = fs::rename(&target, key_path) {
            let _ = fs::remove_file(&target);
            return Err(err.into());
        }
    }
    Ok(())
}

fn derive_kek(
    password: &str,
    salt: &[u8; 16],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<Zeroizing<[u8; 32]>, AppError> {
    if !(8_192..=1_048_576).contains(&m_cost_kib)
        || !(1..=16).contains(&t_cost)
        || !(1..=16).contains(&p_cost)
    {
        return Err(AppError::Crypto("Invalid Argon2id parameters".into()));
    }
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(32))
        .map_err(|e| AppError::Crypto(format!("Invalid Argon2id parameters: {e}")))?;
    let mut kek = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, kek.as_mut())
        .map_err(|e| AppError::Crypto(format!("Key derivation failed: {e}")))?;
    Ok(kek)
}

fn wrap_dek(dek: &[u8; 32], password: &str) -> Result<VaultKeyFile, AppError> {
    if password.chars().count() < MIN_MASTER_PASSWORD_LEN {
        return Err(AppError::InvalidInput(format!(
            "Master password must be at least {MIN_MASTER_PASSWORD_LEN} characters"
        )));
    }
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let kek = derive_kek(password, &salt, ARGON2_M_COST_KIB, ARGON2_T_COST, ARGON2_P_COST)?;
    let cipher = ChaCha20Poly1305::new(Key::from_slice(kek.as_ref()));

    let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
    let wrapped = cipher
        .encrypt(&nonce, dek.as_ref())
        .map_err(|e| AppError::Crypto(format!("Failed to wrap vault key: {e}")))?;

    Ok(VaultKeyFile::MasterPassword {
        version: VAULT_VERSION,
        kdf: "argon2id".into(),
        m_cost_kib: Some(ARGON2_M_COST_KIB),
        t_cost: Some(ARGON2_T_COST),
        p_cost: Some(ARGON2_P_COST),
        salt_b64: BASE64.encode(salt),
        nonce_b64: BASE64.encode(nonce.as_slice()),
        wrapped_key_b64: BASE64.encode(wrapped),
    })
}

fn unwrap_dek(file: &VaultKeyFile, password: &str) -> Result<Zeroizing<[u8; 32]>, AppError> {
    let VaultKeyFile::MasterPassword {
        version,
        kdf,
        m_cost_kib,
        t_cost,
        p_cost,
        salt_b64,
        nonce_b64,
        wrapped_key_b64,
    } = file
    else {
        return Err(AppError::Crypto("Vault is not in master_password mode".into()));
    };

    if *version != VAULT_VERSION {
        return Err(AppError::Crypto(format!(
            "Unsupported vault key version: {version}"
        )));
    }
    if kdf != "argon2id" {
        return Err(AppError::Crypto(format!("Unsupported KDF: {kdf}")));
    }

    let salt_vec = BASE64
        .decode(salt_b64.trim())
        .map_err(|e| AppError::Crypto(format!("Invalid salt encoding: {e}")))?;
    let salt: [u8; 16] = salt_vec
        .as_slice()
        .try_into()
        .map_err(|_| AppError::Crypto("Invalid salt length".into()))?;
    let nonce_vec = BASE64
        .decode(nonce_b64.trim())
        .map_err(|e| AppError::Crypto(format!("Invalid nonce encoding: {e}")))?;
    if nonce_vec.len() != 12 {
        return Err(AppError::Crypto("Invalid nonce length".into()));
    }
    let wrapped_vec = BASE64
        .decode(wrapped_key_b64.trim())
        .map_err(|e| AppError::Crypto(format!("Invalid wrapped key encoding: {e}")))?;

    let m = m_cost_kib.unwrap_or(ARGON2_M_COST_KIB);
    let t = t_cost.unwrap_or(ARGON2_T_COST);
    let p = p_cost.unwrap_or(ARGON2_P_COST);
    let kek = derive_kek(password, &salt, m, t, p)?;
    let cipher = ChaCha20Poly1305::new(Key::from_slice(kek.as_ref()));

    let plain = Zeroizing::new(
        cipher
            .decrypt(Nonce::from_slice(&nonce_vec), wrapped_vec.as_ref())
            .map_err(|_| AppError::Crypto("Incorrect master password".into()))?,
    );
    let dek: [u8; 32] = plain
        .as_slice()
        .try_into()
        .map_err(|_| AppError::Crypto("Unwrapped key must be 32 bytes".into()))?;
    Ok(Zeroizing::new(dek))
}

impl LocalVault {
    pub fn load_or_create(key_path: &Path) -> Result<Self, AppError> {
        if key_path.exists() {
            let mut content = fs::read_to_string(key_path)?;
            let parsed_res: Result<VaultKeyFile, _> = serde_json::from_str(&content);
            content.zeroize();
            let parsed = parsed_res
                .map_err(|e| AppError::Crypto(format!("Invalid vault.key format: {e}")))?;

            let inner = match parsed {
                VaultKeyFile::Portable {
                    version,
                    mut key_b64,
                } => {
                    if version != VAULT_VERSION {
                        key_b64.zeroize();
                        return Err(AppError::Crypto(format!(
                            "Unsupported vault key version: {version}"
                        )));
                    }
                    let decode_res = BASE64.decode(key_b64.trim());
                    key_b64.zeroize();
                    let mut decoded = decode_res
                        .map_err(|e| AppError::Crypto(format!("Invalid base64 key: {e}")))?;
                    let key_bytes: [u8; 32] = decoded.as_slice().try_into().map_err(|_| {
                        decoded.zeroize();
                        AppError::Crypto("Vault key must be exactly 32 bytes".into())
                    })?;
                    decoded.zeroize();

                    VaultInner {
                        key_path: key_path.to_path_buf(),
                        mode: VAULT_MODE_PORTABLE.into(),
                        key_bytes: Some(key_bytes),
                        wrapped_file: None,
                    }
                }
                file @ VaultKeyFile::MasterPassword { .. } => VaultInner {
                    key_path: key_path.to_path_buf(),
                    mode: VAULT_MODE_MASTER.into(),
                    key_bytes: None,
                    wrapped_file: Some(file),
                },
            };

            return Ok(Self {
                inner: RwLock::new(inner),
            });
        }

        let key = ChaCha20Poly1305::generate_key(&mut OsRng);
        let key_bytes: [u8; 32] = key.into();
        let file = VaultKeyFile::Portable {
            version: VAULT_VERSION,
            key_b64: BASE64.encode(key_bytes),
        };
        write_key_file(key_path, &file, true)?;

        Ok(Self {
            inner: RwLock::new(VaultInner {
                key_path: key_path.to_path_buf(),
                mode: VAULT_MODE_PORTABLE.into(),
                key_bytes: Some(key_bytes),
                wrapped_file: None,
            }),
        })
    }

    pub fn status(&self) -> VaultStatus {
        match self.inner.read() {
            Ok(guard) => VaultStatus {
                mode: guard.mode.clone(),
                is_locked: guard.key_bytes.is_none(),
            },
            Err(_) => VaultStatus {
                mode: VAULT_MODE_PORTABLE.into(),
                is_locked: true,
            },
        }
    }

    pub fn unlock(&self, master_password: &str) -> Result<(), AppError> {
        let file = {
            let guard = self
                .inner
                .read()
                .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
            if guard.key_bytes.is_some() {
                return Ok(());
            }
            guard
                .wrapped_file
                .clone()
                .ok_or_else(|| AppError::Crypto("Missing wrapped vault key".into()))?
        };
        // Run slow Argon2id KDF outside the RwLock so readers/status checks never stall.
        let dek = unwrap_dek(&file, master_password)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        if guard.key_bytes.is_none() {
            guard.key_bytes = Some(*dek);
        }
        Ok(())
    }

    pub fn enable_master_password(&self, new_password: &str) -> Result<(), AppError> {
        let dek = {
            let guard = self
                .inner
                .read()
                .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
            if guard.mode == VAULT_MODE_MASTER {
                return Err(AppError::InvalidInput(
                    "Master password is already enabled".into(),
                ));
            }
            Zeroizing::new(
                guard
                    .key_bytes
                    .ok_or_else(|| AppError::Crypto("Vault is locked".into()))?,
            )
        };
        let wrapped = wrap_dek(&dek, new_password)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        if guard.mode == VAULT_MODE_MASTER {
            return Err(AppError::InvalidInput(
                "Master password is already enabled".into(),
            ));
        }
        write_key_file(&guard.key_path, &wrapped, false)?;
        guard.mode = VAULT_MODE_MASTER.into();
        guard.wrapped_file = Some(wrapped);
        Ok(())
    }

    pub fn change_master_password(
        &self,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AppError> {
        let existing = {
            let guard = self
                .inner
                .read()
                .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
            guard.wrapped_file.clone().ok_or_else(|| {
                AppError::InvalidInput("Master password mode is not enabled".into())
            })?
        };
        let dek = unwrap_dek(&existing, current_password)?;
        let wrapped = wrap_dek(&dek, new_password)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        write_key_file(&guard.key_path, &wrapped, false)?;
        guard.key_bytes = Some(*dek);
        guard.wrapped_file = Some(wrapped);
        Ok(())
    }

    /// Manually locks the vault when in `master_password` mode, zeroizing the in-memory DEK.
    pub fn lock(&self) -> Result<(), AppError> {
        let mut guard = self
            .inner
            .write()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        if guard.mode != VAULT_MODE_MASTER {
            return Err(AppError::InvalidInput(
                "Manual lock requires Master Password mode".into(),
            ));
        }
        if let Some(ref mut kb) = guard.key_bytes {
            kb.zeroize();
        }
        guard.key_bytes = None;
        Ok(())
    }

    pub fn disable_master_password(&self, current_password: &str) -> Result<(), AppError> {
        let existing = {
            let guard = self
                .inner
                .read()
                .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
            guard.wrapped_file.clone().ok_or_else(|| {
                AppError::InvalidInput("Master password mode is not enabled".into())
            })?
        };
        let dek = unwrap_dek(&existing, current_password)?;
        let key_b64 = Zeroizing::new(BASE64.encode(*dek));
        let mut file = VaultKeyFile::Portable {
            version: VAULT_VERSION,
            key_b64: key_b64.to_string(),
        };
        let mut guard = self
            .inner
            .write()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        let write_res = write_key_file(&guard.key_path, &file, false);
        if let VaultKeyFile::Portable {
            ref mut key_b64, ..
        } = file
        {
            key_b64.zeroize();
        }
        write_res?;
        guard.mode = VAULT_MODE_PORTABLE.into();
        guard.key_bytes = Some(*dek);
        guard.wrapped_file = None;
        Ok(())
    }

    pub fn encrypt_secret(&self, plaintext: &str) -> Result<String, AppError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        let key_bytes = guard
            .key_bytes
            .as_ref()
            .ok_or_else(|| AppError::Crypto("Vault is locked".into()))?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(key_bytes));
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
        let guard = self
            .inner
            .read()
            .map_err(|_| AppError::Crypto("Vault lock poisoned".into()))?;
        let key_bytes = guard
            .key_bytes
            .as_ref()
            .ok_or_else(|| AppError::Crypto("Vault is locked".into()))?;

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

        let cipher = ChaCha20Poly1305::new(Key::from_slice(key_bytes));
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
        fs::write(
            &key_path,
            r#"{"version":1,"mode":"unknown_mode","key_b64":"AAAA"}"#,
        )
        .unwrap();
        assert!(LocalVault::load_or_create(&key_path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn master_password_lifecycle_preserves_encrypted_secrets() {
        let (dir, key_path) = temp_key_path();
        let vault = LocalVault::load_or_create(&key_path).unwrap();
        assert!(!vault.status().is_locked);
        let secret = vault.encrypt_secret("db-pass-123").unwrap();

        assert!(vault.enable_master_password("123").is_err());
        vault.enable_master_password("my-master-pass").unwrap();
        assert_eq!(vault.status().mode, VAULT_MODE_MASTER);

        let locked = LocalVault::load_or_create(&key_path).unwrap();
        assert!(locked.status().is_locked);
        assert!(locked.decrypt_secret(&secret).is_err());
        assert!(locked.unlock("wrong-pass").is_err());
        locked.unlock("my-master-pass").unwrap();
        assert!(!locked.status().is_locked);
        assert_eq!(locked.decrypt_secret(&secret).unwrap(), "db-pass-123");

        locked
            .change_master_password("my-master-pass", "new-master-pass")
            .unwrap();
        let reloaded = LocalVault::load_or_create(&key_path).unwrap();
        assert!(reloaded.unlock("my-master-pass").is_err());
        reloaded.unlock("new-master-pass").unwrap();
        assert_eq!(reloaded.decrypt_secret(&secret).unwrap(), "db-pass-123");

        reloaded.disable_master_password("new-master-pass").unwrap();
        let portable = LocalVault::load_or_create(&key_path).unwrap();
        assert_eq!(portable.status().mode, VAULT_MODE_PORTABLE);
        assert!(!portable.status().is_locked);
        assert_eq!(portable.decrypt_secret(&secret).unwrap(), "db-pass-123");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_lock_requires_master_mode_and_zeroizes_dek() {
        let (dir, key_path) = temp_key_path();
        let vault = LocalVault::load_or_create(&key_path).unwrap();
        assert!(vault.lock().is_err());

        let secret = vault.encrypt_secret("top-secret").unwrap();
        vault.enable_master_password("strong-pass-1").unwrap();
        vault.lock().unwrap();
        assert!(vault.status().is_locked);
        assert!(vault.encrypt_secret("another").is_err());
        assert!(vault.decrypt_secret(&secret).is_err());

        vault.unlock("strong-pass-1").unwrap();
        assert!(!vault.status().is_locked);
        assert_eq!(vault.decrypt_secret(&secret).unwrap(), "top-secret");

        let _ = fs::remove_dir_all(&dir);
    }
}
