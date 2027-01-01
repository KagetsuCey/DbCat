use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

const SCHEMA_VERSION: i64 = 2;
const MAX_SETTING_KEY_LEN: usize = 128;
const MAX_SETTING_VALUE_LEN: usize = 65_536;
const MAX_SESSION_VALUE_LEN: usize = 768_000;
const MAX_GROUP_NAME_LEN: usize = 128;
const MAX_HISTORY_LIMIT: usize = 500;
const MAX_QUERY_HISTORY_ROWS: i64 = 5_000;
const MAX_SNIPPET_TITLE_LEN: usize = 200;
const MAX_SNIPPET_DESC_LEN: usize = 1_000;
const MAX_SNIPPET_TAGS_LEN: usize = 500;
const MAX_SNIPPET_SQL_LEN: usize = 200_000;
const MAX_TASK_NAME_LEN: usize = 160;
const MAX_TASK_DESC_LEN: usize = 1_000;
const MAX_TASK_CONFIG_LEN: usize = 262_144;
const MAX_TASK_RUNS_PER_PROFILE: usize = 50;

pub const SETTING_WORKSPACE_SESSION: &str = "workspace.session";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskProfile {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub description: String,
    pub config_json: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_run_at: Option<String>,
    pub last_status: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpsertTaskProfileRecord {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub description: String,
    pub config_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRun {
    pub id: String,
    pub profile_id: String,
    pub status: String,
    pub summary: String,
    pub error_message: Option<String>,
    pub duration_ms: i64,
    pub executed_at: String,
}

#[derive(Debug, Clone)]
pub struct NewTaskRunRecord {
    pub id: String,
    pub profile_id: String,
    pub status: String,
    pub summary: String,
    pub error_message: Option<String>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSchedule {
    pub id: String,
    pub profile_id: String,
    pub enabled: bool,
    pub schedule_kind: String,
    pub interval_secs: Option<i64>,
    pub cron_expr: Option<String>,
    pub retention_max_runs: i64,
    pub retention_max_days: i64,
    pub notify_on_failure: bool,
    pub last_triggered_at: Option<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct UpsertTaskScheduleRecord {
    pub id: String,
    pub profile_id: String,
    pub enabled: bool,
    pub schedule_kind: String,
    pub interval_secs: Option<i64>,
    pub cron_expr: Option<String>,
    pub retention_max_runs: i64,
    pub retention_max_days: i64,
    pub notify_on_failure: bool,
    pub next_run_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionGroup {
    pub id: String,
    pub name: String,
    pub sort_order: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SqlSnippet {
    pub id: String,
    pub title: String,
    pub description: String,
    pub sql_text: String,
    pub tags: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct UpsertSnippetRecord {
    pub id: String,
    pub title: String,
    pub description: String,
    pub sql_text: String,
    pub tags: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionSummary {
    pub id: String,
    pub group_id: Option<String>,
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub database_name: Option<String>,
    pub color_tag: Option<String>,
    pub read_only: bool,
    pub has_password: bool,
    pub has_ssh_secret: bool,
    pub has_proxy_password: bool,
    pub options_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct StoredConnectionRecord {
    pub id: String,
    #[allow(dead_code)]
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub encrypted_password: Option<String>,
    pub encrypted_ssh_secret: Option<String>,
    pub encrypted_proxy_password: Option<String>,
    pub database_name: Option<String>,
    pub read_only: bool,
    pub options_json: String,
}

#[derive(Debug, Clone)]
pub struct UpsertConnectionRecord {
    pub id: String,
    pub group_id: Option<String>,
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub database_name: Option<String>,
    pub color_tag: Option<String>,
    pub read_only: bool,
    pub options_json: String,
}

#[derive(Debug, Clone)]
pub enum PasswordUpdate {
    KeepExisting,
    Set(Option<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryHistoryItem {
    pub id: String,
    pub connection_id: Option<String>,
    pub database_name: Option<String>,
    pub sql_text: String,
    pub duration_ms: Option<i64>,
    pub row_count: Option<i64>,
    pub status: String,
    pub error_message: Option<String>,
    pub executed_at: String,
}

#[derive(Debug, Clone)]
pub struct NewQueryHistoryRecord {
    pub id: String,
    pub connection_id: Option<String>,
    pub database_name: Option<String>,
    pub sql_text: String,
    pub duration_ms: Option<i64>,
    pub row_count: Option<i64>,
    pub status: String,
    pub error_message: Option<String>,
}

pub struct LocalStorage {
    conn: Mutex<Connection>,
}

impl LocalStorage {
    pub fn open(db_path: &Path) -> Result<Self, AppError> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )?;

        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.migrate()?;
        Ok(storage)
    }

    fn migrate(&self) -> Result<(), AppError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;

        let tx = conn.transaction()?;
        let has_migrations_table: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
            [],
            |row| row.get(0),
        )?;

        let current_version: Option<i64> = if has_migrations_table {
            tx.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .optional()?
            .flatten()
        } else {
            None
        };

        if let Some(ver) = current_version {
            if ver > SCHEMA_VERSION {
                return Err(AppError::Storage(format!(
                    "Database schema version {ver} is newer than supported version {SCHEMA_VERSION}. Please upgrade DbCat."
                )));
            }
        }

        // Pre-release policy: discard outdated dev schemas cleanly and recreate from scratch.
        if current_version != Some(SCHEMA_VERSION) {
            let now = Utc::now().to_rfc3339();
            tx.execute_batch(
                "DROP TABLE IF EXISTS query_history;
                 DROP TABLE IF EXISTS sql_snippets;
                 DROP TABLE IF EXISTS connections;
                 DROP TABLE IF EXISTS connection_groups;
                 DROP TABLE IF EXISTS app_settings;
                 DROP TABLE IF EXISTS schema_migrations;

                 CREATE TABLE schema_migrations (
                     version INTEGER PRIMARY KEY,
                     applied_at TEXT NOT NULL
                 );
                 CREATE TABLE app_settings (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE connection_groups (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     sort_order INTEGER NOT NULL DEFAULT 0,
                     created_at TEXT NOT NULL
                 );
                 CREATE TABLE connections (
                     id TEXT PRIMARY KEY,
                     group_id TEXT,
                     name TEXT NOT NULL,
                     db_type TEXT NOT NULL,
                     host TEXT NOT NULL,
                     port INTEGER NOT NULL,
                     username TEXT NOT NULL,
                     encrypted_password TEXT,
                     encrypted_ssh_secret TEXT,
                     encrypted_proxy_password TEXT,
                     database_name TEXT,
                     color_tag TEXT,
                     read_only INTEGER NOT NULL DEFAULT 0,
                     options_json TEXT NOT NULL DEFAULT '{}',
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     FOREIGN KEY(group_id) REFERENCES connection_groups(id) ON DELETE SET NULL
                 );
                 CREATE TABLE query_history (
                     id TEXT PRIMARY KEY,
                     connection_id TEXT,
                     database_name TEXT,
                     sql_text TEXT NOT NULL,
                     duration_ms INTEGER,
                     row_count INTEGER,
                     status TEXT NOT NULL,
                     error_message TEXT,
                     executed_at TEXT NOT NULL
                 );
                 CREATE TABLE sql_snippets (
                     id TEXT PRIMARY KEY,
                     title TEXT NOT NULL,
                     description TEXT NOT NULL DEFAULT '',
                     sql_text TEXT NOT NULL,
                     tags TEXT NOT NULL DEFAULT '',
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );",
            )?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![SCHEMA_VERSION, now],
            )?;
        }

        // Additive tables for P5: created in place so existing Schema v2 data is preserved.
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS task_profiles (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 description TEXT NOT NULL DEFAULT '',
                 config_json TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 last_run_at TEXT,
                 last_status TEXT
             );
             CREATE TABLE IF NOT EXISTS task_runs (
                 id TEXT PRIMARY KEY,
                 profile_id TEXT NOT NULL,
                 status TEXT NOT NULL,
                 summary TEXT NOT NULL DEFAULT '',
                 error_message TEXT,
                 duration_ms INTEGER NOT NULL DEFAULT 0,
                 executed_at TEXT NOT NULL,
                 FOREIGN KEY(profile_id) REFERENCES task_profiles(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS task_schedules (
                 id TEXT PRIMARY KEY,
                 profile_id TEXT NOT NULL UNIQUE,
                 enabled INTEGER NOT NULL DEFAULT 0,
                 schedule_kind TEXT NOT NULL DEFAULT 'interval',
                 interval_secs INTEGER,
                 cron_expr TEXT,
                 retention_max_runs INTEGER NOT NULL DEFAULT 50,
                 retention_max_days INTEGER NOT NULL DEFAULT 30,
                 notify_on_failure INTEGER NOT NULL DEFAULT 1,
                 last_triggered_at TEXT,
                 next_run_at TEXT,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 FOREIGN KEY(profile_id) REFERENCES task_profiles(id) ON DELETE CASCADE
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_task_schedules_profile
                 ON task_schedules(profile_id);
             CREATE INDEX IF NOT EXISTS idx_query_history_conn_time
                 ON query_history(connection_id, executed_at DESC);
             CREATE INDEX IF NOT EXISTS idx_query_history_time
                 ON query_history(executed_at DESC);
             CREATE INDEX IF NOT EXISTS idx_task_runs_profile_time
                 ON task_runs(profile_id, executed_at DESC);",
        )?;

        tx.commit()?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let val = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn get_all_settings(&self) -> Result<HashMap<String, String>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare("SELECT key, value FROM app_settings")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(map)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), AppError> {
        if key.trim().is_empty() {
            return Err(AppError::InvalidInput("Setting key cannot be empty".into()));
        }
        if key.len() > MAX_SETTING_KEY_LEN {
            return Err(AppError::InvalidInput(format!(
                "Setting key exceeds maximum length ({MAX_SETTING_KEY_LEN} bytes)"
            )));
        }
        let max_value_len = if key == SETTING_WORKSPACE_SESSION {
            MAX_SESSION_VALUE_LEN
        } else {
            MAX_SETTING_VALUE_LEN
        };
        if value.len() > max_value_len {
            return Err(AppError::InvalidInput(format!(
                "Setting value exceeds maximum length ({max_value_len} bytes)"
            )));
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![key, value, now],
        )?;
        Ok(())
    }

    pub fn list_connection_groups(&self) -> Result<Vec<ConnectionGroup>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare(
            "SELECT id, name, sort_order, created_at
             FROM connection_groups
             ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map([], map_connection_group)?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn save_connection_group(
        &self,
        id: &str,
        name: &str,
        sort_order: Option<i64>,
    ) -> Result<ConnectionGroup, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput("Group name cannot be empty".into()));
        }
        if trimmed.len() > MAX_GROUP_NAME_LEN {
            return Err(AppError::InvalidInput(format!(
                "Group name exceeds maximum length ({MAX_GROUP_NAME_LEN} bytes)"
            )));
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();

        let existing_order: Option<i64> = conn
            .query_row(
                "SELECT sort_order FROM connection_groups WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;

        let resolved_order = match (sort_order, existing_order) {
            (Some(o), _) => o,
            (None, Some(existing)) => existing,
            (None, None) => conn
                .query_row(
                    "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM connection_groups",
                    [],
                    |row| row.get(0),
                )?,
        };

        conn.execute(
            "INSERT INTO connection_groups (id, name, sort_order, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                sort_order = excluded.sort_order",
            params![id, trimmed, resolved_order, now],
        )?;

        let saved = conn.query_row(
            "SELECT id, name, sort_order, created_at
             FROM connection_groups
             WHERE id = ?1",
            params![id],
            map_connection_group,
        )?;
        Ok(saved)
    }

    pub fn find_or_create_group_by_name(&self, name: &str) -> Result<ConnectionGroup, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput("Group name cannot be empty".into()));
        }
        let capped: String = if trimmed.len() > MAX_GROUP_NAME_LEN {
            let mut bytes = 0usize;
            trimmed
                .chars()
                .take_while(|c| {
                    bytes += c.len_utf8();
                    bytes <= MAX_GROUP_NAME_LEN
                })
                .collect()
        } else {
            trimmed.to_string()
        };
        let existing = {
            let conn = self
                .conn
                .lock()
                .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
            conn.query_row(
                "SELECT id, name, sort_order, created_at
                 FROM connection_groups
                 WHERE LOWER(name) = LOWER(?1)
                 ORDER BY sort_order ASC
                 LIMIT 1",
                params![capped],
                map_connection_group,
            )
            .optional()?
        };
        if let Some(group) = existing {
            return Ok(group);
        }
        let new_id = uuid::Uuid::new_v4().to_string();
        self.save_connection_group(&new_id, &capped, None)
    }

    pub fn delete_connection_group(&self, id: &str) -> Result<(), AppError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let tx = conn.transaction()?;
        // Explicitly clear group_id before delete (belt-and-suspenders alongside ON DELETE SET NULL)
        // so connections are strictly preserved.
        tx.execute(
            "UPDATE connections SET group_id = NULL WHERE group_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM connection_groups WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn move_connection_to_group(
        &self,
        connection_id: &str,
        group_id: Option<&str>,
    ) -> Result<ConnectionSummary, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let normalized_group = group_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(gid) = normalized_group {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM connection_groups WHERE id = ?1)",
                params![gid],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(AppError::NotFound(format!(
                    "Connection group not found: {gid}"
                )));
            }
        }
        let now = Utc::now().to_rfc3339();
        let affected = conn.execute(
            "UPDATE connections SET group_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![normalized_group, now, connection_id],
        )?;
        if affected == 0 {
            return Err(AppError::NotFound(format!(
                "Connection not found: {connection_id}"
            )));
        }
        let summary = conn.query_row(
            "SELECT id, group_id, name, db_type, host, port, username, database_name,
                    color_tag, read_only,
                    encrypted_password IS NOT NULL,
                    encrypted_ssh_secret IS NOT NULL,
                    encrypted_proxy_password IS NOT NULL,
                    options_json, created_at, updated_at
             FROM connections
             WHERE id = ?1",
            params![connection_id],
            map_connection_summary,
        )?;
        Ok(summary)
    }

    pub fn list_connections(&self) -> Result<Vec<ConnectionSummary>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare(
            "SELECT id, group_id, name, db_type, host, port, username, database_name,
                    color_tag, read_only,
                    encrypted_password IS NOT NULL,
                    encrypted_ssh_secret IS NOT NULL,
                    encrypted_proxy_password IS NOT NULL,
                    options_json, created_at, updated_at
             FROM connections
             ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], map_connection_summary)?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn get_connection(&self, id: &str) -> Result<Option<StoredConnectionRecord>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let rec = conn
            .query_row(
                "SELECT id, name, db_type, host, port, username,
                        encrypted_password, encrypted_ssh_secret, encrypted_proxy_password,
                        database_name, read_only, options_json
                 FROM connections
                 WHERE id = ?1",
                params![id],
                |row| {
                    Ok(StoredConnectionRecord {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        db_type: row.get(2)?,
                        host: row.get(3)?,
                        port: row.get(4)?,
                        username: row.get(5)?,
                        encrypted_password: row.get(6)?,
                        encrypted_ssh_secret: row.get(7)?,
                        encrypted_proxy_password: row.get(8)?,
                        database_name: row.get(9)?,
                        read_only: row.get::<_, i64>(10)? != 0,
                        options_json: row.get(11)?,
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    pub fn save_connection(
        &self,
        record: &UpsertConnectionRecord,
        password_update: PasswordUpdate,
        ssh_secret_update: PasswordUpdate,
        proxy_password_update: PasswordUpdate,
    ) -> Result<ConnectionSummary, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();

        let normalized_group = record
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(gid) = normalized_group {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM connection_groups WHERE id = ?1)",
                params![gid],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(AppError::NotFound(format!(
                    "Connection group not found: {gid}"
                )));
            }
        }

        let existing: Option<(Option<String>, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT encrypted_password, encrypted_ssh_secret, encrypted_proxy_password
                 FROM connections WHERE id = ?1",
                params![record.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        let (prev_db, prev_ssh, prev_proxy) = existing.unwrap_or((None, None, None));
        let resolved_db_pw = match password_update {
            PasswordUpdate::KeepExisting => prev_db,
            PasswordUpdate::Set(val) => val,
        };
        let resolved_ssh = match ssh_secret_update {
            PasswordUpdate::KeepExisting => prev_ssh,
            PasswordUpdate::Set(val) => val,
        };
        let resolved_proxy = match proxy_password_update {
            PasswordUpdate::KeepExisting => prev_proxy,
            PasswordUpdate::Set(val) => val,
        };

        conn.execute(
            "INSERT INTO connections (
                id, group_id, name, db_type, host, port, username,
                encrypted_password, encrypted_ssh_secret, encrypted_proxy_password,
                database_name, color_tag, read_only, options_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)
             ON CONFLICT(id) DO UPDATE SET
                group_id = excluded.group_id,
                name = excluded.name,
                db_type = excluded.db_type,
                host = excluded.host,
                port = excluded.port,
                username = excluded.username,
                encrypted_password = excluded.encrypted_password,
                encrypted_ssh_secret = excluded.encrypted_ssh_secret,
                encrypted_proxy_password = excluded.encrypted_proxy_password,
                database_name = excluded.database_name,
                color_tag = excluded.color_tag,
                read_only = excluded.read_only,
                options_json = excluded.options_json,
                updated_at = excluded.updated_at",
            params![
                record.id,
                normalized_group,
                record.name,
                record.db_type,
                record.host,
                record.port,
                record.username,
                resolved_db_pw,
                resolved_ssh,
                resolved_proxy,
                record.database_name,
                record.color_tag,
                if record.read_only { 1 } else { 0 },
                record.options_json,
                now
            ],
        )?;

        let summary = conn.query_row(
            "SELECT id, group_id, name, db_type, host, port, username, database_name,
                    color_tag, read_only,
                    encrypted_password IS NOT NULL,
                    encrypted_ssh_secret IS NOT NULL,
                    encrypted_proxy_password IS NOT NULL,
                    options_json, created_at, updated_at
             FROM connections
             WHERE id = ?1",
            params![record.id],
            map_connection_summary,
        )?;
        Ok(summary)
    }

    pub fn delete_connection(&self, id: &str) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        conn.execute("DELETE FROM connections WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn insert_query_history(&self, item: &NewQueryHistoryRecord) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO query_history (
                id, connection_id, database_name, sql_text, duration_ms,
                row_count, status, error_message, executed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                item.id,
                item.connection_id,
                item.database_name,
                item.sql_text,
                item.duration_ms,
                item.row_count,
                item.status,
                item.error_message,
                now
            ],
        )?;
        let _ = conn.execute(
            "DELETE FROM query_history
             WHERE id NOT IN (
                 SELECT id FROM query_history
                 ORDER BY executed_at DESC, rowid DESC
                 LIMIT ?1
             )",
            params![MAX_QUERY_HISTORY_ROWS],
        );
        Ok(())
    }

    pub fn list_query_history(
        &self,
        connection_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<QueryHistoryItem>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let clamped = limit.clamp(1, MAX_HISTORY_LIMIT) as i64;
        let mut list = Vec::new();

        if let Some(cid) = connection_id {
            let mut stmt = conn.prepare(
                "SELECT id, connection_id, database_name, sql_text, duration_ms,
                        row_count, status, error_message, executed_at
                 FROM query_history
                 WHERE connection_id = ?1
                 ORDER BY executed_at DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![cid, clamped], map_history_item)?;
            for row in rows {
                list.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, connection_id, database_name, sql_text, duration_ms,
                        row_count, status, error_message, executed_at
                 FROM query_history
                 ORDER BY executed_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![clamped], map_history_item)?;
            for row in rows {
                list.push(row?);
            }
        }

        Ok(list)
    }

    pub fn clear_query_history(&self, connection_id: Option<&str>) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        if let Some(cid) = connection_id {
            conn.execute(
                "DELETE FROM query_history WHERE connection_id = ?1",
                params![cid],
            )?;
        } else {
            conn.execute("DELETE FROM query_history", [])?;
        }
        Ok(())
    }

    pub fn list_snippets(&self) -> Result<Vec<SqlSnippet>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare(
            "SELECT id, title, description, sql_text, tags, created_at, updated_at
             FROM sql_snippets
             ORDER BY updated_at DESC, title ASC",
        )?;
        let rows = stmt.query_map([], map_snippet)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn save_snippet(&self, rec: &UpsertSnippetRecord) -> Result<SqlSnippet, AppError> {
        if rec.title.trim().is_empty() {
            return Err(AppError::InvalidInput("Snippet title cannot be empty".into()));
        }
        if rec.sql_text.trim().is_empty() {
            return Err(AppError::InvalidInput("Snippet SQL cannot be empty".into()));
        }
        if rec.title.len() > MAX_SNIPPET_TITLE_LEN {
            return Err(AppError::InvalidInput(format!(
                "Snippet title exceeds {MAX_SNIPPET_TITLE_LEN} bytes"
            )));
        }
        if rec.description.len() > MAX_SNIPPET_DESC_LEN {
            return Err(AppError::InvalidInput(format!(
                "Snippet description exceeds {MAX_SNIPPET_DESC_LEN} bytes"
            )));
        }
        if rec.tags.len() > MAX_SNIPPET_TAGS_LEN {
            return Err(AppError::InvalidInput(format!(
                "Snippet tags exceed {MAX_SNIPPET_TAGS_LEN} bytes"
            )));
        }
        if rec.sql_text.len() > MAX_SNIPPET_SQL_LEN {
            return Err(AppError::InvalidInput(format!(
                "Snippet SQL exceeds {MAX_SNIPPET_SQL_LEN} bytes"
            )));
        }

        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO sql_snippets (id, title, description, sql_text, tags, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                description = excluded.description,
                sql_text = excluded.sql_text,
                tags = excluded.tags,
                updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.title.trim(),
                rec.description.trim(),
                rec.sql_text,
                rec.tags.trim(),
                now
            ],
        )?;
        let saved = conn.query_row(
            "SELECT id, title, description, sql_text, tags, created_at, updated_at
             FROM sql_snippets
             WHERE id = ?1",
            params![rec.id],
            map_snippet,
        )?;
        Ok(saved)
    }

    pub fn delete_snippet(&self, id: &str) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        conn.execute("DELETE FROM sql_snippets WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_task_profiles(&self) -> Result<Vec<TaskProfile>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare(
            "SELECT id, name, kind, description, config_json, created_at, updated_at, last_run_at, last_status
             FROM task_profiles
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], map_task_profile)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_task_profile(&self, id: &str) -> Result<Option<TaskProfile>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let item = conn
            .query_row(
                "SELECT id, name, kind, description, config_json, created_at, updated_at, last_run_at, last_status
                 FROM task_profiles
                 WHERE id = ?1",
                params![id],
                map_task_profile,
            )
            .optional()?;
        Ok(item)
    }

    pub fn save_task_profile(&self, rec: &UpsertTaskProfileRecord) -> Result<TaskProfile, AppError> {
        let name = rec.name.trim();
        if name.is_empty() || name.len() > MAX_TASK_NAME_LEN {
            return Err(AppError::InvalidInput(format!(
                "Task profile name must be between 1 and {MAX_TASK_NAME_LEN} bytes"
            )));
        }
        let kind = rec.kind.trim();
        if !matches!(
            kind,
            "export_table"
                | "export_query"
                | "export_sql_dump"
                | "schema_diff"
                | "data_diff"
                | "pipeline"
        ) {
            return Err(AppError::InvalidInput(format!(
                "Unsupported task profile kind: {kind}"
            )));
        }
        if rec.description.len() > MAX_TASK_DESC_LEN {
            return Err(AppError::InvalidInput(format!(
                "Task description exceeds {MAX_TASK_DESC_LEN} bytes"
            )));
        }
        if rec.config_json.len() > MAX_TASK_CONFIG_LEN {
            return Err(AppError::InvalidInput(format!(
                "Task config exceeds {MAX_TASK_CONFIG_LEN} bytes"
            )));
        }
        let parsed: serde_json::Value = serde_json::from_str(&rec.config_json)
            .map_err(|e| AppError::InvalidInput(format!("Task config must be valid JSON: {e}")))?;
        if !parsed.is_object() {
            return Err(AppError::InvalidInput(
                "Task config JSON must be an object".into(),
            ));
        }

        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO task_profiles (id, name, kind, description, config_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                kind = excluded.kind,
                description = excluded.description,
                config_json = excluded.config_json,
                updated_at = excluded.updated_at",
            params![rec.id, name, kind, rec.description.trim(), rec.config_json, now],
        )?;
        let saved = conn.query_row(
            "SELECT id, name, kind, description, config_json, created_at, updated_at, last_run_at, last_status
             FROM task_profiles
             WHERE id = ?1",
            params![rec.id],
            map_task_profile,
        )?;
        Ok(saved)
    }

    pub fn delete_task_profile(&self, id: &str) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        conn.execute("DELETE FROM task_profiles WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn record_task_run(&self, rec: &NewTaskRunRecord) -> Result<TaskRun, AppError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let tx = conn.transaction()?;
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO task_runs (id, profile_id, status, summary, error_message, duration_ms, executed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                rec.id,
                rec.profile_id,
                rec.status,
                rec.summary,
                rec.error_message,
                rec.duration_ms,
                now
            ],
        )?;
        tx.execute(
            "UPDATE task_profiles SET last_run_at = ?1, last_status = ?2 WHERE id = ?3",
            params![now, rec.status, rec.profile_id],
        )?;
        let (max_runs, max_days): (i64, i64) = tx
            .query_row(
                "SELECT retention_max_runs, retention_max_days FROM task_schedules WHERE profile_id = ?1",
                params![rec.profile_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or((MAX_TASK_RUNS_PER_PROFILE as i64, 0));
        let keep_runs = max_runs.clamp(1, 500);
        if max_days > 0 {
            let cutoff = (Utc::now() - chrono::Duration::days(max_days.min(3650))).to_rfc3339();
            tx.execute(
                "DELETE FROM task_runs WHERE profile_id = ?1 AND executed_at < ?2",
                params![rec.profile_id, cutoff],
            )?;
        }
        tx.execute(
            "DELETE FROM task_runs
             WHERE profile_id = ?1
               AND id NOT IN (
                   SELECT id FROM task_runs
                   WHERE profile_id = ?1
                   ORDER BY executed_at DESC, rowid DESC
                   LIMIT ?2
               )",
            params![rec.profile_id, keep_runs],
        )?;
        let saved = tx.query_row(
            "SELECT id, profile_id, status, summary, error_message, duration_ms, executed_at
             FROM task_runs WHERE id = ?1",
            params![rec.id],
            map_task_run,
        )?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn list_task_runs(
        &self,
        profile_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TaskRun>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let clamped = limit.clamp(1, 200) as i64;
        let mut out = Vec::new();
        if let Some(pid) = profile_id {
            let mut stmt = conn.prepare(
                "SELECT id, profile_id, status, summary, error_message, duration_ms, executed_at
                 FROM task_runs
                 WHERE profile_id = ?1
                 ORDER BY executed_at DESC, rowid DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pid, clamped], map_task_run)?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, profile_id, status, summary, error_message, duration_ms, executed_at
                 FROM task_runs
                 ORDER BY executed_at DESC, rowid DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![clamped], map_task_run)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn clear_task_runs(&self, profile_id: Option<&str>) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        if let Some(pid) = profile_id {
            conn.execute("DELETE FROM task_runs WHERE profile_id = ?1", params![pid])?;
        } else {
            conn.execute("DELETE FROM task_runs", [])?;
        }
        Ok(())
    }

    pub fn list_task_schedules(&self) -> Result<Vec<TaskSchedule>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare(
            "SELECT id, profile_id, enabled, schedule_kind, interval_secs, cron_expr,
                    retention_max_runs, retention_max_days, notify_on_failure,
                    last_triggered_at, next_run_at, created_at, updated_at
             FROM task_schedules
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map([], map_task_schedule)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_task_schedule_by_profile(
        &self,
        profile_id: &str,
    ) -> Result<Option<TaskSchedule>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let item = conn
            .query_row(
                "SELECT id, profile_id, enabled, schedule_kind, interval_secs, cron_expr,
                        retention_max_runs, retention_max_days, notify_on_failure,
                        last_triggered_at, next_run_at, created_at, updated_at
                 FROM task_schedules
                 WHERE profile_id = ?1",
                params![profile_id],
                map_task_schedule,
            )
            .optional()?;
        Ok(item)
    }

    pub fn save_task_schedule(
        &self,
        rec: &UpsertTaskScheduleRecord,
    ) -> Result<TaskSchedule, AppError> {
        let kind = rec.schedule_kind.trim().to_ascii_lowercase();
        if !matches!(kind.as_str(), "interval" | "cron") {
            return Err(AppError::InvalidInput(format!(
                "Unsupported schedule kind: {kind}"
            )));
        }
        if kind == "interval" {
            let secs = rec.interval_secs.unwrap_or(0);
            if !(30..=2_592_000).contains(&secs) {
                return Err(AppError::InvalidInput(
                    "Interval seconds must be between 30 and 2592000".into(),
                ));
            }
        }
        let max_runs = rec.retention_max_runs.clamp(1, 500);
        let max_days = rec.retention_max_days.clamp(0, 3650);

        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM task_profiles WHERE id = ?1",
                params![rec.profile_id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(AppError::NotFound(format!(
                "Task profile not found: {}",
                rec.profile_id
            )));
        }

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO task_schedules (
                id, profile_id, enabled, schedule_kind, interval_secs, cron_expr,
                retention_max_runs, retention_max_days, notify_on_failure,
                next_run_at, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
             ON CONFLICT(profile_id) DO UPDATE SET
                enabled = excluded.enabled,
                schedule_kind = excluded.schedule_kind,
                interval_secs = excluded.interval_secs,
                cron_expr = excluded.cron_expr,
                retention_max_runs = excluded.retention_max_runs,
                retention_max_days = excluded.retention_max_days,
                notify_on_failure = excluded.notify_on_failure,
                next_run_at = excluded.next_run_at,
                updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.profile_id,
                if rec.enabled { 1 } else { 0 },
                kind,
                rec.interval_secs,
                rec.cron_expr.as_deref().map(str::trim),
                max_runs,
                max_days,
                if rec.notify_on_failure { 1 } else { 0 },
                rec.next_run_at,
                now
            ],
        )?;
        let saved = conn.query_row(
            "SELECT id, profile_id, enabled, schedule_kind, interval_secs, cron_expr,
                    retention_max_runs, retention_max_days, notify_on_failure,
                    last_triggered_at, next_run_at, created_at, updated_at
             FROM task_schedules
             WHERE profile_id = ?1",
            params![rec.profile_id],
            map_task_schedule,
        )?;
        Ok(saved)
    }

    pub fn delete_task_schedule(&self, profile_id: &str) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        conn.execute(
            "DELETE FROM task_schedules WHERE profile_id = ?1",
            params![profile_id],
        )?;
        Ok(())
    }

    pub fn update_task_schedule_times(
        &self,
        profile_id: &str,
        last_triggered_at: Option<&str>,
        next_run_at: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        if let Some(last) = last_triggered_at {
            conn.execute(
                "UPDATE task_schedules SET last_triggered_at = ?1, next_run_at = ?2, updated_at = ?3
                 WHERE profile_id = ?4",
                params![last, next_run_at, Utc::now().to_rfc3339(), profile_id],
            )?;
        } else {
            conn.execute(
                "UPDATE task_schedules SET next_run_at = ?1, updated_at = ?2
                 WHERE profile_id = ?3",
                params![next_run_at, Utc::now().to_rfc3339(), profile_id],
            )?;
        }
        Ok(())
    }

    pub fn prune_task_runs_with_policy(
        &self,
        profile_id: &str,
        max_runs: usize,
        max_days: u32,
    ) -> Result<usize, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut deleted = 0usize;
        if max_days > 0 {
            let cutoff =
                (Utc::now() - chrono::Duration::days(max_days.min(3650) as i64)).to_rfc3339();
            deleted += conn.execute(
                "DELETE FROM task_runs WHERE profile_id = ?1 AND executed_at < ?2",
                params![profile_id, cutoff],
            )?;
        }
        let keep = max_runs.clamp(1, 500) as i64;
        deleted += conn.execute(
            "DELETE FROM task_runs
             WHERE profile_id = ?1
               AND id NOT IN (
                   SELECT id FROM task_runs
                   WHERE profile_id = ?1
                   ORDER BY executed_at DESC, rowid DESC
                   LIMIT ?2
               )",
            params![profile_id, keep],
        )?;
        Ok(deleted)
    }
}

fn map_task_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSchedule> {
    Ok(TaskSchedule {
        id: row.get(0)?,
        profile_id: row.get(1)?,
        enabled: row.get::<_, i64>(2)? != 0,
        schedule_kind: row.get(3)?,
        interval_secs: row.get(4)?,
        cron_expr: row.get(5)?,
        retention_max_runs: row.get(6)?,
        retention_max_days: row.get(7)?,
        notify_on_failure: row.get::<_, i64>(8)? != 0,
        last_triggered_at: row.get(9)?,
        next_run_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn map_task_profile(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskProfile> {
    Ok(TaskProfile {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        description: row.get(3)?,
        config_json: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        last_run_at: row.get(7)?,
        last_status: row.get(8)?,
    })
}

fn map_task_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRun> {
    Ok(TaskRun {
        id: row.get(0)?,
        profile_id: row.get(1)?,
        status: row.get(2)?,
        summary: row.get(3)?,
        error_message: row.get(4)?,
        duration_ms: row.get(5)?,
        executed_at: row.get(6)?,
    })
}

fn map_connection_group(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionGroup> {
    Ok(ConnectionGroup {
        id: row.get(0)?,
        name: row.get(1)?,
        sort_order: row.get(2)?,
        created_at: row.get(3)?,
    })
}

fn map_snippet(row: &rusqlite::Row<'_>) -> rusqlite::Result<SqlSnippet> {
    Ok(SqlSnippet {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        sql_text: row.get(3)?,
        tags: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn map_connection_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionSummary> {
    Ok(ConnectionSummary {
        id: row.get(0)?,
        group_id: row.get(1)?,
        name: row.get(2)?,
        db_type: row.get(3)?,
        host: row.get(4)?,
        port: row.get(5)?,
        username: row.get(6)?,
        database_name: row.get(7)?,
        color_tag: row.get(8)?,
        read_only: row.get::<_, i64>(9)? != 0,
        has_password: row.get(10)?,
        has_ssh_secret: row.get(11)?,
        has_proxy_password: row.get(12)?,
        options_json: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn map_history_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueryHistoryItem> {
    Ok(QueryHistoryItem {
        id: row.get(0)?,
        connection_id: row.get(1)?,
        database_name: row.get(2)?,
        sql_text: row.get(3)?,
        duration_ms: row.get(4)?,
        row_count: row.get(5)?,
        status: row.get(6)?,
        error_message: row.get(7)?,
        executed_at: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn temp_db_path() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("dbcat-storage-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dbcat.db");
        (dir, db)
    }

    fn sample_record(id: &str, name: &str) -> UpsertConnectionRecord {
        UpsertConnectionRecord {
            id: id.into(),
            group_id: None,
            name: name.into(),
            db_type: "mysql".into(),
            host: "127.0.0.1".into(),
            port: 13306,
            username: "dbcat".into(),
            database_name: Some("dbcat_test".into()),
            color_tag: Some("#22c55e".into()),
            read_only: false,
            options_json: "{}".into(),
        }
    }

    #[test]
    fn old_schema_v1_resets_cleanly_to_v2() {
        let (dir, db_path) = temp_db_path();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);
                 INSERT INTO schema_migrations VALUES (1, '2026-01-01');
                 CREATE TABLE connections (id TEXT PRIMARY KEY, name TEXT NOT NULL);",
            )
            .unwrap();
        }

        let storage = LocalStorage::open(&db_path).unwrap();
        assert!(storage.list_connections().unwrap().is_empty());
        let saved = storage
            .save_connection(
                &sample_record("c1", "Fresh"),
                PasswordUpdate::Set(Some("v1:db".into())),
                PasswordUpdate::Set(Some("v1:ssh".into())),
                PasswordUpdate::Set(Some("v1:proxy".into())),
            )
            .unwrap();
        assert!(saved.has_password);
        assert!(saved.has_ssh_secret);
        assert!(saved.has_proxy_password);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_and_connections_persist_secrets_independently() {
        let (dir, db_path) = temp_db_path();
        {
            let storage = LocalStorage::open(&db_path).unwrap();
            storage.set_setting("theme", "light").unwrap();
            storage
                .save_connection(
                    &sample_record("conn-1", "Local MySQL"),
                    PasswordUpdate::Set(Some("v1:db".into())),
                    PasswordUpdate::Set(Some("v1:ssh".into())),
                    PasswordUpdate::Set(Some("v1:proxy".into())),
                )
                .unwrap();
        }

        let reopened = LocalStorage::open(&db_path).unwrap();
        let settings = reopened.get_all_settings().unwrap();
        assert_eq!(settings.get("theme").map(String::as_str), Some("light"));

        // Updating only proxy password preserves db and ssh secrets.
        let updated = reopened
            .save_connection(
                &sample_record("conn-1", "Renamed MySQL"),
                PasswordUpdate::KeepExisting,
                PasswordUpdate::KeepExisting,
                PasswordUpdate::Set(None),
            )
            .unwrap();
        assert_eq!(updated.name, "Renamed MySQL");
        assert!(updated.has_password);
        assert!(updated.has_ssh_secret);
        assert!(!updated.has_proxy_password);

        let stored = reopened.get_connection("conn-1").unwrap().unwrap();
        assert_eq!(stored.encrypted_password.as_deref(), Some("v1:db"));
        assert_eq!(stored.encrypted_ssh_secret.as_deref(), Some("v1:ssh"));
        assert!(stored.encrypted_proxy_password.is_none());

        reopened.delete_connection("conn-1").unwrap();
        assert!(reopened.list_connections().unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_history_insert_list_and_clear() {
        let (dir, db_path) = temp_db_path();
        let storage = LocalStorage::open(&db_path).unwrap();

        storage
            .insert_query_history(&NewQueryHistoryRecord {
                id: "h1".into(),
                connection_id: Some("c1".into()),
                database_name: Some("test_db".into()),
                sql_text: "SELECT 1;".into(),
                duration_ms: Some(12),
                row_count: Some(1),
                status: "success".into(),
                error_message: None,
            })
            .unwrap();

        storage
            .insert_query_history(&NewQueryHistoryRecord {
                id: "h2".into(),
                connection_id: Some("c2".into()),
                database_name: None,
                sql_text: "SELECT bad;".into(),
                duration_ms: Some(4),
                row_count: None,
                status: "error".into(),
                error_message: Some("Unknown column".into()),
            })
            .unwrap();

        assert_eq!(storage.list_query_history(None, 50).unwrap().len(), 2);
        let c1_only = storage.list_query_history(Some("c1"), 50).unwrap();
        assert_eq!(c1_only.len(), 1);
        assert_eq!(c1_only[0].id, "h1");

        storage.clear_query_history(Some("c1")).unwrap();
        assert_eq!(storage.list_query_history(None, 50).unwrap().len(), 1);

        storage.clear_query_history(None).unwrap();
        assert!(storage.list_query_history(None, 50).unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_oversized_setting_key_and_value() {
        let (dir, db_path) = temp_db_path();
        let storage = LocalStorage::open(&db_path).unwrap();

        let big_key = "k".repeat(MAX_SETTING_KEY_LEN + 1);
        assert!(storage.set_setting(&big_key, "ok").is_err());

        let big_val = "v".repeat(MAX_SETTING_VALUE_LEN + 1);
        assert!(storage.set_setting("valid", &big_val).is_err());
        // workspace.session supports up to MAX_SESSION_VALUE_LEN
        assert!(storage.set_setting(SETTING_WORKSPACE_SESSION, &big_val).is_ok());
        let too_big_session = "v".repeat(MAX_SESSION_VALUE_LEN + 1);
        assert!(storage
            .set_setting(SETTING_WORKSPACE_SESSION, &too_big_session)
            .is_err());

        assert!(storage.set_setting("   ", "ok").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn connection_groups_crud_move_and_preserve_connections_on_delete() {
        let (dir, db_path) = temp_db_path();
        let storage = LocalStorage::open(&db_path).unwrap();

        let g1 = storage.save_connection_group("g1", "  Production  ", None).unwrap();
        assert_eq!(g1.name, "Production");
        assert_eq!(g1.sort_order, 0);

        let g2 = storage.find_or_create_group_by_name("Staging").unwrap();
        assert_eq!(g2.sort_order, 1);

        // Case-insensitive dedupe
        let g1_again = storage.find_or_create_group_by_name("production").unwrap();
        assert_eq!(g1_again.id, g1.id);

        // Multi-byte UTF-8 truncation respects MAX_GROUP_NAME_LEN bytes and deduplicates
        let long_cjk = "分".repeat(60); // 180 bytes > 128
        let g_cjk_1 = storage.find_or_create_group_by_name(&long_cjk).unwrap();
        assert!(g_cjk_1.name.len() <= MAX_GROUP_NAME_LEN);
        let g_cjk_2 = storage.find_or_create_group_by_name(&long_cjk).unwrap();
        assert_eq!(g_cjk_2.id, g_cjk_1.id);

        // Missing group rejected cleanly on save_connection
        let mut bad_conn = sample_record("c-bad", "Bad Group");
        bad_conn.group_id = Some("missing-group".into());
        assert!(storage
            .save_connection(
                &bad_conn,
                PasswordUpdate::Set(None),
                PasswordUpdate::Set(None),
                PasswordUpdate::Set(None),
            )
            .is_err());

        // Validation
        assert!(storage.save_connection_group("bad", "   ", None).is_err());

        // Rename preserves sort order
        let g1_ren = storage.save_connection_group("g1", "Prod Cluster", None).unwrap();
        assert_eq!(g1_ren.name, "Prod Cluster");
        assert_eq!(g1_ren.sort_order, 0);

        let conn = storage
            .save_connection(
                &sample_record("c1", "Main DB"),
                PasswordUpdate::Set(None),
                PasswordUpdate::Set(None),
                PasswordUpdate::Set(None),
            )
            .unwrap();
        assert!(conn.group_id.is_none());

        let moved = storage.move_connection_to_group("c1", Some("g1")).unwrap();
        assert_eq!(moved.group_id.as_deref(), Some("g1"));

        assert!(storage
            .move_connection_to_group("c1", Some("missing-group"))
            .is_err());
        assert!(storage
            .move_connection_to_group("missing-conn", Some("g1"))
            .is_err());

        // Deleting a group preserves the connection and sets group_id = NULL
        storage.delete_connection_group("g1").unwrap();
        let conns = storage.list_connections().unwrap();
        assert_eq!(conns.len(), 1);
        assert_eq!(conns[0].id, "c1");
        assert!(conns[0].group_id.is_none());
        assert_eq!(storage.list_connection_groups().unwrap().len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sql_snippets_crud_works() {
        let (dir, db_path) = temp_db_path();
        let storage = LocalStorage::open(&db_path).unwrap();

        let created = storage
            .save_snippet(&UpsertSnippetRecord {
                id: "s1".into(),
                title: "Top Slow Users".into(),
                description: "Find recent active users".into(),
                sql_text: "SELECT * FROM users ORDER BY created_at DESC LIMIT 20;".into(),
                tags: "users, debug".into(),
            })
            .unwrap();
        assert_eq!(created.title, "Top Slow Users");
        assert_eq!(storage.list_snippets().unwrap().len(), 1);

        let updated = storage
            .save_snippet(&UpsertSnippetRecord {
                id: "s1".into(),
                title: "Top Active Users".into(),
                description: "Updated".into(),
                sql_text: "SELECT id FROM users LIMIT 10;".into(),
                tags: "users".into(),
            })
            .unwrap();
        assert_eq!(updated.title, "Top Active Users");
        assert_eq!(updated.created_at, created.created_at);

        assert!(storage
            .save_snippet(&UpsertSnippetRecord {
                id: "s2".into(),
                title: "   ".into(),
                description: "".into(),
                sql_text: "SELECT 1;".into(),
                tags: "".into(),
            })
            .is_err());

        storage.delete_snippet("s1").unwrap();
        assert!(storage.list_snippets().unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_profiles_and_runs_crud_and_cascade() {
        let (dir, db_path) = temp_db_path();
        let storage = LocalStorage::open(&db_path).unwrap();

        // Validation
        assert!(storage
            .save_task_profile(&UpsertTaskProfileRecord {
                id: "bad-kind".into(),
                name: "Bad".into(),
                kind: "unknown_kind".into(),
                description: "".into(),
                config_json: "{}".into(),
            })
            .is_err());
        assert!(storage
            .save_task_profile(&UpsertTaskProfileRecord {
                id: "bad-json".into(),
                name: "Bad".into(),
                kind: "export_table".into(),
                description: "".into(),
                config_json: "[1,2]".into(),
            })
            .is_err());

        let p = storage
            .save_task_profile(&UpsertTaskProfileRecord {
                id: "p1".into(),
                name: "Nightly Users CSV".into(),
                kind: "export_table".into(),
                description: "Export users table".into(),
                config_json: r#"{"connection_id":"c1","database":"app","table":"users"}"#.into(),
            })
            .unwrap();
        assert_eq!(p.kind, "export_table");
        assert!(p.last_run_at.is_none());
        assert_eq!(storage.list_task_profiles().unwrap().len(), 1);

        // Record 52 runs; only latest 50 should remain
        for i in 0..52 {
            storage
                .record_task_run(&NewTaskRunRecord {
                    id: format!("r{i}"),
                    profile_id: "p1".into(),
                    status: if i % 2 == 0 { "success" } else { "error" }.into(),
                    summary: format!("run {i}"),
                    error_message: None,
                    duration_ms: i as i64,
                })
                .unwrap();
        }
        let runs = storage.list_task_runs(Some("p1"), 100).unwrap();
        assert_eq!(runs.len(), MAX_TASK_RUNS_PER_PROFILE);
        assert_eq!(runs[0].id, "r51");

        let refreshed = storage.get_task_profile("p1").unwrap().unwrap();
        assert_eq!(refreshed.last_status.as_deref(), Some("error"));
        assert!(refreshed.last_run_at.is_some());

        // Deleting profile cascades to task_runs
        storage.delete_task_profile("p1").unwrap();
        assert!(storage.list_task_profiles().unwrap().is_empty());
        assert!(storage.list_task_runs(None, 100).unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_schedules_pipeline_and_retention_policy() {
        let (dir, db_path) = temp_db_path();
        let storage = LocalStorage::open(&db_path).unwrap();

        storage
            .save_task_profile(&UpsertTaskProfileRecord {
                id: "pipe1".into(),
                name: "Nightly Pipeline".into(),
                kind: "pipeline".into(),
                description: "Chained job".into(),
                config_json: r#"{"step_profile_ids":[],"stop_on_error":true}"#.into(),
            })
            .unwrap();

        let sched = storage
            .save_task_schedule(&UpsertTaskScheduleRecord {
                id: "s1".into(),
                profile_id: "pipe1".into(),
                enabled: true,
                schedule_kind: "cron".into(),
                interval_secs: None,
                cron_expr: Some("0 2 * * *".into()),
                retention_max_runs: 5,
                retention_max_days: 7,
                notify_on_failure: true,
                next_run_at: Some("2027-01-03T02:00:00Z".into()),
            })
            .unwrap();
        assert!(sched.enabled);
        assert_eq!(sched.retention_max_runs, 5);
        assert_eq!(storage.list_task_schedules().unwrap().len(), 1);

        // Record 8 runs; schedule retention caps at 5
        for i in 0..8 {
            storage
                .record_task_run(&NewTaskRunRecord {
                    id: format!("pr{i}"),
                    profile_id: "pipe1".into(),
                    status: "success".into(),
                    summary: format!("step {i}"),
                    error_message: None,
                    duration_ms: 10,
                })
                .unwrap();
        }
        assert_eq!(storage.list_task_runs(Some("pipe1"), 50).unwrap().len(), 5);
        let pruned = storage.prune_task_runs_with_policy("pipe1", 2, 0).unwrap();
        assert_eq!(pruned, 3);
        assert_eq!(storage.list_task_runs(Some("pipe1"), 50).unwrap().len(), 2);

        // Cascade delete removes schedule too
        storage.delete_task_profile("pipe1").unwrap();
        assert!(storage.get_task_schedule_by_profile("pipe1").unwrap().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
