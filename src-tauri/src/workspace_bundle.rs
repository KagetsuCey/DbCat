use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{AeadCore, ChaCha20Poly1305, Key, Nonce};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::LocalVault;
use crate::driver::{ConnectionOptions, DbType};
use crate::error::AppError;
use crate::storage::{
    ConnectionGroup, LocalStorage, PasswordUpdate, SqlSnippet, TaskProfile, UpsertConnectionRecord,
    UpsertSnippetRecord, UpsertTaskProfileRecord,
};

const BUNDLE_FORMAT: &str = "dbcat-workspace-bundle";
const BUNDLE_VERSION: u32 = 1;
const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;
const MIN_PASSPHRASE_LEN: usize = 6;
const BUNDLE_ARGON2_M_COST_KIB: u32 = 19_456;
const BUNDLE_ARGON2_T_COST: u32 = 2;
const BUNDLE_ARGON2_P_COST: u32 = 1;

pub const ALLOWED_EXPORT_SETTING_KEYS: &[&str] = &[
    "theme",
    "accent",
    "locale",
    "mcp.config",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBundleExportOptions {
    pub output_path: String,
    pub mode: String,
    pub passphrase: Option<String>,
    #[serde(default = "default_true")]
    pub include_connections: bool,
    #[serde(default = "default_true")]
    pub include_snippets: bool,
    #[serde(default = "default_true")]
    pub include_task_profiles: bool,
    #[serde(default = "default_true")]
    pub include_settings: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBundleExportResult {
    pub output_path: String,
    pub mode: String,
    pub bytes_written: u64,
    pub groups_count: usize,
    pub connections_count: usize,
    pub snippets_count: usize,
    pub task_profiles_count: usize,
    pub settings_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBundlePreview {
    pub mode: String,
    pub exported_at: String,
    pub groups_count: usize,
    pub connections_count: usize,
    pub snippets_count: usize,
    pub task_profiles_count: usize,
    pub settings_count: usize,
    pub includes_secrets: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBundleImportOptions {
    pub input_path: String,
    pub passphrase: Option<String>,
    pub conflict_strategy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBundleImportResult {
    pub groups_imported: usize,
    pub connections_imported: usize,
    pub snippets_imported: usize,
    pub task_profiles_imported: usize,
    pub settings_imported: usize,
    pub skipped: usize,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BundleConnection {
    id: String,
    group_id: Option<String>,
    name: String,
    db_type: String,
    host: String,
    port: i64,
    username: String,
    database_name: Option<String>,
    color_tag: Option<String>,
    read_only: bool,
    options_json: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy_password: Option<String>,
}

impl Drop for BundleConnection {
    fn drop(&mut self) {
        if let Some(ref mut s) = self.password {
            s.zeroize();
        }
        if let Some(ref mut s) = self.ssh_secret {
            s.zeroize();
        }
        if let Some(ref mut s) = self.proxy_password {
            s.zeroize();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BundlePayload {
    exported_at: String,
    includes_secrets: bool,
    groups: Vec<ConnectionGroup>,
    connections: Vec<BundleConnection>,
    snippets: Vec<SqlSnippet>,
    task_profiles: Vec<TaskProfile>,
    settings: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BundleEnvelope {
    format: String,
    version: u32,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    exported_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<BundlePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kdf: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    m_cost_kib: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    t_cost: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p_cost: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    salt_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nonce_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ciphertext_b64: Option<String>,
}

fn derive_bundle_key(
    passphrase: &str,
    salt: &[u8; 16],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<Zeroizing<[u8; 32]>, AppError> {
    if !(8_192..=1_048_576).contains(&m_cost_kib)
        || !(1..=16).contains(&t_cost)
        || !(1..=16).contains(&p_cost)
    {
        return Err(AppError::Crypto("Invalid bundle Argon2id parameters".into()));
    }
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(32))
        .map_err(|e| AppError::Crypto(format!("Invalid bundle Argon2id parameters: {e}")))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|e| AppError::Crypto(format!("Bundle key derivation failed: {e}")))?;
    Ok(key)
}

fn encrypt_payload_bytes(mut plaintext: Vec<u8>, mut passphrase: String) -> Result<BundleEnvelope, AppError> {
    let res = (|| -> Result<BundleEnvelope, AppError> {
        if passphrase.chars().count() < MIN_PASSPHRASE_LEN {
            return Err(AppError::InvalidInput(format!(
                "Bundle passphrase must be at least {MIN_PASSPHRASE_LEN} characters"
            )));
        }
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let key = derive_bundle_key(
            &passphrase,
            &salt,
            BUNDLE_ARGON2_M_COST_KIB,
            BUNDLE_ARGON2_T_COST,
            BUNDLE_ARGON2_P_COST,
        )?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
        let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
        let ct = cipher
            .encrypt(&nonce, plaintext.as_ref())
            .map_err(|e| AppError::Crypto(format!("Bundle encryption failed: {e}")))?;
        Ok(BundleEnvelope {
            format: BUNDLE_FORMAT.into(),
            version: BUNDLE_VERSION,
            mode: "encrypted".into(),
            exported_at: Some(Utc::now().to_rfc3339()),
            payload: None,
            kdf: Some("argon2id".into()),
            m_cost_kib: Some(BUNDLE_ARGON2_M_COST_KIB),
            t_cost: Some(BUNDLE_ARGON2_T_COST),
            p_cost: Some(BUNDLE_ARGON2_P_COST),
            salt_b64: Some(BASE64.encode(salt)),
            nonce_b64: Some(BASE64.encode(nonce.as_slice())),
            ciphertext_b64: Some(BASE64.encode(ct)),
        })
    })();
    plaintext.zeroize();
    passphrase.zeroize();
    res
}

fn decrypt_payload_bytes(env: &BundleEnvelope, mut passphrase: String) -> Result<Vec<u8>, AppError> {
    let res = (|| -> Result<Vec<u8>, AppError> {
        if passphrase.is_empty() {
            return Err(AppError::InvalidInput(
                "Passphrase is required to open an encrypted workspace bundle".into(),
            ));
        }
        if env.kdf.as_deref() != Some("argon2id") {
            return Err(AppError::Crypto("Unsupported bundle KDF".into()));
        }
        let salt_vec = BASE64
            .decode(env.salt_b64.as_deref().unwrap_or(""))
            .map_err(|_| AppError::Crypto("Corrupted bundle salt".into()))?;
        let salt: [u8; 16] = salt_vec
            .try_into()
            .map_err(|_| AppError::Crypto("Invalid bundle salt length".into()))?;
        let nonce_vec = BASE64
            .decode(env.nonce_b64.as_deref().unwrap_or(""))
            .map_err(|_| AppError::Crypto("Corrupted bundle nonce".into()))?;
        if nonce_vec.len() != 12 {
            return Err(AppError::Crypto("Invalid bundle nonce length".into()));
        }
        let ct = BASE64
            .decode(env.ciphertext_b64.as_deref().unwrap_or(""))
            .map_err(|_| AppError::Crypto("Corrupted bundle ciphertext".into()))?;

        let m = env.m_cost_kib.unwrap_or(BUNDLE_ARGON2_M_COST_KIB);
        let t = env.t_cost.unwrap_or(BUNDLE_ARGON2_T_COST);
        let p = env.p_cost.unwrap_or(BUNDLE_ARGON2_P_COST);
        let key = derive_bundle_key(&passphrase, &salt, m, t, p)?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()));

        cipher
            .decrypt(Nonce::from_slice(&nonce_vec), ct.as_ref())
            .map_err(|_| AppError::Crypto("Wrong passphrase or corrupted workspace bundle".into()))
    })();
    passphrase.zeroize();
    res
}

fn validate_bundle_file_path(path: &Path, must_exist: bool) -> Result<(), AppError> {
    let s = path.to_string_lossy();
    if s.trim().is_empty() || s.contains('\0') {
        return Err(AppError::InvalidInput("Invalid bundle file path".into()));
    }
    if must_exist {
        let meta = fs::metadata(path)
            .map_err(|e| AppError::InvalidInput(format!("Failed to read bundle file: {e}")))?;
        if !meta.is_file() {
            return Err(AppError::InvalidInput(
                "Bundle path must be a regular file".into(),
            ));
        }
        if meta.len() > MAX_BUNDLE_BYTES {
            return Err(AppError::InvalidInput(
                "Workspace bundle exceeds 16 MB limit".into(),
            ));
        }
    }
    Ok(())
}

fn read_envelope(path: &Path) -> Result<BundleEnvelope, AppError> {
    validate_bundle_file_path(path, true)?;
    let raw = fs::read_to_string(path)?;
    let env: BundleEnvelope = serde_json::from_str(&raw)
        .map_err(|e| AppError::InvalidInput(format!("Invalid workspace bundle JSON: {e}")))?;
    if env.format != BUNDLE_FORMAT || env.version != BUNDLE_VERSION {
        return Err(AppError::InvalidInput(format!(
            "Unsupported bundle format or version: {} v{}",
            env.format, env.version
        )));
    }
    if env.mode != "sanitized" && env.mode != "encrypted" {
        return Err(AppError::InvalidInput(format!(
            "Unsupported bundle mode: {}",
            env.mode
        )));
    }
    Ok(env)
}

async fn resolve_payload(
    env: &BundleEnvelope,
    passphrase: Option<String>,
) -> Result<BundlePayload, AppError> {
    if env.mode == "sanitized" {
        return env
            .payload
            .clone()
            .ok_or_else(|| AppError::InvalidInput("Sanitized bundle is missing payload".into()));
    }
    let env_clone = env.clone();
    let pass = passphrase.unwrap_or_default();
    let mut pt = tokio::task::spawn_blocking(move || decrypt_payload_bytes(&env_clone, pass))
        .await
        .map_err(|e| AppError::Crypto(format!("Decrypt worker failed: {e}")))??;
    let parsed: Result<BundlePayload, AppError> = serde_json::from_slice(&pt)
        .map_err(|e| AppError::InvalidInput(format!("Corrupted bundle payload JSON: {e}")));
    pt.zeroize();
    parsed
}

pub async fn export_bundle(
    storage: &LocalStorage,
    vault: &LocalVault,
    opts: &WorkspaceBundleExportOptions,
) -> Result<WorkspaceBundleExportResult, AppError> {
    let mode = opts.mode.trim().to_ascii_lowercase();
    if mode != "sanitized" && mode != "encrypted" {
        return Err(AppError::InvalidInput(format!(
            "Unsupported export mode: {} (expected sanitized or encrypted)",
            opts.mode
        )));
    }
    let out_path = Path::new(opts.output_path.trim());
    validate_bundle_file_path(out_path, false)?;

    let include_secrets = mode == "encrypted";
    let groups = if opts.include_connections {
        storage.list_connection_groups()?
    } else {
        Vec::new()
    };

    let mut connections = Vec::new();
    if opts.include_connections {
        for summary in storage.list_connections()? {
            let (password, ssh_secret, proxy_password) = if include_secrets {
                if let Some(full) = storage.get_connection(&summary.id)? {
                    let p = match full.encrypted_password.as_deref() {
                        Some(enc) => Some(vault.decrypt_secret(enc)?),
                        None => None,
                    };
                    let s = match full.encrypted_ssh_secret.as_deref() {
                        Some(enc) => Some(vault.decrypt_secret(enc)?),
                        None => None,
                    };
                    let px = match full.encrypted_proxy_password.as_deref() {
                        Some(enc) => Some(vault.decrypt_secret(enc)?),
                        None => None,
                    };
                    (p, s, px)
                } else {
                    (None, None, None)
                }
            } else {
                (None, None, None)
            };
            connections.push(BundleConnection {
                id: summary.id,
                group_id: summary.group_id,
                name: summary.name,
                db_type: summary.db_type,
                host: summary.host,
                port: summary.port,
                username: summary.username,
                database_name: summary.database_name,
                color_tag: summary.color_tag,
                read_only: summary.read_only,
                options_json: summary.options_json,
                password,
                ssh_secret,
                proxy_password,
            });
        }
    }

    let snippets = if opts.include_snippets {
        storage.list_snippets()?
    } else {
        Vec::new()
    };
    let task_profiles = if opts.include_task_profiles {
        storage.list_task_profiles()?
    } else {
        Vec::new()
    };
    let settings: HashMap<String, String> = if opts.include_settings {
        storage
            .get_all_settings()?
            .into_iter()
            .filter(|(k, _)| ALLOWED_EXPORT_SETTING_KEYS.contains(&k.as_str()))
            .collect()
    } else {
        HashMap::new()
    };

    let groups_count = groups.len();
    let connections_count = connections.len();
    let snippets_count = snippets.len();
    let task_profiles_count = task_profiles.len();
    let settings_count = settings.len();

    let payload = BundlePayload {
        exported_at: Utc::now().to_rfc3339(),
        includes_secrets: include_secrets,
        groups,
        connections,
        snippets,
        task_profiles,
        settings,
    };

    let envelope = if include_secrets {
        let pass = opts.passphrase.clone().unwrap_or_default();
        let pt = serde_json::to_vec(&payload)
            .map_err(|e| AppError::Crypto(format!("Failed to serialize bundle payload: {e}")))?;
        drop(payload);
        tokio::task::spawn_blocking(move || encrypt_payload_bytes(pt, pass))
            .await
            .map_err(|e| AppError::Crypto(format!("Encrypt worker failed: {e}")))??
    } else {
        BundleEnvelope {
            format: BUNDLE_FORMAT.into(),
            version: BUNDLE_VERSION,
            mode: "sanitized".into(),
            exported_at: Some(payload.exported_at.clone()),
            payload: Some(payload),
            kdf: None,
            m_cost_kib: None,
            t_cost: None,
            p_cost: None,
            salt_b64: None,
            nonce_b64: None,
            ciphertext_b64: None,
        }
    };

    let mut json_bytes = serde_json::to_vec_pretty(&envelope)
        .map_err(|e| AppError::Storage(format!("Failed to serialize bundle: {e}")))?;
    let bytes_written = json_bytes.len() as u64;
    let out_buf = out_path.to_path_buf();
    let out_display = out_buf.to_string_lossy().into_owned();
    let write_res = tokio::task::spawn_blocking(move || -> Result<(), AppError> {
        use std::io::Write;
        if let Some(parent) = out_buf.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut opts_fs = fs::OpenOptions::new();
        opts_fs.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts_fs.mode(0o600);
        }
        let mut f = opts_fs.open(&out_buf)?;
        f.write_all(&json_bytes)?;
        f.sync_all()?;
        json_bytes.zeroize();
        Ok(())
    })
    .await
    .map_err(|e| AppError::Storage(format!("Bundle write worker failed: {e}")))?;
    write_res?;

    Ok(WorkspaceBundleExportResult {
        output_path: out_display,
        mode,
        bytes_written,
        groups_count,
        connections_count,
        snippets_count,
        task_profiles_count,
        settings_count,
    })
}

pub async fn preview_bundle(
    input_path: &str,
    passphrase: Option<String>,
) -> Result<WorkspaceBundlePreview, AppError> {
    let owned_path = input_path.trim().to_string();
    let env = tokio::task::spawn_blocking(move || read_envelope(Path::new(&owned_path)))
        .await
        .map_err(|e| AppError::Storage(format!("Bundle read worker failed: {e}")))??;
    let payload = resolve_payload(&env, passphrase).await?;
    Ok(WorkspaceBundlePreview {
        mode: env.mode,
        exported_at: payload.exported_at.clone(),
        groups_count: payload.groups.len(),
        connections_count: payload.connections.len(),
        snippets_count: payload.snippets.len(),
        task_profiles_count: payload.task_profiles.len(),
        settings_count: payload.settings.len(),
        includes_secrets: payload.includes_secrets,
    })
}

pub async fn import_bundle(
    storage: &LocalStorage,
    vault: &LocalVault,
    opts: &WorkspaceBundleImportOptions,
) -> Result<WorkspaceBundleImportResult, AppError> {
    let strategy = opts.conflict_strategy.trim().to_ascii_lowercase();
    if strategy != "skip" && strategy != "overwrite" {
        return Err(AppError::InvalidInput(format!(
            "Invalid conflict strategy: {} (expected skip or overwrite)",
            opts.conflict_strategy
        )));
    }
    let owned_path = opts.input_path.trim().to_string();
    let env = tokio::task::spawn_blocking(move || read_envelope(Path::new(&owned_path)))
        .await
        .map_err(|e| AppError::Storage(format!("Bundle read worker failed: {e}")))??;
    let payload = resolve_payload(&env, opts.passphrase.clone()).await?;

    let overwrite = strategy == "overwrite";
    let existing_group_ids: HashSet<String> = storage
        .list_connection_groups()?
        .into_iter()
        .map(|g| g.id)
        .collect();
    let existing_conn_ids: HashSet<String> = storage
        .list_connections()?
        .into_iter()
        .map(|c| c.id)
        .collect();
    let existing_snippet_ids: HashSet<String> = storage
        .list_snippets()?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let existing_task_ids: HashSet<String> = storage
        .list_task_profiles()?
        .into_iter()
        .map(|t| t.id)
        .collect();

    let mut known_group_ids = existing_group_ids.clone();
    let mut groups_imported = 0usize;
    let mut connections_imported = 0usize;
    let mut snippets_imported = 0usize;
    let mut task_profiles_imported = 0usize;
    let mut settings_imported = 0usize;
    let mut skipped = 0usize;

    for g in &payload.groups {
        if existing_group_ids.contains(&g.id) && !overwrite {
            skipped += 1;
            continue;
        }
        storage.save_connection_group(&g.id, &g.name, Some(g.sort_order))?;
        known_group_ids.insert(g.id.clone());
        groups_imported += 1;
    }

    for c in &payload.connections {
        let db_type = DbType::from_str_name(&c.db_type)?;
        if c.id.trim().is_empty() || c.name.trim().is_empty() || c.host.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Connection id, name, and host cannot be empty in bundle".into(),
            ));
        }
        if c.host.contains('\0') {
            return Err(AppError::InvalidInput(format!(
                "Invalid host for connection '{}'",
                c.name
            )));
        }
        if db_type != DbType::Sqlite && !(1..=65535).contains(&c.port) {
            return Err(AppError::InvalidInput(format!(
                "Invalid port {} for connection '{}'",
                c.port, c.name
            )));
        }
        if !(0..=65535).contains(&c.port) {
            return Err(AppError::InvalidInput(format!(
                "Invalid port {} for connection '{}'",
                c.port, c.name
            )));
        }
        if c.options_json.len() > 65_536 {
            return Err(AppError::InvalidInput(format!(
                "options_json too large for connection '{}'",
                c.name
            )));
        }
        let parsed_opts: serde_json::Value = serde_json::from_str(&c.options_json).map_err(|e| {
            AppError::InvalidInput(format!(
                "Invalid options_json for connection '{}': {e}",
                c.name
            ))
        })?;
        if !parsed_opts.is_object() {
            return Err(AppError::InvalidInput(format!(
                "options_json must be an object for connection '{}'",
                c.name
            )));
        }
        // Validate typed ConnectionOptions shape as well.
        let _: ConnectionOptions = serde_json::from_value(parsed_opts).map_err(|e| {
            AppError::InvalidInput(format!(
                "Invalid ConnectionOptions for connection '{}': {e}",
                c.name
            ))
        })?;
        if existing_conn_ids.contains(&c.id) && !overwrite {
            skipped += 1;
            continue;
        }
        let group_id = c
            .group_id
            .as_deref()
            .filter(|gid| known_group_ids.contains(*gid))
            .map(ToOwned::to_owned);
        let rec = UpsertConnectionRecord {
            id: c.id.clone(),
            group_id,
            name: c.name.clone(),
            db_type: c.db_type.clone(),
            host: c.host.clone(),
            port: c.port,
            username: c.username.clone(),
            database_name: c.database_name.clone(),
            color_tag: c.color_tag.clone(),
            read_only: c.read_only,
            options_json: c.options_json.clone(),
        };
        let pw_upd = match c.password.as_deref() {
            Some(p) if !p.is_empty() => PasswordUpdate::Set(Some(vault.encrypt_secret(p)?)),
            _ if payload.includes_secrets && overwrite => PasswordUpdate::Set(None),
            _ => PasswordUpdate::KeepExisting,
        };
        let ssh_upd = match c.ssh_secret.as_deref() {
            Some(s) if !s.is_empty() => PasswordUpdate::Set(Some(vault.encrypt_secret(s)?)),
            _ if payload.includes_secrets && overwrite => PasswordUpdate::Set(None),
            _ => PasswordUpdate::KeepExisting,
        };
        let proxy_upd = match c.proxy_password.as_deref() {
            Some(px) if !px.is_empty() => PasswordUpdate::Set(Some(vault.encrypt_secret(px)?)),
            _ if payload.includes_secrets && overwrite => PasswordUpdate::Set(None),
            _ => PasswordUpdate::KeepExisting,
        };
        storage.save_connection(&rec, pw_upd, ssh_upd, proxy_upd)?;
        connections_imported += 1;
    }

    for s in &payload.snippets {
        if existing_snippet_ids.contains(&s.id) && !overwrite {
            skipped += 1;
            continue;
        }
        storage.save_snippet(&UpsertSnippetRecord {
            id: s.id.clone(),
            title: s.title.clone(),
            description: s.description.clone(),
            sql_text: s.sql_text.clone(),
            tags: s.tags.clone(),
        })?;
        snippets_imported += 1;
    }

    for tp in &payload.task_profiles {
        if existing_task_ids.contains(&tp.id) && !overwrite {
            skipped += 1;
            continue;
        }
        // Strip output_path from imported task profiles so untrusted bundles cannot pre-seed
        // arbitrary filesystem write targets.
        let sanitized_config = if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&tp.config_json) {
            if let Some(obj) = val.as_object_mut() {
                obj.remove("output_path");
            }
            serde_json::to_string(&val).unwrap_or_else(|_| "{}".into())
        } else {
            return Err(AppError::InvalidInput(format!(
                "Invalid config_json in task profile '{}'",
                tp.name
            )));
        };
        storage.save_task_profile(&UpsertTaskProfileRecord {
            id: tp.id.clone(),
            name: tp.name.clone(),
            kind: tp.kind.clone(),
            description: tp.description.clone(),
            config_json: sanitized_config,
        })?;
        task_profiles_imported += 1;
    }

    let existing_settings = storage.get_all_settings()?;
    for (k, v) in &payload.settings {
        if !ALLOWED_EXPORT_SETTING_KEYS.contains(&k.as_str()) {
            continue;
        }
        if k == "mcp.config" {
            let mcp_cfg: crate::mcp::McpConfig = serde_json::from_str(v).map_err(|e| {
                AppError::InvalidInput(format!("Invalid mcp.config in bundle: {e}"))
            })?;
            mcp_cfg.validate()?;
        }
        if existing_settings.contains_key(k) && !overwrite {
            skipped += 1;
            continue;
        }
        storage.set_setting(k, v)?;
        settings_imported += 1;
    }

    Ok(WorkspaceBundleImportResult {
        groups_imported,
        connections_imported,
        snippets_imported,
        task_profiles_imported,
        settings_imported,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn setup_workspace(tag: &str) -> (std::path::PathBuf, LocalStorage, LocalVault) {
        let dir = std::env::temp_dir().join(format!("dbcat-bundle-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let storage = LocalStorage::open(&dir.join("dbcat.db")).unwrap();
        let vault = LocalVault::load_or_create(&dir.join("vault.key")).unwrap();
        (dir, storage, vault)
    }

    #[tokio::test]
    async fn sanitized_export_strips_all_secrets_and_disallowed_settings() {
        let (dir, storage, vault) = setup_workspace("san");
        storage.set_setting("theme", "dark").unwrap();
        storage.set_setting("ai.secrets_enc", "SECRET_AI").unwrap();
        storage.set_setting("mcp.token_enc", "SECRET_MCP").unwrap();
        storage.set_setting("workspace.session", "DRAFT_SQL").unwrap();
        storage.save_connection_group("g1", "Prod", None).unwrap();
        let enc_pw = vault.encrypt_secret("super_secret_db_pw").unwrap();
        storage
            .save_connection(
                &UpsertConnectionRecord {
                    id: "c1".into(),
                    group_id: Some("g1".into()),
                    name: "Primary".into(),
                    db_type: "postgres".into(),
                    host: "127.0.0.1".into(),
                    port: 5432,
                    username: "app".into(),
                    database_name: Some("main".into()),
                    color_tag: None,
                    read_only: false,
                    options_json: "{}".into(),
                },
                PasswordUpdate::Set(Some(enc_pw)),
                PasswordUpdate::Set(None),
                PasswordUpdate::Set(None),
            )
            .unwrap();

        let out_file = dir.join("sanitized.json");
        let res = export_bundle(
            &storage,
            &vault,
            &WorkspaceBundleExportOptions {
                output_path: out_file.to_string_lossy().into_owned(),
                mode: "sanitized".into(),
                passphrase: None,
                include_connections: true,
                include_snippets: true,
                include_task_profiles: true,
                include_settings: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(res.settings_count, 1);
        let raw = fs::read_to_string(&out_file).unwrap();
        assert!(!raw.contains("super_secret_db_pw"));
        assert!(!raw.contains("SECRET_AI"));
        assert!(!raw.contains("SECRET_MCP"));
        assert!(!raw.contains("DRAFT_SQL"));

        // Overwrite import preserves existing local password in sanitized mode
        let imp = import_bundle(
            &storage,
            &vault,
            &WorkspaceBundleImportOptions {
                input_path: out_file.to_string_lossy().into_owned(),
                passphrase: None,
                conflict_strategy: "overwrite".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(imp.connections_imported, 1);
        let stored = storage.get_connection("c1").unwrap().unwrap();
        assert_eq!(
            vault
                .decrypt_secret(stored.encrypted_password.as_deref().unwrap())
                .unwrap(),
            "super_secret_db_pw"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn encrypted_bundle_round_trip_and_tamper_rejection() {
        let (src_dir, src_storage, src_vault) = setup_workspace("src");
        let (dst_dir, dst_storage, dst_vault) = setup_workspace("dst");

        let enc_pw = src_vault.encrypt_secret("top_secret_pw!").unwrap();
        src_storage
            .save_connection(
                &UpsertConnectionRecord {
                    id: "c1".into(),
                    group_id: None,
                    name: "Encrypted Conn".into(),
                    db_type: "mysql".into(),
                    host: "db.internal".into(),
                    port: 3306,
                    username: "admin".into(),
                    database_name: None,
                    color_tag: None,
                    read_only: true,
                    options_json: "{}".into(),
                },
                PasswordUpdate::Set(Some(enc_pw)),
                PasswordUpdate::Set(None),
                PasswordUpdate::Set(None),
            )
            .unwrap();
        src_storage
            .save_task_profile(&UpsertTaskProfileRecord {
                id: "t1".into(),
                name: "Backup".into(),
                kind: "export_table".into(),
                description: "".into(),
                config_json: r#"{"table":"orders"}"#.into(),
            })
            .unwrap();

        let bundle_path = src_dir.join("backup.dbcat.json");
        export_bundle(
            &src_storage,
            &src_vault,
            &WorkspaceBundleExportOptions {
                output_path: bundle_path.to_string_lossy().into_owned(),
                mode: "encrypted".into(),
                passphrase: Some("my-strong-pass".into()),
                include_connections: true,
                include_snippets: true,
                include_task_profiles: true,
                include_settings: true,
            },
        )
        .await
        .unwrap();

        let raw = fs::read_to_string(&bundle_path).unwrap();
        assert!(!raw.contains("top_secret_pw!"));
        assert!(!raw.contains("Encrypted Conn"));

        // Wrong passphrase rejected
        assert!(
            preview_bundle(&bundle_path.to_string_lossy(), Some("wrong-pass".into()))
                .await
                .is_err()
        );

        let prev = preview_bundle(&bundle_path.to_string_lossy(), Some("my-strong-pass".into()))
            .await
            .unwrap();
        assert!(prev.includes_secrets);
        assert_eq!(prev.connections_count, 1);
        assert_eq!(prev.task_profiles_count, 1);

        let imp = import_bundle(
            &dst_storage,
            &dst_vault,
            &WorkspaceBundleImportOptions {
                input_path: bundle_path.to_string_lossy().into_owned(),
                passphrase: Some("my-strong-pass".into()),
                conflict_strategy: "skip".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(imp.connections_imported, 1);
        assert_eq!(imp.task_profiles_imported, 1);

        let stored = dst_storage.get_connection("c1").unwrap().unwrap();
        assert_eq!(
            dst_vault
                .decrypt_secret(stored.encrypted_password.as_deref().unwrap())
                .unwrap(),
            "top_secret_pw!"
        );

        // Re-importing with skip skips existing items
        let imp2 = import_bundle(
            &dst_storage,
            &dst_vault,
            &WorkspaceBundleImportOptions {
                input_path: bundle_path.to_string_lossy().into_owned(),
                passphrase: Some("my-strong-pass".into()),
                conflict_strategy: "skip".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(imp2.connections_imported, 0);
        assert!(imp2.skipped >= 2);

        let _ = fs::remove_dir_all(&src_dir);
        let _ = fs::remove_dir_all(&dst_dir);
    }
}
