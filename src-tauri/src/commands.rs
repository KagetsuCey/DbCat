use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;
use zeroize::Zeroize;

use crate::crypto::VaultStatus;
use crate::driver::clickhouse;
use crate::driver::ddl;
use crate::driver::manager::{ActiveConnection, CancelHandle, DriverBackend};
use crate::driver::mongo::{self, MongoHandle};
use crate::driver::mssql;
use crate::driver::mutate;
use crate::driver::mysql;
use crate::driver::postgres;
use crate::driver::redis::{
    self, RedisCollectionMutation, RedisCommandOutput, RedisCreateKeyInput, RedisDbInfo,
    RedisHandle, RedisKeyDetail, RedisScanResult, RedisServerInfo,
};
use crate::driver::sql_split::{
    analyze_destructive_statements_with_opts, split_sql_statements_with_lex, SqlLexOptions,
};
use crate::driver::sqlite;
use crate::driver::transfer::{
    self, ExportOptions, ImportFormat, ImportPreview, ImportResult, ImportTableInput,
    SqlImportResult, TransferProgress, TransferResult,
};
use crate::driver::transfer_multi;
use crate::driver::{
    ClickHouseTableStats, ColumnInfo, ConnectionConfig, ConnectionOptions, DatabaseObjects,
    DbType, DestructiveWarning, ExplainPlanResponse, IndexInfo, MongoCommandResponse,
    MongoFindResponse, MongoTransferResult, MutationResult, ObjectDefinitionResponse, PingResult,
    ProcessInfo, ProxyConfig, QueryExecutionResponse, SshConfig, TableDesignDraft, TableFilter,
    TableMaintenanceAction, TableMutation, TablePageResponse, TableSort, TlsMode,
};
use crate::error::AppError;
use crate::navicat::{self, NcxConnectionPreview};
use crate::storage::{
    ConnectionGroup, ConnectionSummary, NewQueryHistoryRecord, PasswordUpdate, QueryHistoryItem,
    SqlSnippet, UpsertConnectionRecord, UpsertSnippetRecord, SETTING_WORKSPACE_SESSION,
};
use crate::AppState;

const MAX_SQL_LENGTH: usize = 2_000_000;

#[derive(Debug, Serialize)]
pub struct RuntimeInfo {
    pub app_version: String,
    pub data_dir: String,
    pub webview_dir: String,
    pub logs_dir: String,
    pub is_debug: bool,
    pub platform: String,
    pub arch: String,
    pub encryption_mode: String,
    pub supported_drivers: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SaveConnectionInput {
    pub id: Option<String>,
    pub group_id: Option<String>,
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// `None` keeps existing password on edit; `Some("")` clears password;
    /// `Some(non_empty)` encrypts and saves the new password.
    pub password: Option<String>,
    pub database_name: Option<String>,
    pub color_tag: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default)]
    pub ssh: SshConfig,
    pub ssh_secret: Option<String>,
    #[serde(default)]
    pub proxy: ProxyConfig,
    pub proxy_password: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TestConnectionInput {
    pub id: Option<String>,
    pub db_type: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub database_name: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default)]
    pub ssh: SshConfig,
    pub ssh_secret: Option<String>,
    #[serde(default)]
    pub proxy: ProxyConfig,
    pub proxy_password: Option<String>,
}

fn default_timeout_secs() -> u64 {
    10
}

fn validate_connection_fields(
    name: Option<&str>,
    db_type: DbType,
    host: &str,
    port: u16,
    username: &str,
) -> Result<(), AppError> {
    if let Some(n) = name {
        if n.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Connection name cannot be empty".into(),
            ));
        }
    }
    if db_type == DbType::Sqlite {
        if host.trim().is_empty() || host.contains('\0') {
            return Err(AppError::InvalidInput(
                "SQLite database file path cannot be empty".into(),
            ));
        }
        return Ok(());
    }
    if host.trim().is_empty() {
        return Err(AppError::InvalidInput("Host cannot be empty".into()));
    }
    if port == 0 {
        return Err(AppError::InvalidInput(
            "Port must be between 1 and 65535".into(),
        ));
    }
    if !matches!(db_type, DbType::Redis | DbType::Mongo) && username.trim().is_empty() {
        return Err(AppError::InvalidInput("Username cannot be empty".into()));
    }
    Ok(())
}

fn ensure_unlocked(state: &AppState) -> Result<(), AppError> {
    if state.vault.status().is_locked {
        return Err(AppError::Crypto("Vault is locked".into()));
    }
    Ok(())
}

fn resolve_secret_input(
    state: &State<'_, AppState>,
    raw: Option<String>,
) -> Result<PasswordUpdate, AppError> {
    match raw {
        None => Ok(PasswordUpdate::KeepExisting),
        Some(s) if s.is_empty() => Ok(PasswordUpdate::Set(None)),
        Some(mut s) => {
            let res = state.vault.encrypt_secret(&s);
            s.zeroize();
            Ok(PasswordUpdate::Set(Some(res?)))
        }
    }
}

fn ensure_path_outside_data_dir(state: &AppState, raw_path: &str) -> Result<(), AppError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(AppError::InvalidInput("Output path cannot be empty".into()));
    }
    let candidate = std::path::Path::new(trimmed);
    let root_canon = std::fs::canonicalize(&state.paths.root)
        .unwrap_or_else(|_| state.paths.root.clone());
    // Walk up until we find an existing ancestor so non-existent output files are also checked.
    let mut ancestor = candidate.to_path_buf();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        let Some(name) = ancestor.file_name() else {
            break;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        ancestor = parent.to_path_buf();
    }
    let mut resolved = std::fs::canonicalize(&ancestor).unwrap_or(ancestor);
    for seg in suffix.into_iter().rev() {
        resolved.push(seg);
    }
    if resolved.starts_with(&root_canon) {
        return Err(AppError::InvalidInput(
            "Refusing to write exported files inside the DbCat portable data directory".into(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_secret_reuse_on_endpoint_change(
    saved: &crate::storage::StoredConnectionRecord,
    db_type: DbType,
    host: &str,
    port: u16,
    username: &str,
    ssh: &SshConfig,
    proxy: &ProxyConfig,
    db_pw_is_none: bool,
    ssh_pw_is_none: bool,
    proxy_pw_is_none: bool,
) -> Result<(), AppError> {
    let saved_opts: ConnectionOptions =
        serde_json::from_str(&saved.options_json).unwrap_or_default();
    let db_changed = !saved.db_type.eq_ignore_ascii_case(db_type.as_str())
        || !saved.host.trim().eq_ignore_ascii_case(host.trim())
        || saved.port != port as i64
        || saved.username.trim() != username.trim();
    if db_changed && saved.encrypted_password.is_some() && db_pw_is_none {
        return Err(AppError::InvalidInput(
            "Connection endpoint changed; please re-enter or clear the database password".into(),
        ));
    }
    let ssh_changed = !saved_opts.ssh.host.trim().eq_ignore_ascii_case(ssh.host.trim())
        || saved_opts.ssh.port != ssh.port
        || saved_opts.ssh.username.trim() != ssh.username.trim();
    if ssh_changed && saved.encrypted_ssh_secret.is_some() && ssh_pw_is_none {
        return Err(AppError::InvalidInput(
            "SSH endpoint changed; please re-enter or clear the SSH secret".into(),
        ));
    }
    let proxy_changed = saved_opts.proxy.proxy_type != proxy.proxy_type
        || !saved_opts.proxy.host.trim().eq_ignore_ascii_case(proxy.host.trim())
        || saved_opts.proxy.port != proxy.port;
    if proxy_changed && saved.encrypted_proxy_password.is_some() && proxy_pw_is_none {
        return Err(AppError::InvalidInput(
            "Proxy endpoint changed; please re-enter or clear the proxy password".into(),
        ));
    }
    Ok(())
}

fn decrypt_optional(
    state: &State<'_, AppState>,
    enc: Option<&str>,
) -> Result<Option<String>, AppError> {
    match enc {
        Some(e) => Ok(Some(state.vault.decrypt_secret(e)?)),
        None => Ok(None),
    }
}

fn resolve_connection_config(
    state: &State<'_, AppState>,
    id: &str,
) -> Result<ConnectionConfig, AppError> {
    let record = state
        .storage
        .get_connection(id)?
        .ok_or_else(|| AppError::NotFound(format!("Connection not found: {id}")))?;

    let db_type = DbType::from_str_name(&record.db_type)?;
    let password = decrypt_optional(state, record.encrypted_password.as_deref())?;
    let ssh_secret = decrypt_optional(state, record.encrypted_ssh_secret.as_deref())?;
    let proxy_password = decrypt_optional(state, record.encrypted_proxy_password.as_deref())?;
    let options: ConnectionOptions =
        serde_json::from_str(&record.options_json).unwrap_or_default();

    Ok(ConnectionConfig {
        id: record.id,
        db_type,
        host: record.host,
        port: u16::try_from(record.port).unwrap_or_else(|_| db_type.default_port()),
        username: record.username,
        password,
        ssh_secret,
        proxy_password,
        database: record.database_name,
        read_only: record.read_only,
        options,
    })
}

async fn ensure_active_connection(
    state: &State<'_, AppState>,
    connection_id: &str,
) -> Result<ActiveConnection, AppError> {
    ensure_unlocked(state)?;
    if let Some(conn) = state.connections.get_connection(connection_id).await {
        return Ok(conn);
    }
    let config = resolve_connection_config(state, connection_id)?;
    state.connections.connect(&config).await?;
    state
        .connections
        .get_connection(connection_id)
        .await
        .ok_or_else(|| AppError::Driver("Failed to acquire active connection".into()))
}

#[tauri::command]
pub fn get_runtime_info(state: State<'_, AppState>) -> RuntimeInfo {
    let status = state.vault.status();
    RuntimeInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: state.paths.root.to_string_lossy().into_owned(),
        webview_dir: state.paths.webview_dir.to_string_lossy().into_owned(),
        logs_dir: state.paths.logs_dir.to_string_lossy().into_owned(),
        is_debug: state.paths.is_debug,
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        encryption_mode: if status.mode == "master_password" {
            "master_password (Argon2id + ChaCha20-Poly1305)".to_string()
        } else {
            "portable (ChaCha20-Poly1305)".to_string()
        },
        supported_drivers: vec![
            DbType::Mysql.display_name().to_string(),
            DbType::Mariadb.display_name().to_string(),
            DbType::Postgres.display_name().to_string(),
            DbType::Sqlite.display_name().to_string(),
            DbType::Redis.display_name().to_string(),
            DbType::Clickhouse.display_name().to_string(),
            DbType::Mssql.display_name().to_string(),
            DbType::Mongo.display_name().to_string(),
        ],
    }
}

#[tauri::command]
pub fn get_vault_status(state: State<'_, AppState>) -> VaultStatus {
    state.vault.status()
}

#[tauri::command]
pub async fn unlock_vault(
    state: State<'_, AppState>,
    mut password: String,
) -> Result<(), AppError> {
    let vault = state.vault.clone();
    tokio::task::spawn_blocking(move || {
        let res = vault.unlock(&password);
        password.zeroize();
        res
    })
    .await
    .map_err(|e| AppError::Crypto(format!("Vault unlock task failed: {e}")))?
}

#[tauri::command]
pub async fn enable_master_password(
    state: State<'_, AppState>,
    mut new_password: String,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let vault = state.vault.clone();
    tokio::task::spawn_blocking(move || {
        let res = vault.enable_master_password(&new_password);
        new_password.zeroize();
        res
    })
    .await
    .map_err(|e| AppError::Crypto(format!("Vault update task failed: {e}")))?
}

#[tauri::command]
pub async fn change_master_password(
    state: State<'_, AppState>,
    mut current_password: String,
    mut new_password: String,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let vault = state.vault.clone();
    tokio::task::spawn_blocking(move || {
        let res = vault.change_master_password(&current_password, &new_password);
        current_password.zeroize();
        new_password.zeroize();
        res
    })
    .await
    .map_err(|e| AppError::Crypto(format!("Vault update task failed: {e}")))?
}

#[tauri::command]
pub async fn disable_master_password(
    state: State<'_, AppState>,
    mut current_password: String,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let vault = state.vault.clone();
    tokio::task::spawn_blocking(move || {
        let res = vault.disable_master_password(&current_password);
        current_password.zeroize();
        res
    })
    .await
    .map_err(|e| AppError::Crypto(format!("Vault update task failed: {e}")))?
}

#[tauri::command]
pub async fn lock_vault(state: State<'_, AppState>) -> Result<(), AppError> {
    state.vault.lock()?;
    state.connections.disconnect_all().await;
    Ok(())
}

#[tauri::command]
pub fn list_ssh_known_hosts(
    state: State<'_, AppState>,
) -> Result<Vec<crate::driver::tunnel::SshKnownHost>, AppError> {
    ensure_unlocked(&state)?;
    crate::driver::tunnel::list_known_hosts()
}

#[tauri::command]
pub fn remove_ssh_known_host(
    state: State<'_, AppState>,
    endpoint: String,
) -> Result<bool, AppError> {
    ensure_unlocked(&state)?;
    crate::driver::tunnel::remove_known_host(&endpoint)
}

#[tauri::command]
pub fn clear_ssh_known_hosts(state: State<'_, AppState>) -> Result<usize, AppError> {
    ensure_unlocked(&state)?;
    crate::driver::tunnel::clear_known_hosts()
}

const PRE_UNLOCK_ALLOWED_SETTINGS: &[&str] = &["theme", "accent", "locale"];

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<HashMap<String, String>, AppError> {
    let mut map = state.storage.get_all_settings()?;
    map.remove(crate::mcp::SETTING_MCP_TOKEN_ENC);
    map.remove(crate::mcp::SETTING_MCP_OAUTH_GRANTS_ENC);
    map.remove(crate::ai::SETTING_AI_SECRETS_ENC);
    if state.vault.status().is_locked {
        map.retain(|k, _| PRE_UNLOCK_ALLOWED_SETTINGS.contains(&k.as_str()));
        return Ok(map);
    }
    if let Some(session_val) = map.get(SETTING_WORKSPACE_SESSION).cloned() {
        if session_val.starts_with("v1:") {
            match state.vault.decrypt_secret(&session_val) {
                Ok(plain) => {
                    map.insert(SETTING_WORKSPACE_SESSION.to_string(), plain);
                }
                Err(_) => {
                    map.remove(SETTING_WORKSPACE_SESSION);
                }
            }
        }
    }
    Ok(map)
}

#[tauri::command]
pub fn set_setting(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), AppError> {
    if matches!(
        key.as_str(),
        crate::mcp::SETTING_MCP_TOKEN_ENC
            | crate::mcp::SETTING_MCP_OAUTH_GRANTS_ENC
            | crate::mcp::SETTING_MCP_CONFIG
            | crate::ai::SETTING_AI_SECRETS_ENC
            | crate::ai::SETTING_AI_PROFILES
            | crate::scheduler::SETTING_SCHEDULER_ENABLED
    ) {
        return Err(AppError::InvalidInput(
            "Cannot overwrite internal or managed setting directly".into(),
        ));
    }
    if state.vault.status().is_locked && !PRE_UNLOCK_ALLOWED_SETTINGS.contains(&key.as_str()) {
        return Err(AppError::Crypto("Vault is locked".into()));
    }
    if key == SETTING_WORKSPACE_SESSION {
        ensure_unlocked(&state)?;
        let enc = state.vault.encrypt_secret(&value)?;
        return state.storage.set_setting(&key, &enc);
    }
    state.storage.set_setting(&key, &value)
}

#[derive(Debug, Deserialize)]
pub struct SaveConnectionGroupInput {
    pub id: Option<String>,
    pub name: String,
    pub sort_order: Option<i64>,
}

#[tauri::command]
pub fn list_connection_groups(state: State<'_, AppState>) -> Result<Vec<ConnectionGroup>, AppError> {
    ensure_unlocked(&state)?;
    state.storage.list_connection_groups()
}

#[tauri::command]
pub fn save_connection_group(
    state: State<'_, AppState>,
    input: SaveConnectionGroupInput,
) -> Result<ConnectionGroup, AppError> {
    ensure_unlocked(&state)?;
    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    state
        .storage
        .save_connection_group(&id, &input.name, input.sort_order)
}

#[tauri::command]
pub fn delete_connection_group(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.storage.delete_connection_group(&id)
}

#[tauri::command]
pub fn move_connection_to_group(
    state: State<'_, AppState>,
    connection_id: String,
    group_id: Option<String>,
) -> Result<ConnectionSummary, AppError> {
    ensure_unlocked(&state)?;
    state
        .storage
        .move_connection_to_group(&connection_id, group_id.as_deref())
}

#[tauri::command]
pub fn list_connections(state: State<'_, AppState>) -> Result<Vec<ConnectionSummary>, AppError> {
    ensure_unlocked(&state)?;
    state.storage.list_connections()
}

#[tauri::command]
pub async fn save_connection(
    state: State<'_, AppState>,
    input: SaveConnectionInput,
) -> Result<ConnectionSummary, AppError> {
    ensure_unlocked(&state)?;
    let db_type = DbType::from_str_name(&input.db_type)?;
    validate_connection_fields(
        Some(&input.name),
        db_type,
        &input.host,
        input.port,
        &input.username,
    )?;

    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let is_sqlite = db_type == DbType::Sqlite;
    if !is_sqlite {
        if let Some(existing) = state.storage.get_connection(&id)? {
            validate_secret_reuse_on_endpoint_change(
                &existing,
                db_type,
                &input.host,
                input.port,
                &input.username,
                &input.ssh,
                &input.proxy,
                input.password.is_none(),
                input.ssh_secret.is_none(),
                input.proxy_password.is_none(),
            )?;
        }
    }
    let db_pw_update = if is_sqlite {
        PasswordUpdate::Set(None)
    } else {
        resolve_secret_input(&state, input.password)?
    };
    let ssh_update = if is_sqlite {
        PasswordUpdate::Set(None)
    } else {
        resolve_secret_input(&state, input.ssh_secret)?
    };
    let proxy_update = if is_sqlite {
        PasswordUpdate::Set(None)
    } else {
        resolve_secret_input(&state, input.proxy_password)?
    };

    let options = if is_sqlite {
        ConnectionOptions {
            tls_mode: TlsMode::Disabled,
            accept_invalid_certs: false,
            ca_cert_path: None,
            connect_timeout_secs: input.connect_timeout_secs.clamp(2, 120),
            ssh: SshConfig::default(),
            proxy: ProxyConfig::default(),
        }
    } else {
        ConnectionOptions {
            tls_mode: input.tls_mode,
            accept_invalid_certs: input.accept_invalid_certs,
            ca_cert_path: input
                .ca_cert_path
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            connect_timeout_secs: input.connect_timeout_secs.clamp(2, 120),
            ssh: input.ssh,
            proxy: input.proxy,
        }
    };
    let options_json = serde_json::to_string(&options)
        .map_err(|e| AppError::InvalidInput(format!("Invalid options: {e}")))?;

    let summary = state.storage.save_connection(
        &UpsertConnectionRecord {
            id: id.clone(),
            group_id: input.group_id.filter(|s| !s.trim().is_empty()),
            name: input.name.trim().to_string(),
            db_type: db_type.as_str().to_string(),
            host: input.host.trim().to_string(),
            port: if is_sqlite { 0 } else { input.port as i64 },
            username: if is_sqlite {
                String::new()
            } else {
                input.username.trim().to_string()
            },
            database_name: if is_sqlite {
                None
            } else {
                input
                    .database_name
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            },
            color_tag: input.color_tag.filter(|s| !s.trim().is_empty()),
            read_only: input.read_only,
            options_json,
        },
        db_pw_update,
        ssh_update,
        proxy_update,
    )?;

    state.connections.disconnect(&id).await;
    Ok(summary)
}

#[tauri::command]
pub async fn delete_connection(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.connections.disconnect(&id).await;
    state.storage.delete_connection(&id)
}

#[tauri::command]
pub async fn test_connection(
    state: State<'_, AppState>,
    input: TestConnectionInput,
) -> Result<PingResult, AppError> {
    ensure_unlocked(&state)?;
    let db_type = DbType::from_str_name(&input.db_type)?;
    validate_connection_fields(None, db_type, &input.host, input.port, &input.username)?;

    let saved = if let Some(id) = input.id.as_deref().filter(|s| !s.trim().is_empty()) {
        state.storage.get_connection(id)?
    } else {
        None
    };

    if let Some(ref existing) = saved {
        validate_secret_reuse_on_endpoint_change(
            existing,
            db_type,
            &input.host,
            input.port,
            &input.username,
            &input.ssh,
            &input.proxy,
            input.password.is_none(),
            input.ssh_secret.is_none(),
            input.proxy_password.is_none(),
        )?;
    }

    let pick_secret = |raw: Option<String>, fallback: Option<&str>| -> Result<Option<String>, AppError> {
        match raw {
            Some(s) if !s.is_empty() => Ok(Some(s)),
            Some(_) => Ok(None),
            None => decrypt_optional(&state, fallback),
        }
    };

    let password = pick_secret(
        input.password,
        saved.as_ref().and_then(|s| s.encrypted_password.as_deref()),
    )?;
    let ssh_secret = pick_secret(
        input.ssh_secret,
        saved.as_ref().and_then(|s| s.encrypted_ssh_secret.as_deref()),
    )?;
    let proxy_password = pick_secret(
        input.proxy_password,
        saved
            .as_ref()
            .and_then(|s| s.encrypted_proxy_password.as_deref()),
    )?;

    let config = ConnectionConfig {
        id: input.id.unwrap_or_else(|| "test".into()),
        db_type,
        host: input.host.trim().to_string(),
        port: input.port,
        username: input.username.trim().to_string(),
        password,
        ssh_secret,
        proxy_password,
        database: input
            .database_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        read_only: input.read_only,
        options: ConnectionOptions {
            tls_mode: input.tls_mode,
            accept_invalid_certs: input.accept_invalid_certs,
            ca_cert_path: input
                .ca_cert_path
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            connect_timeout_secs: input.connect_timeout_secs.clamp(2, 120),
            ssh: input.ssh,
            proxy: input.proxy,
        },
    };

    match config.db_type {
        DbType::Mysql | DbType::Mariadb => mysql::ping_config(&config).await,
        DbType::Postgres => postgres::ping_config(&config).await,
        DbType::Sqlite => sqlite::ping_config(&config).await,
        DbType::Redis => redis::ping_config(&config).await,
        DbType::Clickhouse => clickhouse::ping_config(&config).await,
        DbType::Mssql => mssql::ping_config(&config).await,
        DbType::Mongo => mongo::ping_config(&config).await,
    }
}

#[tauri::command]
pub async fn connect_connection(
    state: State<'_, AppState>,
    id: String,
) -> Result<PingResult, AppError> {
    ensure_unlocked(&state)?;
    let config = resolve_connection_config(&state, &id)?;
    state.connections.connect(&config).await
}

#[tauri::command]
pub async fn disconnect_connection(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.connections.disconnect(&id).await;
    Ok(())
}

#[tauri::command]
pub async fn list_databases(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Vec<String>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::list_databases(pool).await,
        DriverBackend::Postgres(handle) => postgres::list_databases(handle).await,
        DriverBackend::Sqlite(handle) => sqlite::list_databases(handle).await,
        DriverBackend::Redis(handle) => redis::list_databases(handle).await,
        DriverBackend::ClickHouse(handle) => clickhouse::list_databases(handle).await,
        DriverBackend::Mssql(handle) => mssql::list_databases(handle).await,
        DriverBackend::Mongo(handle) => mongo::list_databases(handle).await,
    }
}

#[tauri::command]
pub async fn list_schemas(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
) -> Result<Vec<String>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Postgres(handle) => postgres::list_schemas(handle, &database).await,
        DriverBackend::Mssql(handle) => mssql::list_schemas(handle, &database).await,
        DriverBackend::Mysql(_)
        | DriverBackend::Sqlite(_)
        | DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mongo(_) => Ok(Vec::new()),
    }
}

#[tauri::command]
pub async fn list_database_objects(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
) -> Result<DatabaseObjects, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::list_database_objects(pool, &database).await,
        DriverBackend::Postgres(handle) => {
            postgres::list_database_objects(handle, &database, schema.as_deref()).await
        }
        DriverBackend::Sqlite(handle) => sqlite::list_database_objects(handle, &database).await,
        DriverBackend::ClickHouse(handle) => {
            clickhouse::list_database_objects(handle, &database).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::list_database_objects(handle, &database, schema.as_deref()).await
        }
        DriverBackend::Mongo(handle) => mongo::list_database_objects(handle, &database).await,
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "SQL objects are not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub async fn list_table_columns(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
) -> Result<Vec<ColumnInfo>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::list_table_columns(pool, &database, &table).await,
        DriverBackend::Postgres(handle) => {
            postgres::list_table_columns(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::list_table_columns(handle, &database, &table).await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::list_table_columns(handle, &database, &table).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::list_table_columns(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Mongo(handle) => {
            mongo::list_table_columns(handle, &database, &table).await
        }
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "Table columns are not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub async fn list_table_indexes(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
) -> Result<Vec<IndexInfo>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::list_table_indexes(pool, &database, &table).await,
        DriverBackend::Postgres(handle) => {
            postgres::list_table_indexes(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::list_table_indexes(handle, &database, &table).await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::list_table_indexes(handle, &database, &table).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::list_table_indexes(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Mongo(handle) => {
            mongo::list_table_indexes(handle, &database, &table).await
        }
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "Table indexes are not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub async fn get_table_ddl(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
) -> Result<String, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::get_table_ddl(pool, &database, &table).await,
        DriverBackend::Postgres(handle) => {
            postgres::get_table_ddl(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Sqlite(handle) => sqlite::get_table_ddl(handle, &database, &table).await,
        DriverBackend::ClickHouse(handle) => {
            clickhouse::get_table_ddl(handle, &database, &table).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::get_table_ddl(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Mongo(handle) => mongo::get_table_ddl(handle, &database, &table).await,
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "Table DDL is not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub async fn get_object_definition(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    object_type: String,
    name: String,
    schema: Option<String>,
) -> Result<ObjectDefinitionResponse, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    let normalized_type = object_type.trim().to_ascii_lowercase();
    let ddl = match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::get_object_definition(pool, &database, &normalized_type, &name).await?
        }
        DriverBackend::Postgres(handle) => {
            postgres::get_object_definition(
                handle,
                &database,
                schema.as_deref(),
                &normalized_type,
                &name,
            )
            .await?
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::get_object_definition(handle, &database, &normalized_type, &name).await?
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::get_object_definition(handle, &database, &normalized_type, &name).await?
        }
        DriverBackend::Mssql(handle) => {
            mssql::get_object_definition(
                handle,
                &database,
                schema.as_deref(),
                &normalized_type,
                &name,
            )
            .await?
        }
        DriverBackend::Mongo(handle) => {
            mongo::get_table_ddl(handle, &database, &name).await?
        }
        DriverBackend::Redis(_) => {
            return Err(AppError::InvalidInput(
                "Object definitions are not applicable to Redis connections".into(),
            ));
        }
    };
    Ok(ObjectDefinitionResponse {
        object_type: normalized_type,
        name,
        ddl,
        editable: !active.read_only,
        read_only: active.read_only,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn browse_table(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    page: u32,
    page_size: u32,
    filters: Option<Vec<TableFilter>>,
    sort: Option<TableSort>,
    schema: Option<String>,
) -> Result<TablePageResponse, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::browse_table(
                pool,
                &database,
                &table,
                page,
                page_size,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
            )
            .await
        }
        DriverBackend::Postgres(handle) => {
            postgres::browse_table(
                handle,
                &database,
                schema.as_deref(),
                &table,
                page,
                page_size,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::browse_table(
                handle,
                &database,
                &table,
                page,
                page_size,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
            )
            .await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::browse_table(
                handle,
                &database,
                &table,
                page,
                page_size,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
            )
            .await
        }
        DriverBackend::Mssql(handle) => {
            mssql::browse_table(
                handle,
                &database,
                schema.as_deref(),
                &table,
                page,
                page_size,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
            )
            .await
        }
        DriverBackend::Mongo(handle) => {
            mongo::browse_table(
                handle,
                &database,
                &table,
                page,
                page_size,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
            )
            .await
        }
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "SQL table browsing is not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub fn preview_table_mutations(
    database: String,
    table: String,
    mutations: Vec<TableMutation>,
    schema: Option<String>,
    db_type: Option<String>,
) -> Result<Vec<String>, AppError> {
    let dt = db_type
        .as_deref()
        .and_then(|s| DbType::from_str_name(s).ok())
        .unwrap_or(DbType::Mysql);
    match dt {
        DbType::Mysql | DbType::Mariadb => {
            mutate::preview_mutations_sql(&database, &table, &mutations)
        }
        DbType::Postgres => postgres::preview_mutations_sql(schema.as_deref(), &table, &mutations),
        DbType::Sqlite => sqlite::preview_mutations_sql(&database, &table, &mutations),
        DbType::Mssql => mssql::preview_mutations_sql(schema.as_deref(), &table, &mutations),
        DbType::Redis | DbType::Clickhouse | DbType::Mongo => Err(AppError::InvalidInput(
            "SQL mutation preview is not supported for this connection type".into(),
        )),
    }
}

#[tauri::command]
pub async fn apply_table_mutations(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    mutations: Vec<TableMutation>,
    schema: Option<String>,
) -> Result<MutationResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mutate::apply_mutations(pool, active.read_only, &database, &table, &mutations).await
        }
        DriverBackend::Postgres(handle) => {
            postgres::apply_mutations(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                &table,
                &mutations,
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::apply_mutations(handle, active.read_only, &database, &table, &mutations).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::apply_mutations(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                &table,
                &mutations,
            )
            .await
        }
        DriverBackend::Redis(_) | DriverBackend::ClickHouse(_) | DriverBackend::Mongo(_) => {
            Err(AppError::InvalidInput(
                "Row mutations are not supported for this connection type".into(),
            ))
        }
    }
}

#[tauri::command]
pub async fn get_table_design(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
) -> Result<TableDesignDraft, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::get_table_design(pool, &database, &table).await,
        DriverBackend::Postgres(handle) => {
            postgres::get_table_design(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::Sqlite(handle) => sqlite::get_table_design(handle, &database, &table).await,
        DriverBackend::Mssql(handle) => {
            mssql::get_table_design(handle, &database, schema.as_deref(), &table).await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::get_table_design(handle, &database, &table).await
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Visual table designer is not supported for this connection type".into(),
        )),
    }
}

#[tauri::command]
pub fn preview_table_design_ddl(
    database: String,
    original: Option<TableDesignDraft>,
    draft: TableDesignDraft,
    schema: Option<String>,
    db_type: Option<String>,
) -> Result<Vec<String>, AppError> {
    let dt = db_type
        .as_deref()
        .and_then(|s| DbType::from_str_name(s).ok())
        .unwrap_or(DbType::Mysql);
    match dt {
        DbType::Mysql | DbType::Mariadb => match original.as_ref() {
            Some(orig) => ddl::generate_alter_table_sql(&database, orig, &draft),
            None => Ok(vec![ddl::generate_create_table_sql(&database, &draft)?]),
        },
        DbType::Postgres => match original.as_ref() {
            Some(orig) => postgres::generate_alter_table_sql(schema.as_deref(), orig, &draft),
            None => postgres::generate_create_table_sql(schema.as_deref(), &draft),
        },
        DbType::Sqlite => match original.as_ref() {
            Some(orig) => sqlite::generate_alter_table_sql(&database, orig, &draft),
            None => sqlite::generate_create_table_sql(&database, &draft),
        },
        DbType::Mssql => match original.as_ref() {
            Some(orig) => mssql::generate_alter_table_sql(schema.as_deref(), orig, &draft),
            None => mssql::generate_create_table_sql(schema.as_deref(), &draft),
        },
        DbType::Clickhouse => match original.as_ref() {
            Some(orig) => clickhouse::generate_alter_table_sql(&database, orig, &draft),
            None => clickhouse::generate_create_table_sql(&database, &draft),
        },
        DbType::Redis | DbType::Mongo => Err(AppError::InvalidInput(
            "Table DDL preview is not supported for this connection type".into(),
        )),
    }
}

#[tauri::command]
pub async fn apply_table_design(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    original: Option<TableDesignDraft>,
    draft: TableDesignDraft,
    schema: Option<String>,
) -> Result<Vec<String>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::apply_table_design(pool, active.read_only, &database, original.as_ref(), &draft)
                .await
        }
        DriverBackend::Postgres(handle) => {
            postgres::apply_table_design(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                original.as_ref(),
                &draft,
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::apply_table_design(handle, active.read_only, &database, original.as_ref(), &draft)
                .await
        }
        DriverBackend::Mssql(handle) => {
            mssql::apply_table_design(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                original.as_ref(),
                &draft,
            )
            .await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::apply_table_design(
                handle,
                active.read_only,
                &database,
                original.as_ref(),
                &draft,
            )
            .await
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Visual table design DDL is not supported for this connection type".into(),
        )),
    }
}

#[tauri::command]
pub async fn table_maintenance(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    action: TableMaintenanceAction,
    schema: Option<String>,
) -> Result<String, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::table_maintenance(pool, active.read_only, &database, &table, &action).await
        }
        DriverBackend::Postgres(handle) => {
            postgres::table_maintenance(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                &table,
                &action,
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::table_maintenance(handle, active.read_only, &database, &table, &action).await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::table_maintenance(handle, active.read_only, &database, &table, &action)
                .await
        }
        DriverBackend::Mssql(handle) => {
            mssql::table_maintenance(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                &table,
                &action,
            )
            .await
        }
        DriverBackend::Mongo(handle) => {
            mongo::table_maintenance(handle, active.read_only, &database, &table, &action).await
        }
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "SQL table maintenance is not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub fn analyze_sql_risks(sql: String, db_type: Option<String>) -> Result<Vec<DestructiveWarning>, AppError> {
    if sql.len() > MAX_SQL_LENGTH {
        return Err(AppError::InvalidInput(
            "SQL payload exceeds maximum allowed size".into(),
        ));
    }
    let dt = db_type
        .as_deref()
        .and_then(|s| DbType::from_str_name(s).ok())
        .unwrap_or(DbType::Mysql);
    let lex_opts = SqlLexOptions::for_db_type(dt);
    let mut statements = split_sql_statements_with_lex(&sql, lex_opts);
    if dt == DbType::Mssql {
        statements = mssql::split_tsql_batches(&statements);
    }
    Ok(analyze_destructive_statements_with_opts(&statements, lex_opts))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn execute_sql(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    sql: String,
    query_id: String,
    max_rows: Option<usize>,
    confirm_destructive: Option<bool>,
    schema: Option<String>,
) -> Result<QueryExecutionResponse, AppError> {
    if sql.len() > MAX_SQL_LENGTH {
        return Err(AppError::InvalidInput(
            "SQL payload exceeds maximum allowed size".into(),
        ));
    }

    let active = ensure_active_connection(&state, &connection_id).await?;
    let lex_opts = SqlLexOptions::for_db_type(active.db_type);
    let mut statements = split_sql_statements_with_lex(&sql, lex_opts);
    if active.db_type == DbType::Mssql {
        statements = mssql::split_tsql_batches(&statements);
    }
    if statements.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }

    let warnings = analyze_destructive_statements_with_opts(&statements, lex_opts);
    if !warnings.is_empty() && confirm_destructive != Some(true) {
        return Err(AppError::InvalidInput(
            "Destructive SQL requires explicit confirmation".into(),
        ));
    }

    let started = Instant::now();
    let manager = state.connections.clone();

    let exec_result = match &active.backend {
        DriverBackend::Mysql(pool) => {
            let (tx, rx) = tokio::sync::oneshot::channel::<u32>();
            let qid = query_id.clone();
            let cfg = active.config.clone();
            let lport = active.local_port;
            let reg_handle = tokio::spawn({
                let manager = manager.clone();
                async move {
                    if let Ok(thread_id) = rx.await {
                        manager
                            .register_running_query(
                                qid,
                                CancelHandle::Mysql {
                                    config: cfg,
                                    local_port: lport,
                                    thread_id,
                                },
                            )
                            .await;
                    }
                }
            });
            let res = mysql::execute_statements(
                pool,
                active.read_only,
                database.as_deref(),
                &statements,
                max_rows,
                move |thread_id| {
                    let _ = tx.send(thread_id);
                },
            )
            .await;
            let _ = reg_handle.await;
            res
        }
        DriverBackend::Postgres(handle) => {
            let (tx, rx) = tokio::sync::oneshot::channel::<tokio_postgres::CancelToken>();
            let qid = query_id.clone();
            let cfg = handle.config.clone();
            let lport = handle.local_port;
            let reg_handle = tokio::spawn({
                let manager = manager.clone();
                async move {
                    if let Ok(cancel_token) = rx.await {
                        manager
                            .register_running_query(
                                qid,
                                CancelHandle::Postgres {
                                    cancel_token,
                                    config: cfg,
                                    local_port: lport,
                                },
                            )
                            .await;
                    }
                }
            });
            let res = postgres::execute_statements(
                handle,
                active.read_only,
                database.as_deref(),
                schema.as_deref(),
                &statements,
                max_rows,
                move |token| {
                    let _ = tx.send(token);
                },
            )
            .await;
            let _ = reg_handle.await;
            res
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::execute_statements(handle, active.read_only, &statements, max_rows).await
        }
        DriverBackend::ClickHouse(handle) => {
            manager
                .register_running_query(
                    query_id.clone(),
                    CancelHandle::ClickHouse {
                        handle: handle.clone(),
                        query_id_prefix: query_id.clone(),
                    },
                )
                .await;
            clickhouse::execute_statements(
                handle,
                active.read_only,
                database.as_deref(),
                &statements,
                max_rows,
                &query_id,
            )
            .await
        }
        DriverBackend::Mssql(handle) => {
            let (tx, rx) = tokio::sync::oneshot::channel::<i32>();
            let qid = query_id.clone();
            let h_clone = handle.clone();
            let reg_handle = tokio::spawn({
                let manager = manager.clone();
                async move {
                    if let Ok(spid) = rx.await {
                        if spid > 50 {
                            manager
                                .register_running_query(
                                    qid,
                                    CancelHandle::Mssql {
                                        handle: h_clone,
                                        spid,
                                    },
                                )
                                .await;
                        }
                    }
                }
            });
            let res = mssql::execute_statements(
                handle,
                active.read_only,
                database.as_deref(),
                &statements,
                max_rows,
                move |spid| {
                    let _ = tx.send(spid);
                },
            )
            .await;
            let _ = reg_handle.await;
            res
        }
        DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Use the MongoDB browser or command console for MongoDB connections".into(),
        )),
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "Use the Redis command console for Redis connections".into(),
        )),
    };

    state.connections.unregister_running_query(&query_id).await;

    let total_duration_ms = started.elapsed().as_millis() as u64;
    let history_sql: String = sql.trim().chars().take(4000).collect();

    match exec_result {
        Ok(results) => {
            let total_rows: i64 = results.iter().map(|r| r.rows.len() as i64).sum();
            let _ = state.storage.insert_query_history(&NewQueryHistoryRecord {
                id: Uuid::new_v4().to_string(),
                connection_id: Some(connection_id),
                database_name: database,
                sql_text: history_sql,
                duration_ms: Some(total_duration_ms as i64),
                row_count: Some(total_rows),
                status: "success".into(),
                error_message: None,
            });
            Ok(QueryExecutionResponse {
                query_id,
                executed_statements: results.len(),
                results,
                total_duration_ms,
            })
        }
        Err(err) => {
            let _ = state.storage.insert_query_history(&NewQueryHistoryRecord {
                id: Uuid::new_v4().to_string(),
                connection_id: Some(connection_id),
                database_name: database,
                sql_text: history_sql,
                duration_ms: Some(total_duration_ms as i64),
                row_count: None,
                status: "error".into(),
                error_message: Some(err.to_string()),
            });
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn cancel_query(
    state: State<'_, AppState>,
    query_id: String,
) -> Result<bool, AppError> {
    ensure_unlocked(&state)?;
    state.connections.cancel_query(&query_id).await
}

#[tauri::command]
pub fn list_query_history(
    state: State<'_, AppState>,
    connection_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<QueryHistoryItem>, AppError> {
    ensure_unlocked(&state)?;
    state
        .storage
        .list_query_history(connection_id.as_deref(), limit.unwrap_or(100))
}

#[tauri::command]
pub fn clear_query_history(
    state: State<'_, AppState>,
    connection_id: Option<String>,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.storage.clear_query_history(connection_id.as_deref())
}

fn emit_progress(app: &AppHandle, progress: TransferProgress) {
    let _ = app.emit("transfer-progress", &progress);
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_table(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    filters: Option<Vec<TableFilter>>,
    sort: Option<TableSort>,
    options: ExportOptions,
    output_path: String,
    task_id: String,
    schema: Option<String>,
) -> Result<TransferResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    ensure_path_outside_data_dir(&state, &output_path)?;
    let flag = state.transfers.register(task_id.clone()).await;
    let path = std::path::PathBuf::from(output_path.trim());
    let app_cb = app.clone();
    let res = match &active.backend {
        DriverBackend::Mysql(pool) => {
            transfer::export_table(
                pool,
                active.read_only,
                &database,
                &table,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Postgres(handle) => {
            transfer_multi::export_table_pg(
                handle,
                &database,
                schema.as_deref(),
                &table,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            transfer_multi::export_table_sqlite(
                handle,
                &database,
                &table,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Mssql(handle) => {
            transfer_multi::export_table_mssql(
                handle,
                &database,
                schema.as_deref(),
                &table,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::ClickHouse(handle) => {
            transfer_multi::export_table_clickhouse(
                handle,
                &database,
                &table,
                filters.as_deref().unwrap_or(&[]),
                sort.as_ref(),
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Table export is not yet supported for this connection type".into(),
        )),
    };
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "export".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: Some(table),
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_query(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    sql: String,
    options: ExportOptions,
    output_path: String,
    task_id: String,
    schema: Option<String>,
) -> Result<TransferResult, AppError> {
    if sql.len() > MAX_SQL_LENGTH {
        return Err(AppError::InvalidInput(
            "SQL payload exceeds maximum allowed size".into(),
        ));
    }
    let active = ensure_active_connection(&state, &connection_id).await?;
    ensure_path_outside_data_dir(&state, &output_path)?;
    let flag = state.transfers.register(task_id.clone()).await;
    let path = std::path::PathBuf::from(output_path.trim());
    let app_cb = app.clone();
    let res = match &active.backend {
        DriverBackend::Mysql(pool) => {
            transfer::export_query(
                pool,
                active.read_only,
                database.as_deref(),
                &sql,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Postgres(handle) => {
            transfer_multi::export_query_pg(
                handle,
                active.read_only,
                database.as_deref(),
                schema.as_deref(),
                &sql,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            transfer_multi::export_query_sqlite(
                handle,
                active.read_only,
                &sql,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Mssql(handle) => {
            transfer_multi::export_query_mssql(
                handle,
                active.read_only,
                database.as_deref(),
                &sql,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::ClickHouse(handle) => {
            transfer_multi::export_query_clickhouse(
                handle,
                active.read_only,
                database.as_deref(),
                &sql,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "SQL query export is not yet supported for this connection type".into(),
        )),
    };
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "export".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: None,
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_database_sql(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    tables: Vec<String>,
    options: ExportOptions,
    output_path: String,
    task_id: String,
    schema: Option<String>,
) -> Result<TransferResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    ensure_path_outside_data_dir(&state, &output_path)?;
    let flag = state.transfers.register(task_id.clone()).await;
    let path = std::path::PathBuf::from(output_path.trim());
    let app_cb = app.clone();
    let res = match &active.backend {
        DriverBackend::Mysql(pool) => {
            transfer::export_database_sql(
                pool,
                active.read_only,
                &database,
                &tables,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Postgres(handle) => {
            transfer_multi::export_database_sql_pg(
                handle,
                &database,
                schema.as_deref(),
                &tables,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            transfer_multi::export_database_sql_sqlite(
                handle,
                &database,
                &tables,
                &options,
                &path,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "SQL dump export is not yet supported for this connection type".into(),
        )),
    };
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "export".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: Some(database),
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

#[tauri::command]
pub async fn preview_import_file(
    state: State<'_, AppState>,
    file_path: String,
    format: ImportFormat,
    csv_delimiter: Option<String>,
    has_header: Option<bool>,
    sheet_name: Option<String>,
) -> Result<ImportPreview, AppError> {
    ensure_unlocked(&state)?;
    let delim = csv_delimiter.unwrap_or_else(|| ",".into());
    let header = has_header.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        transfer::preview_import_file(
            std::path::Path::new(file_path.trim()),
            format,
            &delim,
            header,
            sheet_name.as_deref(),
        )
    })
    .await
    .map_err(|e| AppError::Storage(format!("Preview task failed: {e}")))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_table_data(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    input: ImportTableInput,
    task_id: String,
    schema: Option<String>,
) -> Result<ImportResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    let flag = state.transfers.register(task_id.clone()).await;
    let app_cb = app.clone();
    let res = match &active.backend {
        DriverBackend::Mysql(pool) => {
            transfer::import_table_data(
                pool,
                active.read_only,
                &database,
                &table,
                &input,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Postgres(handle) => {
            transfer_multi::import_table_data_pg(
                handle,
                active.read_only,
                &database,
                schema.as_deref(),
                &table,
                &input,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            transfer_multi::import_table_data_sqlite(
                handle,
                active.read_only,
                &database,
                &table,
                &input,
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Table data import is not yet supported for this connection type".into(),
        )),
    };
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "import".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: Some(table),
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_sql_file(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    file_path: String,
    continue_on_error: Option<bool>,
    task_id: String,
    schema: Option<String>,
) -> Result<SqlImportResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    let flag = state.transfers.register(task_id.clone()).await;
    let path = std::path::PathBuf::from(file_path.trim());
    let app_cb = app.clone();
    let res = match &active.backend {
        DriverBackend::Mysql(pool) => {
            transfer::import_sql_file(
                pool,
                active.read_only,
                database.as_deref(),
                &path,
                continue_on_error.unwrap_or(false),
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Postgres(handle) => {
            transfer_multi::import_sql_file_pg(
                handle,
                active.read_only,
                database.as_deref(),
                schema.as_deref(),
                &path,
                continue_on_error.unwrap_or(false),
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            transfer_multi::import_sql_file_sqlite(
                handle,
                active.read_only,
                &path,
                continue_on_error.unwrap_or(false),
                &task_id,
                &flag,
                move |p| emit_progress(&app_cb, p),
            )
            .await
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "SQL file import is not yet supported for this connection type".into(),
        )),
    };
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "import".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: None,
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

#[tauri::command]
pub async fn cancel_transfer(state: State<'_, AppState>, task_id: String) -> Result<bool, AppError> {
    ensure_unlocked(&state)?;
    Ok(state.transfers.cancel(&task_id).await)
}

#[tauri::command]
pub async fn preview_ncx_file(
    state: State<'_, AppState>,
    file_path: String,
) -> Result<Vec<NcxConnectionPreview>, AppError> {
    ensure_unlocked(&state)?;
    tokio::task::spawn_blocking(move || {
        let parsed = navicat::parse_ncx_file(std::path::Path::new(file_path.trim()))?;
        Ok(parsed.into_iter().map(|c| c.preview.clone()).collect())
    })
    .await
    .map_err(|e| AppError::Storage(format!("NCX preview task failed: {e}")))?
}

#[tauri::command]
pub async fn import_ncx_connections(
    state: State<'_, AppState>,
    file_path: String,
    selected_indices: Vec<usize>,
) -> Result<Vec<ConnectionSummary>, AppError> {
    ensure_unlocked(&state)?;
    let parsed = tokio::task::spawn_blocking(move || {
        navicat::parse_ncx_file(std::path::Path::new(file_path.trim()))
    })
    .await
    .map_err(|e| AppError::Storage(format!("NCX import task failed: {e}")))??;

    let mut group_cache: HashMap<String, String> = HashMap::new();
    let mut saved = Vec::new();
    for entry in parsed {
        if !selected_indices.contains(&entry.preview.index) || !entry.preview.supported {
            continue;
        }
        let Some(db_type) = entry.preview.db_type.clone() else {
            continue;
        };
        let is_sqlite = db_type == "sqlite";
        if entry.preview.host.trim().is_empty() || (!is_sqlite && entry.preview.port == 0) {
            continue;
        }
        let resolved_group_id = if let Some(ref gname) = entry.preview.group_name {
            let cache_key = gname.trim().to_lowercase();
            if let Some(id) = group_cache.get(&cache_key) {
                Some(id.clone())
            } else {
                let grp = state.storage.find_or_create_group_by_name(gname)?;
                group_cache.insert(cache_key, grp.id.clone());
                Some(grp.id)
            }
        } else {
            None
        };
        let default_user = match db_type.as_str() {
            "postgres" => "postgres",
            "sqlite" | "redis" => "",
            _ => "root",
        };
        let db_pw_update = match entry.password.as_deref().filter(|p| !p.is_empty()) {
            Some(pw) => PasswordUpdate::Set(Some(state.vault.encrypt_secret(pw)?)),
            None => PasswordUpdate::Set(None),
        };
        let ssh_pw_update = match entry.ssh_secret.as_deref().filter(|p| !p.is_empty()) {
            Some(pw) => PasswordUpdate::Set(Some(state.vault.encrypt_secret(pw)?)),
            None => PasswordUpdate::Set(None),
        };
        let options = ConnectionOptions {
            tls_mode: if entry.preview.tls_enabled {
                TlsMode::Preferred
            } else {
                TlsMode::Disabled
            },
            accept_invalid_certs: false,
            ca_cert_path: entry.ca_cert_path.clone(),
            connect_timeout_secs: 10,
            ssh: SshConfig {
                enabled: entry.preview.ssh_enabled,
                host: entry.preview.ssh_host.clone().unwrap_or_default(),
                port: entry.ssh_port,
                username: entry.ssh_username.clone(),
                auth_type: entry.ssh_auth_type,
                private_key_path: entry.ssh_key_path.clone(),
            },
            proxy: ProxyConfig::default(),
        };
        let options_json = serde_json::to_string(&options)
            .map_err(|e| AppError::InvalidInput(format!("Invalid options: {e}")))?;

        let summary = state.storage.save_connection(
            &UpsertConnectionRecord {
                id: Uuid::new_v4().to_string(),
                group_id: resolved_group_id,
                name: entry.preview.name.clone(),
                db_type,
                host: entry.preview.host.clone(),
                port: entry.preview.port as i64,
                username: if entry.preview.username.is_empty() {
                    default_user.into()
                } else {
                    entry.preview.username.clone()
                },
                database_name: None,
                color_tag: Some("#38bdf8".into()),
                read_only: false,
                options_json,
            },
            db_pw_update,
            ssh_pw_update,
            PasswordUpdate::Set(None),
        )?;
        saved.push(summary);
    }

    Ok(saved)
}

#[derive(Debug, Deserialize)]
pub struct SaveSnippetInput {
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub sql_text: String,
    #[serde(default)]
    pub tags: String,
}

#[tauri::command]
pub fn list_snippets(state: State<'_, AppState>) -> Result<Vec<SqlSnippet>, AppError> {
    ensure_unlocked(&state)?;
    state.storage.list_snippets()
}

#[tauri::command]
pub fn save_snippet(
    state: State<'_, AppState>,
    input: SaveSnippetInput,
) -> Result<SqlSnippet, AppError> {
    ensure_unlocked(&state)?;
    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    state.storage.save_snippet(&UpsertSnippetRecord {
        id,
        title: input.title,
        description: input.description,
        sql_text: input.sql_text,
        tags: input.tags,
    })
}

#[tauri::command]
pub fn delete_snippet(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.storage.delete_snippet(&id)
}

#[tauri::command]
pub async fn explain_sql(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    sql: String,
    schema: Option<String>,
) -> Result<ExplainPlanResponse, AppError> {
    if sql.len() > MAX_SQL_LENGTH {
        return Err(AppError::InvalidInput(
            "SQL payload exceeds maximum allowed size".into(),
        ));
    }
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::explain_query(pool, active.read_only, database.as_deref(), &sql).await
        }
        DriverBackend::Postgres(handle) => {
            postgres::explain_query(
                handle,
                active.read_only,
                database.as_deref(),
                schema.as_deref(),
                &sql,
            )
            .await
        }
        DriverBackend::Sqlite(handle) => sqlite::explain_query(handle, active.read_only, &sql).await,
        DriverBackend::ClickHouse(handle) => {
            clickhouse::explain_query(handle, active.read_only, database.as_deref(), &sql).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::explain_query(handle, active.read_only, database.as_deref(), &sql).await
        }
        DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Use the MongoDB command console with { explain: ... } for MongoDB connections".into(),
        )),
        DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "EXPLAIN is not applicable to Redis connections".into(),
        )),
    }
}

#[tauri::command]
pub async fn list_processlist(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Vec<ProcessInfo>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::list_processlist(pool).await,
        DriverBackend::Postgres(handle) => postgres::list_processlist(handle).await,
        DriverBackend::Redis(handle) => redis::list_processlist(handle).await,
        DriverBackend::ClickHouse(handle) => clickhouse::list_processlist(handle).await,
        DriverBackend::Mssql(handle) => mssql::list_processlist(handle).await,
        DriverBackend::Mongo(handle) => mongo::list_processlist(handle).await,
        DriverBackend::Sqlite(_) => Err(AppError::InvalidInput(
            "Processlist is not supported for SQLite connections".into(),
        )),
    }
}

#[tauri::command]
pub async fn kill_session(
    state: State<'_, AppState>,
    connection_id: String,
    process_id: u64,
    query_only: bool,
) -> Result<(), AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::kill_session(pool, active.read_only, process_id, query_only).await
        }
        DriverBackend::Postgres(handle) => {
            postgres::kill_session(handle, active.read_only, process_id, query_only).await
        }
        DriverBackend::Redis(handle) => {
            redis::kill_session(handle, active.read_only, process_id).await
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::kill_session(handle, active.read_only, process_id).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::kill_session(handle, active.read_only, &process_id.to_string()).await
        }
        DriverBackend::Mongo(handle) => {
            mongo::kill_session(handle, active.read_only, &process_id.to_string()).await
        }
        DriverBackend::Sqlite(_) => Err(AppError::InvalidInput(
            "Processlist session termination is not supported for SQLite connections".into(),
        )),
    }
}

// ---------- Milestone 4B: Redis Commands ----------

async fn ensure_redis_handle(
    state: &State<'_, AppState>,
    connection_id: &str,
) -> Result<(RedisHandle, bool), AppError> {
    let active = ensure_active_connection(state, connection_id).await?;
    match active.backend {
        DriverBackend::Redis(handle) => Ok((handle, active.read_only)),
        _ => Err(AppError::InvalidInput(
            "Selected connection is not a Redis server".into(),
        )),
    }
}

#[tauri::command]
pub async fn redis_list_databases(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Vec<RedisDbInfo>, AppError> {
    let (handle, _) = ensure_redis_handle(&state, &connection_id).await?;
    redis::list_redis_databases(&handle).await
}

#[tauri::command]
pub async fn redis_scan_keys(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    cursor: String,
    pattern: String,
    count: Option<u32>,
    type_filter: Option<String>,
) -> Result<RedisScanResult, AppError> {
    let (handle, _) = ensure_redis_handle(&state, &connection_id).await?;
    redis::scan_keys(
        &handle,
        db,
        &cursor,
        &pattern,
        count.unwrap_or(200),
        type_filter.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn redis_get_key(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    key: String,
    limit: Option<usize>,
) -> Result<RedisKeyDetail, AppError> {
    let (handle, _) = ensure_redis_handle(&state, &connection_id).await?;
    redis::get_key_detail(&handle, db, &key, limit).await
}

#[tauri::command]
pub async fn redis_set_string(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    key: String,
    value: String,
    ttl_secs: Option<i64>,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::set_string_key(&handle, read_only, db, &key, &value, ttl_secs).await
}

#[tauri::command]
pub async fn redis_create_key(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    input: RedisCreateKeyInput,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::create_key(&handle, read_only, db, &input).await
}

#[tauri::command]
pub async fn redis_delete_keys(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    keys: Vec<String>,
) -> Result<u64, AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::delete_keys(&handle, read_only, db, &keys).await
}

#[tauri::command]
pub async fn redis_rename_key(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    old_key: String,
    new_key: String,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::rename_key(&handle, read_only, db, &old_key, &new_key).await
}

#[tauri::command]
pub async fn redis_update_ttl(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    key: String,
    ttl_secs: i64,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::update_ttl(&handle, read_only, db, &key, ttl_secs).await
}

#[tauri::command]
pub async fn redis_mutate_collection(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    key: String,
    mutation: RedisCollectionMutation,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::mutate_collection(&handle, read_only, db, &key, &mutation).await
}

#[tauri::command]
pub async fn redis_flush_db(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::flush_db(&handle, read_only, db).await
}

#[tauri::command]
pub async fn redis_execute_command(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    command_line: String,
    confirm_destructive: Option<bool>,
) -> Result<RedisCommandOutput, AppError> {
    let (handle, read_only) = ensure_redis_handle(&state, &connection_id).await?;
    redis::execute_console_command(
        &handle,
        read_only,
        db,
        &command_line,
        confirm_destructive.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn redis_get_server_info(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<RedisServerInfo, AppError> {
    let (handle, _) = ensure_redis_handle(&state, &connection_id).await?;
    redis::get_server_info(&handle).await
}

// ---------- Milestone 4C: Schema Diff Commands ----------

#[tauri::command]
pub async fn compare_schemas(
    state: State<'_, AppState>,
    source: crate::driver::schema_diff::SchemaEndpoint,
    target: crate::driver::schema_diff::SchemaEndpoint,
    options: Option<crate::driver::schema_diff::SchemaDiffOptions>,
) -> Result<crate::driver::schema_diff::SchemaDiffResult, AppError> {
    let source_conn = ensure_active_connection(&state, &source.connection_id).await?;
    let target_conn = ensure_active_connection(&state, &target.connection_id).await?;
    let opts = options.unwrap_or_default();
    crate::driver::schema_diff::compare_endpoints(
        &source_conn,
        &source,
        &target_conn,
        &target,
        &opts,
    )
    .await
}

#[tauri::command]
pub async fn apply_schema_diff(
    state: State<'_, AppState>,
    target: crate::driver::schema_diff::SchemaEndpoint,
    statements: Vec<String>,
    confirm_destructive: Option<bool>,
) -> Result<crate::driver::schema_diff::SchemaDiffApplyResult, AppError> {
    let target_conn = ensure_active_connection(&state, &target.connection_id).await?;
    crate::driver::schema_diff::apply_migration_statements(
        &target_conn,
        &target,
        &statements,
        confirm_destructive.unwrap_or(false),
    )
    .await
}

// ---------- Data Diff & Data Sync ----------

#[tauri::command]
pub async fn inspect_table_keys(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
) -> Result<crate::driver::data_diff::TableKeySuggestion, AppError> {
    let conn = ensure_active_connection(&state, &connection_id).await?;
    let endpoint = crate::driver::data_diff::DataEndpoint {
        connection_id,
        database,
        schema,
        table,
    };
    crate::driver::data_diff::inspect_table_keys(&conn, &endpoint).await
}

#[tauri::command]
pub async fn compare_table_data(
    app: AppHandle,
    state: State<'_, AppState>,
    source: crate::driver::data_diff::DataEndpoint,
    target: crate::driver::data_diff::DataEndpoint,
    options: Option<crate::driver::data_diff::DataDiffOptions>,
    task_id: String,
) -> Result<crate::driver::data_diff::DataDiffResult, AppError> {
    let source_conn = ensure_active_connection(&state, &source.connection_id).await?;
    let target_conn = ensure_active_connection(&state, &target.connection_id).await?;
    let flag = state.transfers.register(task_id.clone()).await;
    let opts = options.unwrap_or_default();
    let app_cb = app.clone();
    let res = crate::driver::data_diff::compare_table_data(
        &source_conn,
        &source,
        &target_conn,
        &target,
        &opts,
        &task_id,
        &flag,
        move |p| emit_progress(&app_cb, p),
    )
    .await;
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        let cancelled = err.to_string().to_ascii_lowercase().contains("cancelled");
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "export".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: None,
                done: true,
                cancelled,
                error: if cancelled {
                    None
                } else {
                    Some(err.to_string())
                },
            },
        );
    }
    res
}

#[tauri::command]
pub async fn preview_data_sync_sql(
    state: State<'_, AppState>,
    target: crate::driver::data_diff::DataEndpoint,
    mutations: Vec<TableMutation>,
) -> Result<Vec<String>, AppError> {
    let target_conn = ensure_active_connection(&state, &target.connection_id).await?;
    crate::driver::data_diff::preview_sync_sql(target_conn.db_type, &target, &mutations)
}

#[tauri::command]
pub async fn apply_data_sync(
    state: State<'_, AppState>,
    target: crate::driver::data_diff::DataEndpoint,
    mutations: Vec<TableMutation>,
    confirm_destructive: Option<bool>,
) -> Result<crate::driver::data_diff::DataSyncApplyResult, AppError> {
    let target_conn = ensure_active_connection(&state, &target.connection_id).await?;
    crate::driver::data_diff::apply_sync_mutations(
        &target_conn,
        &target,
        &mutations,
        confirm_destructive.unwrap_or(false),
    )
    .await
}

// ---------- Milestone 4D: ER Diagram & Mock Data Generator ----------

#[tauri::command]
pub async fn get_er_diagram(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
) -> Result<crate::driver::er_diagram::ErDiagramResponse, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::er_diagram::load_er_diagram(&active, &database, schema.as_deref()).await
}

#[tauri::command]
pub async fn save_er_export_file(
    state: State<'_, AppState>,
    file_path: String,
    format: String,
    content_base64: String,
) -> Result<usize, AppError> {
    ensure_unlocked(&state)?;
    ensure_path_outside_data_dir(&state, &file_path)?;
    tokio::task::spawn_blocking(move || {
        crate::driver::er_diagram::save_er_export_file(
            std::path::Path::new(file_path.trim()),
            &format,
            &content_base64,
        )
    })
    .await
    .map_err(|e| AppError::Storage(format!("ER export task failed: {e}")))?
}

#[tauri::command]
pub async fn infer_mock_rules(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
) -> Result<Vec<crate::driver::mock_data::MockColumnConfig>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    let draft = crate::driver::mock_data::load_table_design_for_mock(
        &active,
        &database,
        schema.as_deref(),
        &table,
    )
    .await?;
    Ok(crate::driver::mock_data::infer_mock_configs(&draft))
}

#[tauri::command]
pub async fn preview_mock_data(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
    input: crate::driver::mock_data::MockGenerateInput,
) -> Result<crate::driver::mock_data::MockPreviewResponse, AppError> {
    let _ = table;
    let active = ensure_active_connection(&state, &connection_id).await?;
    let fk_samples = crate::driver::mock_data::sample_fk_values(
        &active,
        &database,
        schema.as_deref(),
        &input.columns,
    )
    .await
    .unwrap_or_default();
    Ok(crate::driver::mock_data::preview_mock_rows(
        &input.columns,
        input.row_count as usize,
        input.seed,
        &fk_samples,
    ))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn generate_mock_data(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    schema: Option<String>,
    input: crate::driver::mock_data::MockGenerateInput,
    task_id: String,
) -> Result<crate::driver::mock_data::MockGenerateResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    let flag = state.transfers.register(task_id.clone()).await;
    let app_cb = app.clone();
    let res = crate::driver::mock_data::generate_mock_data(
        &active,
        &database,
        schema.as_deref(),
        &table,
        &input,
        &task_id,
        &flag,
        move |p| emit_progress(&app_cb, p),
    )
    .await;
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            TransferProgress {
                task_id,
                direction: "import".into(),
                processed_rows: 0,
                total_rows: Some(input.row_count as u64),
                bytes_processed: 0,
                current_item: Some(table),
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

// ---------- Milestone 5A: Local MCP Server ----------

#[tauri::command]
pub async fn get_mcp_status(
    state: State<'_, AppState>,
) -> Result<crate::mcp::McpStatus, AppError> {
    ensure_unlocked(&state)?;
    Ok(state.mcp.status().await)
}

#[tauri::command]
pub fn get_mcp_token(state: State<'_, AppState>) -> Result<String, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.ensure_token()
}

#[tauri::command]
pub async fn update_mcp_config(
    state: State<'_, AppState>,
    config: crate::mcp::McpConfig,
) -> Result<crate::mcp::McpStatus, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.update_config(config).await
}

#[tauri::command]
pub async fn start_mcp_server(
    state: State<'_, AppState>,
) -> Result<crate::mcp::McpStatus, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.start().await
}

#[tauri::command]
pub async fn stop_mcp_server(
    state: State<'_, AppState>,
) -> Result<crate::mcp::McpStatus, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.stop().await;
    Ok(state.mcp.status().await)
}

#[tauri::command]
pub async fn rotate_mcp_token(state: State<'_, AppState>) -> Result<String, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.rotate_token()
}

#[tauri::command]
pub async fn list_mcp_audit_logs(
    state: State<'_, AppState>,
) -> Result<Vec<crate::mcp::McpAuditEntry>, AppError> {
    ensure_unlocked(&state)?;
    Ok(state.mcp.list_audit_logs().await)
}

#[tauri::command]
pub async fn clear_mcp_audit_logs(state: State<'_, AppState>) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.mcp.clear_audit_logs().await;
    Ok(())
}

#[tauri::command]
pub fn list_mcp_oauth_grants(
    state: State<'_, AppState>,
) -> Result<Vec<crate::mcp::McpOAuthGrantSummary>, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.list_oauth_grants()
}

#[tauri::command]
pub fn revoke_mcp_oauth_grant(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, AppError> {
    ensure_unlocked(&state)?;
    state.mcp.revoke_oauth_grant(&id)
}

#[tauri::command]
pub fn revoke_all_mcp_oauth_grants(state: State<'_, AppState>) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.mcp.revoke_all_oauth_grants()
}

// ---------- Phase 5B–5D: Built-in AI Assistant ----------

#[tauri::command]
pub fn list_ai_profiles(
    state: State<'_, AppState>,
) -> Result<Vec<crate::ai::AiProfileSummary>, AppError> {
    ensure_unlocked(&state)?;
    crate::ai::list_ai_profiles(&state.storage, &state.vault)
}

#[tauri::command]
pub fn save_ai_profile(
    state: State<'_, AppState>,
    input: crate::ai::SaveAiProfileInput,
) -> Result<crate::ai::AiProfileSummary, AppError> {
    ensure_unlocked(&state)?;
    crate::ai::save_ai_profile(&state.storage, &state.vault, input)
}

#[tauri::command]
pub fn delete_ai_profile(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    crate::ai::delete_ai_profile(&state.storage, &state.vault, &id)
}

#[tauri::command]
pub async fn test_ai_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<crate::ai::AiTestResult, AppError> {
    ensure_unlocked(&state)?;
    crate::ai::test_ai_profile(&state.storage, &state.vault, &profile_id).await
}

#[tauri::command]
pub async fn run_ai_assist(
    app: AppHandle,
    state: State<'_, AppState>,
    request: crate::ai::AiAssistRequest,
    task_id: String,
) -> Result<crate::ai::AiAssistResponse, AppError> {
    ensure_unlocked(&state)?;
    let conn = if let Some(cid) = request
        .connection_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        state.connections.get_connection(cid).await
    } else {
        None
    };
    let flag = state.transfers.register(task_id.clone()).await;
    let app_cb = app.clone();
    let tid = task_id.clone();
    let res = crate::ai::run_ai_assist(
        &state.storage,
        &state.vault,
        conn.as_ref(),
        &request,
        &flag,
        move |delta| {
            let _ = app_cb.emit(
                "ai-stream",
                crate::ai::AiStreamChunk {
                    task_id: tid.clone(),
                    delta: delta.to_string(),
                    done: false,
                    error: None,
                },
            );
        },
    )
    .await;
    state.transfers.unregister(&task_id).await;
    let _ = app.emit(
        "ai-stream",
        crate::ai::AiStreamChunk {
            task_id,
            delta: String::new(),
            done: true,
            error: res.as_ref().err().map(|e| e.to_string()),
        },
    );
    res
}

// ---------- Database & Schema DDL Commands ----------

#[tauri::command]
pub async fn create_database(
    state: State<'_, AppState>,
    connection_id: String,
    name: String,
    charset: Option<String>,
    collation: Option<String>,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let active = state
        .connections
        .get_connection(&connection_id)
        .await
        .ok_or_else(|| AppError::NotFound("Connection is not active".into()))?;
    if active.read_only {
        return Err(AppError::InvalidInput(
            "Connection is in read-only mode; CREATE DATABASE is blocked".into(),
        ));
    }
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            mysql::create_database(pool, &name, charset.as_deref(), collation.as_deref()).await
        }
        DriverBackend::Postgres(handle) => {
            postgres::create_database(handle, &name, charset.as_deref()).await
        }
        DriverBackend::ClickHouse(handle) => clickhouse::create_database(handle, &name).await,
        DriverBackend::Mssql(handle) => {
            mssql::create_database(handle, active.read_only, &name).await
        }
        DriverBackend::Mongo(handle) => {
            mongo::create_database(handle, active.read_only, &name).await
        }
        DriverBackend::Sqlite(_) | DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "CREATE DATABASE is not supported for SQLite or Redis".into(),
        )),
    }
}

#[tauri::command]
pub async fn drop_database(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let active = state
        .connections
        .get_connection(&connection_id)
        .await
        .ok_or_else(|| AppError::NotFound("Connection is not active".into()))?;
    if active.read_only {
        return Err(AppError::InvalidInput(
            "Connection is in read-only mode; DROP DATABASE is blocked".into(),
        ));
    }
    match &active.backend {
        DriverBackend::Mysql(pool) => mysql::drop_database(pool, &database).await,
        DriverBackend::Postgres(handle) => postgres::drop_database(handle, &database).await,
        DriverBackend::ClickHouse(handle) => clickhouse::drop_database(handle, &database).await,
        DriverBackend::Mssql(handle) => {
            mssql::drop_database(handle, active.read_only, &database).await
        }
        DriverBackend::Mongo(handle) => {
            mongo::drop_database(handle, active.read_only, &database).await
        }
        DriverBackend::Sqlite(_) | DriverBackend::Redis(_) => Err(AppError::InvalidInput(
            "DROP DATABASE is not supported for SQLite or Redis".into(),
        )),
    }
}

#[tauri::command]
pub async fn create_schema(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    schema: String,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let active = state
        .connections
        .get_connection(&connection_id)
        .await
        .ok_or_else(|| AppError::NotFound("Connection is not active".into()))?;
    if active.read_only {
        return Err(AppError::InvalidInput(
            "Connection is in read-only mode; CREATE SCHEMA is blocked".into(),
        ));
    }
    match &active.backend {
        DriverBackend::Postgres(handle) => postgres::create_schema(handle, &database, &schema).await,
        DriverBackend::Mssql(handle) => {
            mssql::create_schema(handle, active.read_only, &database, &schema).await
        }
        _ => Err(AppError::InvalidInput(
            "CREATE SCHEMA is only supported for PostgreSQL and SQL Server".into(),
        )),
    }
}

#[tauri::command]
pub async fn drop_schema(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    schema: String,
    cascade: bool,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    let active = state
        .connections
        .get_connection(&connection_id)
        .await
        .ok_or_else(|| AppError::NotFound("Connection is not active".into()))?;
    if active.read_only {
        return Err(AppError::InvalidInput(
            "Connection is in read-only mode; DROP SCHEMA is blocked".into(),
        ));
    }
    match &active.backend {
        DriverBackend::Postgres(handle) => {
            postgres::drop_schema(handle, &database, &schema, cascade).await
        }
        DriverBackend::Mssql(handle) => {
            mssql::drop_schema(handle, active.read_only, &database, &schema).await
        }
        _ => Err(AppError::InvalidInput(
            "DROP SCHEMA is only supported for PostgreSQL and SQL Server".into(),
        )),
    }
}

// ---------- Milestone P2C: MongoDB Commands ----------

async fn ensure_mongo_handle(
    state: &State<'_, AppState>,
    connection_id: &str,
) -> Result<(MongoHandle, bool), AppError> {
    let active = ensure_active_connection(state, connection_id).await?;
    match active.backend {
        DriverBackend::Mongo(handle) => Ok((handle, active.read_only)),
        _ => Err(AppError::InvalidInput(
            "Connection is not a MongoDB instance".into(),
        )),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mongo_find_documents(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    filter_json: Option<String>,
    sort_json: Option<String>,
    projection_json: Option<String>,
    skip: Option<u64>,
    limit: Option<u32>,
) -> Result<MongoFindResponse, AppError> {
    let (handle, _) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::find_documents(
        &handle,
        &database,
        &collection,
        filter_json.as_deref().unwrap_or(""),
        sort_json.as_deref().unwrap_or(""),
        projection_json.as_deref().unwrap_or(""),
        skip.unwrap_or(0),
        limit.unwrap_or(50),
    )
    .await
}

#[tauri::command]
pub async fn mongo_insert_document(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    doc_json: String,
) -> Result<String, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::insert_document(&handle, read_only, &database, &collection, &doc_json).await
}

#[tauri::command]
pub async fn mongo_update_document(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    id_json: String,
    replacement_json: String,
) -> Result<u64, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::update_document(
        &handle,
        read_only,
        &database,
        &collection,
        &id_json,
        &replacement_json,
    )
    .await
}

#[tauri::command]
pub async fn mongo_delete_documents(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    ids_json: Vec<String>,
) -> Result<u64, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::delete_documents(&handle, read_only, &database, &collection, &ids_json).await
}

#[tauri::command]
pub async fn mongo_create_collection(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::create_collection(&handle, read_only, &database, &collection).await
}

#[tauri::command]
pub async fn mongo_drop_collection(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::drop_collection(&handle, read_only, &database, &collection).await
}

#[tauri::command]
pub async fn mongo_aggregate(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    pipeline_json: String,
    max_docs: Option<u32>,
) -> Result<MongoCommandResponse, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::aggregate(
        &handle,
        read_only,
        &database,
        &collection,
        &pipeline_json,
        max_docs.unwrap_or(50),
    )
    .await
}

#[tauri::command]
pub async fn mongo_run_command(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    command_json: String,
    confirm_destructive: Option<bool>,
) -> Result<MongoCommandResponse, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::run_command(
        &handle,
        read_only,
        &database,
        &command_json,
        confirm_destructive.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn clickhouse_table_stats(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
) -> Result<ClickHouseTableStats, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    match &active.backend {
        DriverBackend::ClickHouse(handle) => clickhouse::get_table_stats(handle, &database, &table).await,
        _ => Err(AppError::InvalidInput(
            "Connection is not a ClickHouse instance".into(),
        )),
    }
}

#[tauri::command]
pub async fn mongo_create_index(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    keys_json: String,
    unique: Option<bool>,
    name: Option<String>,
) -> Result<String, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::create_index(
        &handle,
        read_only,
        &database,
        &collection,
        &keys_json,
        unique.unwrap_or(false),
        name.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn mongo_drop_index(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    index_name: String,
) -> Result<(), AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    mongo::drop_index(&handle, read_only, &database, &collection, &index_name).await
}

#[tauri::command]
pub async fn mongo_export_collection(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    output_path: String,
    format: String,
    filter_json: Option<String>,
) -> Result<MongoTransferResult, AppError> {
    let (handle, _) = ensure_mongo_handle(&state, &connection_id).await?;
    ensure_path_outside_data_dir(&state, &output_path)?;
    let path = std::path::PathBuf::from(output_path.trim());
    mongo::export_collection(
        &handle,
        &database,
        &collection,
        &path,
        &format,
        filter_json.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn mongo_import_collection(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    input_path: String,
    format: String,
) -> Result<MongoTransferResult, AppError> {
    let (handle, read_only) = ensure_mongo_handle(&state, &connection_id).await?;
    let path = std::path::PathBuf::from(input_path.trim());
    mongo::import_collection(&handle, read_only, &database, &collection, &path, &format).await
}

// ---------- Phase 6 P5: Task Profiles, Users & Privileges, Workspace Bundle ----------

#[tauri::command]
pub fn list_task_profiles(
    state: State<'_, AppState>,
) -> Result<Vec<crate::storage::TaskProfile>, AppError> {
    ensure_unlocked(&state)?;
    state.storage.list_task_profiles()
}

#[tauri::command]
pub fn save_task_profile(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    kind: String,
    description: Option<String>,
    config_json: String,
) -> Result<crate::storage::TaskProfile, AppError> {
    ensure_unlocked(&state)?;
    let profile_id = id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    state.storage.save_task_profile(&crate::storage::UpsertTaskProfileRecord {
        id: profile_id,
        name,
        kind,
        description: description.unwrap_or_default(),
        config_json,
    })
}

#[tauri::command]
pub fn delete_task_profile(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.storage.delete_task_profile(&id)
}

#[tauri::command]
pub fn list_task_runs(
    state: State<'_, AppState>,
    profile_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<crate::storage::TaskRun>, AppError> {
    ensure_unlocked(&state)?;
    state
        .storage
        .list_task_runs(profile_id.as_deref(), limit.unwrap_or(50))
}

#[tauri::command]
pub fn clear_task_runs(
    state: State<'_, AppState>,
    profile_id: Option<String>,
) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.storage.clear_task_runs(profile_id.as_deref())
}

fn default_export_options_from_json(cfg: &serde_json::Value) -> ExportOptions {
    if let Some(opts_val) = cfg.get("options") {
        if let Ok(parsed) = serde_json::from_value::<ExportOptions>(opts_val.clone()) {
            return parsed;
        }
    }
    let fmt = match cfg
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("csv")
        .to_ascii_lowercase()
        .as_str()
    {
        "json" => crate::driver::transfer::ExportFormat::Json,
        "ndjson" => crate::driver::transfer::ExportFormat::Ndjson,
        "xlsx" => crate::driver::transfer::ExportFormat::Xlsx,
        "sql" => crate::driver::transfer::ExportFormat::Sql,
        _ => crate::driver::transfer::ExportFormat::Csv,
    };
    ExportOptions {
        format: fmt,
        csv_delimiter: cfg
            .get("csv_delimiter")
            .and_then(|v| v.as_str())
            .unwrap_or(",")
            .to_string(),
        include_header: cfg
            .get("include_header")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        csv_bom: cfg
            .get("csv_bom")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        null_string: cfg
            .get("null_string")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        include_ddl: cfg
            .get("include_ddl")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        include_data: cfg
            .get("include_data")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        drop_table: cfg
            .get("drop_table")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        disable_fk_checks: cfg
            .get("disable_fk_checks")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        batch_size: cfg
            .get("batch_size")
            .and_then(|v| v.as_u64())
            .unwrap_or(200) as usize,
        json_pretty: cfg
            .get("json_pretty")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
    }
}

async fn execute_task_profile_inner(
    app: AppHandle,
    profile_id: String,
    task_id: Option<String>,
    scheduled: bool,
    notify_on_failure: bool,
    mut visited: std::collections::HashSet<String>,
) -> Result<crate::storage::TaskRun, AppError> {
    use tauri::Manager;
    let state = app.state::<AppState>();
    ensure_unlocked(&state)?;

    if visited.len() >= 4 {
        return Err(AppError::InvalidInput(
            "Pipeline nesting depth limit (4) exceeded".into(),
        ));
    }
    if !visited.insert(profile_id.clone()) {
        return Err(AppError::InvalidInput(format!(
            "Pipeline cycle detected involving profile: {profile_id}"
        )));
    }

    let profile = state
        .storage
        .get_task_profile(&profile_id)?
        .ok_or_else(|| AppError::NotFound(format!("Task profile not found: {profile_id}")))?;
    let cfg: serde_json::Value = serde_json::from_str(&profile.config_json)
        .map_err(|e| AppError::InvalidInput(format!("Invalid task profile config JSON: {e}")))?;
    let tid = task_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let started = std::time::Instant::now();

    let req_field = |k: &str| -> Result<String, AppError> {
        cfg.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| AppError::InvalidInput(format!("Task config missing '{k}'")))
    };
    let opt_field = |k: &str| -> Option<String> {
        cfg.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };

    let exec_res: Result<(String, String), AppError> = match profile.kind.as_str() {
        "export_table" => {
            let conn_id = req_field("connection_id")?;
            let database = req_field("database")?;
            let table = req_field("table")?;
            let output_path = req_field("output_path")?;
            let schema = opt_field("schema");
            let opts = default_export_options_from_json(&cfg);
            let res = export_table(
                app.clone(),
                state.clone(),
                conn_id,
                database,
                table,
                None,
                None,
                opts,
                output_path,
                tid.clone(),
                schema,
            )
            .await?;
            let st = if res.cancelled { "cancelled" } else { "success" };
            Ok((
                st.into(),
                format!("{} rows, {} bytes", res.processed_rows, res.bytes_written),
            ))
        }
        "export_query" => {
            let conn_id = req_field("connection_id")?;
            let database = opt_field("database");
            let sql = req_field("sql")?;
            let output_path = req_field("output_path")?;
            let schema = opt_field("schema");
            let opts = default_export_options_from_json(&cfg);
            let res = export_query(
                app.clone(),
                state.clone(),
                conn_id,
                database,
                sql,
                opts,
                output_path,
                tid.clone(),
                schema,
            )
            .await?;
            let st = if res.cancelled { "cancelled" } else { "success" };
            Ok((
                st.into(),
                format!("{} rows, {} bytes", res.processed_rows, res.bytes_written),
            ))
        }
        "export_sql_dump" => {
            let conn_id = req_field("connection_id")?;
            let database = req_field("database")?;
            let output_path = req_field("output_path")?;
            let schema = opt_field("schema");
            let mut tables: Vec<String> = cfg
                .get("tables")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| {
                            x.as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if tables.is_empty() {
                let active = ensure_active_connection(&state, &conn_id).await?;
                let objs = match &active.backend {
                    DriverBackend::Mysql(pool) => mysql::list_database_objects(pool, &database).await?,
                    DriverBackend::Postgres(h) => {
                        postgres::list_database_objects(h, &database, schema.as_deref()).await?
                    }
                    DriverBackend::Sqlite(h) => sqlite::list_database_objects(h, &database).await?,
                    _ => {
                        return Err(AppError::InvalidInput(
                            "SQL dump task is supported for MySQL, MariaDB, PostgreSQL, and SQLite".into(),
                        ));
                    }
                };
                tables = objs.tables.into_iter().map(|t| t.name).collect();
            }
            let mut opts = default_export_options_from_json(&cfg);
            opts.format = crate::driver::transfer::ExportFormat::Sql;
            let res = export_database_sql(
                app.clone(),
                state.clone(),
                conn_id,
                database,
                tables,
                opts,
                output_path,
                tid.clone(),
                schema,
            )
            .await?;
            let st = if res.cancelled { "cancelled" } else { "success" };
            Ok((
                st.into(),
                format!("{} rows, {} bytes", res.processed_rows, res.bytes_written),
            ))
        }
        "schema_diff" => {
            let src = crate::driver::schema_diff::SchemaEndpoint {
                connection_id: req_field("source_connection_id")?,
                database: req_field("source_database")?,
                schema: opt_field("source_schema"),
            };
            let dst = crate::driver::schema_diff::SchemaEndpoint {
                connection_id: req_field("target_connection_id")?,
                database: req_field("target_database")?,
                schema: opt_field("target_schema"),
            };
            let res = compare_schemas(state.clone(), src, dst, None).await?;
            Ok((
                "success".into(),
                format!(
                    "{} diff items ({} identical tables, {} identical views)",
                    res.items.len(),
                    res.identical_tables,
                    res.identical_views
                ),
            ))
        }
        "data_diff" => {
            let src = crate::driver::data_diff::DataEndpoint {
                connection_id: req_field("source_connection_id")?,
                database: req_field("source_database")?,
                schema: opt_field("source_schema"),
                table: req_field("source_table")?,
            };
            let dst = crate::driver::data_diff::DataEndpoint {
                connection_id: req_field("target_connection_id")?,
                database: req_field("target_database")?,
                schema: opt_field("target_schema"),
                table: req_field("target_table")?,
            };
            let res = compare_table_data(app.clone(), state.clone(), src, dst, None, tid).await?;
            Ok((
                "success".into(),
                format!(
                    "{} inserts, {} updates, {} deletes ({} identical)",
                    res.insert_count, res.update_count, res.delete_count, res.identical_count
                ),
            ))
        }
        "pipeline" => {
            let raw_steps: Vec<String> = cfg
                .get("step_profile_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let stop_on_error = cfg
                .get("stop_on_error")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let step_ids = crate::scheduler::validate_pipeline_steps(&profile_id, &raw_steps)?;
            let mut ok_count = 0usize;
            let mut fail_count = 0usize;
            let mut stopped_err: Option<String> = None;

            for (idx, step_id) in step_ids.iter().enumerate() {
                let step_fut = Box::pin(execute_task_profile_inner(
                    app.clone(),
                    step_id.clone(),
                    None,
                    scheduled,
                    false,
                    visited.clone(),
                ));
                match step_fut.await {
                    Ok(run) if run.status == "success" => {
                        ok_count += 1;
                    }
                    Ok(run) => {
                        fail_count += 1;
                        if stop_on_error {
                            stopped_err = Some(format!(
                                "Step #{} failed ({}): {}",
                                idx + 1,
                                step_id,
                                run.error_message.unwrap_or(run.status)
                            ));
                            break;
                        }
                    }
                    Err(err) => {
                        fail_count += 1;
                        if stop_on_error {
                            stopped_err = Some(format!("Step #{} error ({}): {err}", idx + 1, step_id));
                            break;
                        }
                    }
                }
            }

            if let Some(msg) = stopped_err {
                Err(AppError::Driver(msg))
            } else {
                let st = if fail_count > 0 { "error" } else { "success" };
                Ok((
                    st.into(),
                    format!("Pipeline: {ok_count}/{} succeeded ({fail_count} failed)", step_ids.len()),
                ))
            }
        }
        other => Err(AppError::InvalidInput(format!(
            "Unsupported task profile kind: {other}"
        ))),
    };

    let duration_ms = started.elapsed().as_millis() as i64;
    let (status, summary, error_message) = match exec_res {
        Ok((st, sum)) => (st, sum, None),
        Err(err) => ("error".into(), String::new(), Some(err.to_string())),
    };
    let saved = state.storage.record_task_run(&crate::storage::NewTaskRunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        profile_id: profile_id.clone(),
        status: status.clone(),
        summary: summary.clone(),
        error_message: error_message.clone(),
        duration_ms,
    })?;

    if visited.len() == 1 {
        let _ = app.emit(
            "task-run-event",
            crate::scheduler::TaskRunEvent {
                profile_id,
                profile_name: profile.name,
                status,
                summary,
                error_message,
                duration_ms,
                scheduled,
                notify_on_failure,
            },
        );
    }

    Ok(saved)
}

pub(crate) async fn execute_scheduled_profile(
    app: AppHandle,
    profile_id: String,
    max_runs: usize,
    max_days: u32,
    notify_on_failure: bool,
) {
    use tauri::Manager;
    let res = execute_task_profile_inner(
        app.clone(),
        profile_id.clone(),
        None,
        true,
        notify_on_failure,
        std::collections::HashSet::new(),
    )
    .await;
    let state = app.state::<AppState>();
    if let Err(err) = &res {
        if !state.vault.status().is_locked {
            let _ = state.storage.record_task_run(&crate::storage::NewTaskRunRecord {
                id: uuid::Uuid::new_v4().to_string(),
                profile_id: profile_id.clone(),
                status: "error".into(),
                summary: String::new(),
                error_message: Some(err.to_string()),
                duration_ms: 0,
            });
            let pname = state
                .storage
                .get_task_profile(&profile_id)
                .ok()
                .flatten()
                .map(|p| p.name)
                .unwrap_or_else(|| profile_id.clone());
            let _ = app.emit(
                "task-run-event",
                crate::scheduler::TaskRunEvent {
                    profile_id: profile_id.clone(),
                    profile_name: pname,
                    status: "error".into(),
                    summary: String::new(),
                    error_message: Some(err.to_string()),
                    duration_ms: 0,
                    scheduled: true,
                    notify_on_failure,
                },
            );
        }
    }
    let _ = state
        .storage
        .prune_task_runs_with_policy(&profile_id, max_runs, max_days);
    state.scheduler.release(&profile_id).await;
}

#[tauri::command]
pub async fn run_task_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    task_id: Option<String>,
) -> Result<crate::storage::TaskRun, AppError> {
    ensure_unlocked(&state)?;
    let notify = state
        .storage
        .get_task_schedule_by_profile(&profile_id)?
        .map(|s| s.notify_on_failure)
        .unwrap_or(true);
    execute_task_profile_inner(
        app,
        profile_id,
        task_id,
        false,
        notify,
        std::collections::HashSet::new(),
    )
    .await
}

#[tauri::command]
pub fn list_task_schedules(
    state: State<'_, AppState>,
) -> Result<Vec<crate::storage::TaskSchedule>, AppError> {
    ensure_unlocked(&state)?;
    state.storage.list_task_schedules()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn save_task_schedule(
    state: State<'_, AppState>,
    profile_id: String,
    enabled: bool,
    schedule_kind: String,
    interval_secs: Option<i64>,
    cron_expr: Option<String>,
    retention_max_runs: i64,
    retention_max_days: i64,
    notify_on_failure: bool,
) -> Result<crate::storage::TaskSchedule, AppError> {
    ensure_unlocked(&state)?;
    let trimmed_kind = schedule_kind.trim().to_ascii_lowercase();
    let trimmed_cron = cron_expr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let next_run_at = if trimmed_kind == "cron" {
        if let Some(ref expr) = trimmed_cron {
            let computed = crate::scheduler::compute_next_run_rfc3339(
                "cron",
                None,
                Some(expr),
                chrono::Utc::now(),
            )?;
            if enabled {
                Some(computed)
            } else {
                None
            }
        } else if enabled {
            return Err(AppError::InvalidInput("Cron expression is required".into()));
        } else {
            None
        }
    } else if enabled {
        Some(crate::scheduler::compute_next_run_rfc3339(
            "interval",
            interval_secs,
            None,
            chrono::Utc::now(),
        )?)
    } else {
        None
    };

    let existing_id = state
        .storage
        .get_task_schedule_by_profile(&profile_id)?
        .map(|s| s.id)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    state
        .storage
        .save_task_schedule(&crate::storage::UpsertTaskScheduleRecord {
            id: existing_id,
            profile_id,
            enabled,
            schedule_kind: trimmed_kind,
            interval_secs,
            cron_expr: trimmed_cron,
            retention_max_runs,
            retention_max_days,
            notify_on_failure,
            next_run_at,
        })
}

#[tauri::command]
pub fn delete_task_schedule(state: State<'_, AppState>, profile_id: String) -> Result<(), AppError> {
    ensure_unlocked(&state)?;
    state.storage.delete_task_schedule(&profile_id)
}

#[tauri::command]
pub fn preview_cron_schedule(cron_expr: String) -> Result<Vec<String>, AppError> {
    crate::scheduler::preview_cron_triggers(&cron_expr, 3)
}

#[tauri::command]
pub async fn get_scheduler_status(
    state: State<'_, AppState>,
) -> Result<crate::scheduler::SchedulerStatus, AppError> {
    ensure_unlocked(&state)?;
    let active_schedules = state
        .storage
        .list_task_schedules()?
        .into_iter()
        .filter(|s| s.enabled)
        .count();
    let running_profiles = state.scheduler.running_profiles().await;
    Ok(crate::scheduler::SchedulerStatus {
        enabled: state.scheduler.is_enabled(),
        active_schedules,
        running_profiles,
    })
}

#[tauri::command]
pub async fn set_scheduler_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<crate::scheduler::SchedulerStatus, AppError> {
    ensure_unlocked(&state)?;
    state.scheduler.set_enabled(enabled);
    state.storage.set_setting(
        crate::scheduler::SETTING_SCHEDULER_ENABLED,
        if enabled { "true" } else { "false" },
    )?;
    get_scheduler_status(state).await
}

#[tauri::command]
pub fn apply_task_retention(
    state: State<'_, AppState>,
    profile_id: String,
    max_runs: usize,
    max_days: u32,
) -> Result<usize, AppError> {
    ensure_unlocked(&state)?;
    state
        .storage
        .prune_task_runs_with_policy(&profile_id, max_runs, max_days)
}

#[tauri::command]
pub async fn list_db_users(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Vec<crate::driver::users::DbUserInfo>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::users::list_users(&active.backend).await
}

#[tauri::command]
pub async fn list_db_user_grants(
    state: State<'_, AppState>,
    connection_id: String,
    username: String,
    host: Option<String>,
    database: Option<String>,
) -> Result<Vec<crate::driver::users::DbUserGrant>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::users::list_user_grants(
        &active.backend,
        &username,
        host.as_deref(),
        database.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn preview_user_management_sql(
    state: State<'_, AppState>,
    connection_id: String,
    action: crate::driver::users::UserManagementAction,
) -> Result<Vec<String>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::users::build_user_action_sql(active.db_type, &action, true)
}

#[tauri::command]
pub async fn apply_user_management(
    state: State<'_, AppState>,
    connection_id: String,
    action: crate::driver::users::UserManagementAction,
) -> Result<Vec<String>, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::users::apply_user_action(&active.backend, active.db_type, active.read_only, &action)
        .await
}

#[tauri::command]
pub async fn export_workspace_bundle(
    state: State<'_, AppState>,
    options: crate::workspace_bundle::WorkspaceBundleExportOptions,
) -> Result<crate::workspace_bundle::WorkspaceBundleExportResult, AppError> {
    ensure_unlocked(&state)?;
    ensure_path_outside_data_dir(&state, &options.output_path)?;
    crate::workspace_bundle::export_bundle(&state.storage, &state.vault, &options).await
}

#[tauri::command]
pub async fn preview_workspace_bundle(
    state: State<'_, AppState>,
    input_path: String,
    passphrase: Option<String>,
) -> Result<crate::workspace_bundle::WorkspaceBundlePreview, AppError> {
    ensure_unlocked(&state)?;
    crate::workspace_bundle::preview_bundle(&input_path, passphrase).await
}

#[tauri::command]
pub async fn import_workspace_bundle(
    state: State<'_, AppState>,
    options: crate::workspace_bundle::WorkspaceBundleImportOptions,
) -> Result<crate::workspace_bundle::WorkspaceBundleImportResult, AppError> {
    ensure_unlocked(&state)?;
    let res = crate::workspace_bundle::import_bundle(&state.storage, &state.vault, &options).await?;
    // Keep MCP server runtime config cache in sync when bundle imported mcp.config.
    state.mcp.reload_config().await;
    Ok(res)
}

const MAX_READ_SQL_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_WRITE_SQL_FILE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct SqlFileContent {
    pub path: String,
    pub content: String,
    pub size_bytes: u64,
}

#[tauri::command]
pub async fn read_sql_file(
    state: State<'_, AppState>,
    path: String,
) -> Result<SqlFileContent, AppError> {
    ensure_unlocked(&state)?;
    ensure_path_outside_data_dir(&state, &path)?;
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(AppError::InvalidInput("SQL file path cannot be empty".into()));
    }
    tokio::task::spawn_blocking(move || {
        let p = std::path::Path::new(&trimmed);
        let meta = std::fs::metadata(p)
            .map_err(|e| AppError::InvalidInput(format!("Cannot access SQL file: {e}")))?;
        if !meta.is_file() {
            return Err(AppError::InvalidInput("Selected path is not a regular file".into()));
        }
        let size_bytes = meta.len();
        if size_bytes > MAX_READ_SQL_FILE_BYTES {
            return Err(AppError::InvalidInput(
                "SQL file exceeds the 4 MB editor limit; use Import SQL File for large dumps".into(),
            ));
        }
        let raw = std::fs::read(p)
            .map_err(|e| AppError::Storage(format!("Failed to read SQL file: {e}")))?;
        let text = String::from_utf8(raw)
            .map_err(|_| AppError::InvalidInput("SQL file is not valid UTF-8 text".into()))?;
        let content = text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_string();
        Ok(SqlFileContent {
            path: trimmed,
            content,
            size_bytes,
        })
    })
    .await
    .map_err(|e| AppError::Storage(format!("SQL file read task failed: {e}")))?
}

#[tauri::command]
pub async fn write_sql_file(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<u64, AppError> {
    ensure_unlocked(&state)?;
    ensure_path_outside_data_dir(&state, &path)?;
    if content.len() > MAX_WRITE_SQL_FILE_BYTES {
        return Err(AppError::InvalidInput(
            "SQL content exceeds the 16 MB write limit".into(),
        ));
    }
    let trimmed = path.trim().to_string();
    tokio::task::spawn_blocking(move || {
        let p = std::path::Path::new(&trimmed);
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| AppError::Storage(format!("Failed to create directory: {e}")))?;
            }
        }
        let bytes = content.as_bytes();
        std::fs::write(p, bytes)
            .map_err(|e| AppError::Storage(format!("Failed to write SQL file: {e}")))?;
        Ok(bytes.len() as u64)
    })
    .await
    .map_err(|e| AppError::Storage(format!("SQL file write task failed: {e}")))?
}

#[tauri::command]
pub async fn search_database_objects(
    state: State<'_, AppState>,
    connection_id: String,
    options: crate::driver::db_search::DbSearchOptions,
) -> Result<crate::driver::db_search::DbSearchResult, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::db_search::search_database_objects(&active, &options).await
}

#[tauri::command]
pub async fn transfer_data_direct(
    app: AppHandle,
    state: State<'_, AppState>,
    request: crate::driver::data_transfer::DataTransferRequest,
) -> Result<crate::driver::data_transfer::DataTransferResult, AppError> {
    let source = ensure_active_connection(&state, &request.source_connection_id).await?;
    let target = ensure_active_connection(&state, &request.target_connection_id).await?;
    let task_id = request.task_id.clone();
    let flag = state.transfers.register(task_id.clone()).await;
    let app_cb = app.clone();
    let res = crate::driver::data_transfer::transfer_data_direct(
        &source,
        &target,
        &request,
        &flag,
        move |p| emit_progress(&app_cb, p),
    )
    .await;
    state.transfers.unregister(&task_id).await;
    if let Err(ref err) = res {
        emit_progress(
            &app,
            crate::driver::transfer::TransferProgress {
                task_id,
                direction: "transfer".into(),
                processed_rows: 0,
                total_rows: None,
                bytes_processed: 0,
                current_item: Some(request.target_table.clone()),
                done: true,
                cancelled: false,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

#[tauri::command]
pub async fn get_server_metrics(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<crate::driver::monitor::ServerMetricsSnapshot, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::monitor::collect_server_metrics(&active).await
}

#[tauri::command]
pub async fn get_server_diagnostics(
    state: State<'_, AppState>,
    connection_id: String,
    limit: Option<usize>,
) -> Result<crate::driver::monitor::ServerDiagnosticsReport, AppError> {
    let active = ensure_active_connection(&state, &connection_id).await?;
    crate::driver::monitor::collect_server_diagnostics(&active, limit).await
}
