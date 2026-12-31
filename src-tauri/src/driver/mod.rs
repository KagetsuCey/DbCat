pub mod manager;
pub mod mysql;
pub mod sql_split;

use serde::{Deserialize, Serialize};

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbType {
    Mysql,
    Mariadb,
}

impl DbType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
        }
    }

    pub fn from_str_name(value: &str) -> Result<Self, AppError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mysql" => Ok(Self::Mysql),
            "mariadb" => Ok(Self::Mariadb),
            other => Err(AppError::InvalidInput(format!(
                "Unsupported database type: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TlsMode {
    #[default]
    Disabled,
    Preferred,
    Required,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionOptions {
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
}

fn default_connect_timeout_secs() -> u64 {
    10
}

impl Default for ConnectionOptions {
    fn default() -> Self {
        Self {
            tls_mode: TlsMode::Disabled,
            accept_invalid_certs: false,
            connect_timeout_secs: default_connect_timeout_secs(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionConfig {
    pub id: String,
    pub db_type: DbType,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub database: Option<String>,
    pub read_only: bool,
    pub options: ConnectionOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PingResult {
    pub server_version: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableInfo {
    pub name: String,
    pub table_type: String,
    pub engine: Option<String>,
    pub table_rows: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutineInfo {
    pub name: String,
    pub routine_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseObjects {
    pub tables: Vec<TableInfo>,
    pub views: Vec<TableInfo>,
    pub routines: Vec<RoutineInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub column_type: String,
    pub nullable: bool,
    pub column_key: String,
    pub default_value: Option<String>,
    pub extra: String,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub non_unique: bool,
    pub index_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnMeta {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub table: String,
}

/// Precision-safe cell representation: integers and decimals are encoded as
/// strings so 64-bit IDs and fixed-point numbers never lose precision in JS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(String),
    Decimal(String),
    Float(f64),
    Text(String),
    Json(String),
    DateTime(String),
    Bytes(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResultSet {
    pub statement_index: usize,
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<CellValue>>,
    pub affected_rows: u64,
    pub last_insert_id: Option<String>,
    pub duration_ms: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryExecutionResponse {
    pub query_id: String,
    pub results: Vec<QueryResultSet>,
    pub total_duration_ms: u64,
    pub executed_statements: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TablePageResponse {
    pub database: String,
    pub table: String,
    pub page: u32,
    pub page_size: u32,
    pub has_more: bool,
    pub total_rows: Option<String>,
    pub result: QueryResultSet,
}
