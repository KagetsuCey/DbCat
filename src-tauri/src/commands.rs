use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::crypto::VaultStatus;
use crate::driver::ddl;
use crate::driver::manager::ActivePool;
use crate::driver::mutate;
use crate::driver::mysql;
use crate::driver::sql_split::{analyze_destructive_statements, split_sql_statements};
use crate::driver::{
    ColumnInfo, ConnectionConfig, ConnectionOptions, DatabaseObjects, DbType, DestructiveWarning,
    IndexInfo, MutationResult, PingResult, ProxyConfig, QueryExecutionResponse, SshConfig,
    TableDesignDraft, TableFilter, TableMaintenanceAction, TableMutation, TablePageResponse,
    TableSort, TlsMode,
};
use crate::error::AppError;
use crate::storage::{
    ConnectionSummary, NewQueryHistoryRecord, PasswordUpdate, QueryHistoryItem,
    UpsertConnectionRecord,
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
    if host.trim().is_empty() {
        return Err(AppError::InvalidInput("Host cannot be empty".into()));
    }
    if port == 0 {
        return Err(AppError::InvalidInput(
            "Port must be between 1 and 65535".into(),
        ));
    }
    if username.trim().is_empty() {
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
        Some(s) => Ok(PasswordUpdate::Set(Some(state.vault.encrypt_secret(&s)?))),
    }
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
        port: u16::try_from(record.port).unwrap_or(3306),
        username: record.username,
        password,
        ssh_secret,
        proxy_password,
        database: record.database_name,
        read_only: record.read_only,
        options,
    })
}

async fn ensure_active_pool(
    state: &State<'_, AppState>,
    connection_id: &str,
) -> Result<ActivePool, AppError> {
    ensure_unlocked(state)?;
    if let Some(pool) = state.connections.get_pool(connection_id).await {
        return Ok(pool);
    }
    let config = resolve_connection_config(state, connection_id)?;
    state.connections.connect(&config).await?;
    state
        .connections
        .get_pool(connection_id)
        .await
        .ok_or_else(|| AppError::Driver("Failed to acquire connection pool".into()))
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
pub fn get_settings(state: State<'_, AppState>) -> Result<HashMap<String, String>, AppError> {
    state.storage.get_all_settings()
}

#[tauri::command]
pub fn set_setting(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), AppError> {
    state.storage.set_setting(&key, &value)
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
    validate_connection_fields(Some(&input.name), &input.host, input.port, &input.username)?;
    let db_type = DbType::from_str_name(&input.db_type)?;

    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let db_pw_update = resolve_secret_input(&state, input.password)?;
    let ssh_update = resolve_secret_input(&state, input.ssh_secret)?;
    let proxy_update = resolve_secret_input(&state, input.proxy_password)?;

    let options = ConnectionOptions {
        tls_mode: input.tls_mode,
        accept_invalid_certs: input.accept_invalid_certs,
        ca_cert_path: input
            .ca_cert_path
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        connect_timeout_secs: input.connect_timeout_secs.clamp(2, 120),
        ssh: input.ssh,
        proxy: input.proxy,
    };
    let options_json = serde_json::to_string(&options)
        .map_err(|e| AppError::InvalidInput(format!("Invalid options: {e}")))?;

    let summary = state.storage.save_connection(
        &UpsertConnectionRecord {
            id: id.clone(),
            group_id: input.group_id,
            name: input.name.trim().to_string(),
            db_type: db_type.as_str().to_string(),
            host: input.host.trim().to_string(),
            port: input.port as i64,
            username: input.username.trim().to_string(),
            database_name: input
                .database_name
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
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
    validate_connection_fields(None, &input.host, input.port, &input.username)?;
    let db_type = DbType::from_str_name(&input.db_type)?;

    let saved = if let Some(id) = input.id.as_deref().filter(|s| !s.trim().is_empty()) {
        state.storage.get_connection(id)?
    } else {
        None
    };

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

    mysql::ping_config(&config).await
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
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::list_databases(&active.pool).await
}

#[tauri::command]
pub async fn list_database_objects(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
) -> Result<DatabaseObjects, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::list_database_objects(&active.pool, &database).await
}

#[tauri::command]
pub async fn list_table_columns(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
) -> Result<Vec<ColumnInfo>, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::list_table_columns(&active.pool, &database, &table).await
}

#[tauri::command]
pub async fn list_table_indexes(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
) -> Result<Vec<IndexInfo>, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::list_table_indexes(&active.pool, &database, &table).await
}

#[tauri::command]
pub async fn get_table_ddl(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
) -> Result<String, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::get_table_ddl(&active.pool, &database, &table).await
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
) -> Result<TablePageResponse, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::browse_table(
        &active.pool,
        &database,
        &table,
        page,
        page_size,
        filters.as_deref().unwrap_or(&[]),
        sort.as_ref(),
    )
    .await
}

#[tauri::command]
pub fn preview_table_mutations(
    database: String,
    table: String,
    mutations: Vec<TableMutation>,
) -> Result<Vec<String>, AppError> {
    mutate::preview_mutations_sql(&database, &table, &mutations)
}

#[tauri::command]
pub async fn apply_table_mutations(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    mutations: Vec<TableMutation>,
) -> Result<MutationResult, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mutate::apply_mutations(&active.pool, active.read_only, &database, &table, &mutations).await
}

#[tauri::command]
pub async fn get_table_design(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
) -> Result<TableDesignDraft, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::get_table_design(&active.pool, &database, &table).await
}

#[tauri::command]
pub fn preview_table_design_ddl(
    database: String,
    original: Option<TableDesignDraft>,
    draft: TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    match original.as_ref() {
        Some(orig) => ddl::generate_alter_table_sql(&database, orig, &draft),
        None => Ok(vec![ddl::generate_create_table_sql(&database, &draft)?]),
    }
}

#[tauri::command]
pub async fn apply_table_design(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    original: Option<TableDesignDraft>,
    draft: TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::apply_table_design(
        &active.pool,
        active.read_only,
        &database,
        original.as_ref(),
        &draft,
    )
    .await
}

#[tauri::command]
pub async fn table_maintenance(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    table: String,
    action: TableMaintenanceAction,
) -> Result<String, AppError> {
    let active = ensure_active_pool(&state, &connection_id).await?;
    mysql::table_maintenance(&active.pool, active.read_only, &database, &table, &action).await
}

#[tauri::command]
pub fn analyze_sql_risks(sql: String) -> Vec<DestructiveWarning> {
    let statements = split_sql_statements(&sql);
    analyze_destructive_statements(&statements)
}

#[tauri::command]
pub async fn execute_sql(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    sql: String,
    query_id: String,
    max_rows: Option<usize>,
    confirm_destructive: Option<bool>,
) -> Result<QueryExecutionResponse, AppError> {
    if sql.len() > MAX_SQL_LENGTH {
        return Err(AppError::InvalidInput(
            "SQL payload exceeds maximum allowed size".into(),
        ));
    }

    let statements = split_sql_statements(&sql);
    if statements.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }

    let warnings = analyze_destructive_statements(&statements);
    if !warnings.is_empty() && confirm_destructive != Some(true) {
        return Err(AppError::InvalidInput(
            "Destructive SQL requires explicit confirmation".into(),
        ));
    }

    let active = ensure_active_pool(&state, &connection_id).await?;
    let started = Instant::now();
    let manager = state.connections.clone();
    let qid_for_reg = query_id.clone();
    let cid_for_reg = connection_id.clone();

    let (tx, rx) = tokio::sync::oneshot::channel::<u32>();
    let reg_handle = tokio::spawn({
        let manager = manager.clone();
        async move {
            if let Ok(thread_id) = rx.await {
                manager
                    .register_running_query(qid_for_reg, cid_for_reg, thread_id)
                    .await;
            }
        }
    });

    let exec_result = mysql::execute_statements(
        &active.pool,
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
