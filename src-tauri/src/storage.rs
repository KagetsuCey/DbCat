use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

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
    pub options_json: String,
    pub created_at: String,
    pub updated_at: String,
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
    pub encrypted_password: Option<String>,
    pub database_name: Option<String>,
    pub color_tag: Option<String>,
    pub read_only: bool,
    pub options_json: String,
}

pub struct LocalStorage {
    conn: Mutex<Connection>,
}

const MAX_SETTING_KEY_LEN: usize = 128;
const MAX_SETTING_VALUE_LEN: usize = 65_536;

impl LocalStorage {
    pub fn open(db_path: &Path) -> Result<Self, AppError> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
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
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            );",
        )?;

        let applied: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 1)",
            [],
            |row| row.get(0),
        )?;

        if !applied {
            let now = Utc::now().to_rfc3339();
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_settings (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS connection_groups (
                     id TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     sort_order INTEGER NOT NULL DEFAULT 0,
                     created_at TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS connections (
                     id TEXT PRIMARY KEY,
                     group_id TEXT,
                     name TEXT NOT NULL,
                     db_type TEXT NOT NULL,
                     host TEXT NOT NULL,
                     port INTEGER NOT NULL,
                     username TEXT NOT NULL,
                     encrypted_password TEXT,
                     database_name TEXT,
                     color_tag TEXT,
                     read_only INTEGER NOT NULL DEFAULT 0,
                     options_json TEXT NOT NULL DEFAULT '{}',
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     FOREIGN KEY(group_id) REFERENCES connection_groups(id) ON DELETE SET NULL
                 );
                 CREATE TABLE IF NOT EXISTS query_history (
                     id TEXT PRIMARY KEY,
                     connection_id TEXT,
                     database_name TEXT,
                     sql_text TEXT NOT NULL,
                     duration_ms INTEGER,
                     row_count INTEGER,
                     status TEXT NOT NULL,
                     error_message TEXT,
                     executed_at TEXT NOT NULL
                 );",
            )?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
                params![now],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    pub fn get_all_settings(&self) -> Result<HashMap<String, String>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare("SELECT key, value FROM app_settings")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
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
        if value.len() > MAX_SETTING_VALUE_LEN {
            return Err(AppError::InvalidInput(format!(
                "Setting value exceeds maximum length ({MAX_SETTING_VALUE_LEN} bytes)"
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

    pub fn list_connections(&self) -> Result<Vec<ConnectionSummary>, AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let mut stmt = conn.prepare(
            "SELECT id, group_id, name, db_type, host, port, username, database_name,
                    color_tag, read_only, encrypted_password IS NOT NULL, options_json,
                    created_at, updated_at
             FROM connections
             ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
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
                options_json: row.get(11)?,
                created_at: row.get(12)?,
                updated_at: row.get(13)?,
            })
        })?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    #[allow(dead_code)]
    pub fn upsert_connection(&self, record: &UpsertConnectionRecord) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Storage("Storage mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO connections (
                id, group_id, name, db_type, host, port, username, encrypted_password,
                database_name, color_tag, read_only, options_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
             ON CONFLICT(id) DO UPDATE SET
                group_id = excluded.group_id,
                name = excluded.name,
                db_type = excluded.db_type,
                host = excluded.host,
                port = excluded.port,
                username = excluded.username,
                encrypted_password = excluded.encrypted_password,
                database_name = excluded.database_name,
                color_tag = excluded.color_tag,
                read_only = excluded.read_only,
                options_json = excluded.options_json,
                updated_at = excluded.updated_at",
            params![
                record.id,
                record.group_id,
                record.name,
                record.db_type,
                record.host,
                record.port,
                record.username,
                record.encrypted_password,
                record.database_name,
                record.color_tag,
                if record.read_only { 1 } else { 0 },
                record.options_json,
                now
            ],
        )?;
        Ok(())
    }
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

    #[test]
    fn settings_and_connections_persist_across_reopen() {
        let (dir, db_path) = temp_db_path();
        {
            let storage = LocalStorage::open(&db_path).unwrap();
            storage.set_setting("theme", "light").unwrap();
            storage
                .upsert_connection(&UpsertConnectionRecord {
                    id: "conn-1".into(),
                    group_id: None,
                    name: "Local MySQL".into(),
                    db_type: "mysql".into(),
                    host: "127.0.0.1".into(),
                    port: 13306,
                    username: "dbcat".into(),
                    encrypted_password: Some("v1:abc:def".into()),
                    database_name: Some("dbcat_test".into()),
                    color_tag: Some("#22c55e".into()),
                    read_only: false,
                    options_json: "{}".into(),
                })
                .unwrap();
        }

        let reopened = LocalStorage::open(&db_path).unwrap();
        let settings = reopened.get_all_settings().unwrap();
        assert_eq!(settings.get("theme").map(String::as_str), Some("light"));

        let connections = reopened.list_connections().unwrap();
        assert_eq!(connections.len(), 1);
        assert_eq!(connections[0].name, "Local MySQL");
        assert!(connections[0].has_password);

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

        assert!(storage.set_setting("   ", "ok").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
