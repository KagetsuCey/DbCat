pub mod clickhouse;
pub mod data_diff;
pub mod data_transfer;
pub mod db_search;
pub mod ddl;
pub mod er_diagram;
pub mod manager;
pub mod mock_data;
pub mod mongo;
pub mod monitor;
pub mod mssql;
pub mod mutate;
pub mod mysql;
pub mod postgres;
pub mod proxy;
pub mod redis;
pub mod schema_diff;
pub mod sql_split;
pub mod sqlite;
pub mod transfer;
pub mod transfer_multi;
pub mod tunnel;
pub mod users;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbType {
    Mysql,
    Mariadb,
    Postgres,
    Sqlite,
    Redis,
    Clickhouse,
    Mssql,
    Mongo,
}

impl DbType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
            Self::Postgres => "postgres",
            Self::Sqlite => "sqlite",
            Self::Redis => "redis",
            Self::Clickhouse => "clickhouse",
            Self::Mssql => "mssql",
            Self::Mongo => "mongodb",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Postgres => "PostgreSQL",
            Self::Sqlite => "SQLite",
            Self::Redis => "Redis",
            Self::Clickhouse => "ClickHouse",
            Self::Mssql => "SQL Server",
            Self::Mongo => "MongoDB",
        }
    }

    pub fn default_port(&self) -> u16 {
        match self {
            Self::Mysql | Self::Mariadb => 3306,
            Self::Postgres => 5432,
            Self::Sqlite => 0,
            Self::Redis => 6379,
            Self::Clickhouse => 8123,
            Self::Mssql => 1433,
            Self::Mongo => 27017,
        }
    }

    #[allow(dead_code)]
    pub fn supports_schemas(&self) -> bool {
        matches!(self, Self::Postgres | Self::Mssql)
    }

    pub fn from_str_name(value: &str) -> Result<Self, AppError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mysql" => Ok(Self::Mysql),
            "mariadb" => Ok(Self::Mariadb),
            "postgres" | "postgresql" | "pgsql" => Ok(Self::Postgres),
            "sqlite" | "sqlite3" => Ok(Self::Sqlite),
            "redis" | "valkey" => Ok(Self::Redis),
            "clickhouse" | "ch" => Ok(Self::Clickhouse),
            "mssql" | "sqlserver" | "sql_server" => Ok(Self::Mssql),
            "mongodb" | "mongo" => Ok(Self::Mongo),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyType {
    #[default]
    Http,
    Https,
    Socks5,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub proxy_type: ProxyType,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_proxy_port")]
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub accept_invalid_certs: bool,
}

fn default_proxy_port() -> u16 {
    7890
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            proxy_type: ProxyType::Http,
            host: String::new(),
            port: default_proxy_port(),
            username: None,
            accept_invalid_certs: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SshAuthType {
    #[default]
    Password,
    PrivateKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub auth_type: SshAuthType,
    #[serde(default)]
    pub private_key_path: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

impl Default for SshConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: default_ssh_port(),
            username: String::new(),
            auth_type: SshAuthType::Password,
            private_key_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionOptions {
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default)]
    pub ssh: SshConfig,
    #[serde(default)]
    pub proxy: ProxyConfig,
}

fn default_connect_timeout_secs() -> u64 {
    10
}

impl Default for ConnectionOptions {
    fn default() -> Self {
        Self {
            tls_mode: TlsMode::Disabled,
            accept_invalid_certs: false,
            ca_cert_path: None,
            connect_timeout_secs: default_connect_timeout_secs(),
            ssh: SshConfig::default(),
            proxy: ProxyConfig::default(),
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
    pub ssh_secret: Option<String>,
    pub proxy_password: Option<String>,
    pub database: Option<String>,
    pub read_only: bool,
    pub options: ConnectionOptions,
}

impl Drop for ConnectionConfig {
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
pub struct DestructiveWarning {
    pub statement_index: usize,
    pub statement_preview: String,
    pub reason: String,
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
pub struct ObjectDefinitionResponse {
    pub object_type: String,
    pub name: String,
    pub ddl: String,
    pub editable: bool,
    pub read_only: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    StartsWith,
    IsNull,
    IsNotNull,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableFilter {
    pub column: String,
    pub op: FilterOp,
    #[serde(default)]
    pub value: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableSort {
    pub column: String,
    pub direction: SortDirection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TablePageResponse {
    pub database: String,
    #[serde(default)]
    pub schema: Option<String>,
    pub table: String,
    pub page: u32,
    pub page_size: u32,
    pub has_more: bool,
    pub total_rows: Option<String>,
    pub primary_key_columns: Vec<String>,
    pub result: QueryResultSet,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnValueInput {
    pub column: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub is_null: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TableMutation {
    Insert {
        values: Vec<ColumnValueInput>,
    },
    Update {
        pk: Vec<ColumnValueInput>,
        changes: Vec<ColumnValueInput>,
    },
    Delete {
        pk: Vec<ColumnValueInput>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutationResult {
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDesign {
    #[serde(default)]
    pub original_name: Option<String>,
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub auto_increment: bool,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDesign {
    #[serde(default)]
    pub original_name: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    #[serde(default = "default_index_type")]
    pub index_type: String,
}

fn default_index_type() -> String {
    "BTREE".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKeyDesign {
    #[serde(default)]
    pub original_name: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    #[serde(default = "default_fk_rule")]
    pub on_delete: String,
    #[serde(default = "default_fk_rule")]
    pub on_update: String,
}

fn default_fk_rule() -> String {
    "RESTRICT".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDesignDraft {
    pub name: String,
    #[serde(default = "default_engine")]
    pub engine: String,
    #[serde(default = "default_charset")]
    pub charset: String,
    #[serde(default = "default_collation")]
    pub collation: String,
    #[serde(default)]
    pub comment: String,
    pub columns: Vec<ColumnDesign>,
    #[serde(default)]
    pub indexes: Vec<IndexDesign>,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKeyDesign>,
}

fn default_engine() -> String {
    "InnoDB".to_string()
}

fn default_charset() -> String {
    "utf8mb4".to_string()
}

fn default_collation() -> String {
    "utf8mb4_unicode_ci".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TableMaintenanceAction {
    Truncate,
    DropTable,
    DropView,
    Rename { new_name: String },
    Duplicate { new_name: String, with_data: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainPlanResponse {
    pub tabular: QueryResultSet,
    pub json_plan: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub id: u64,
    pub user: String,
    pub host: String,
    pub db: Option<String>,
    pub command: String,
    pub time: i64,
    pub state: Option<String>,
    pub info: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MongoFindResponse {
    pub documents_json: Vec<String>,
    pub total_count: Option<u64>,
    pub duration_ms: u64,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MongoCommandResponse {
    pub result_json: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MongoTransferResult {
    pub row_count: u64,
    pub bytes_processed: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickHousePartStat {
    pub partition: String,
    pub parts: u64,
    pub rows: u64,
    pub bytes_on_disk: u64,
    pub data_uncompressed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickHouseTableStats {
    pub database: String,
    pub table: String,
    pub engine: String,
    pub total_parts: u64,
    pub total_rows: u64,
    pub total_bytes_on_disk: u64,
    pub total_uncompressed_bytes: u64,
    pub compression_ratio: f64,
    pub partitions: Vec<ClickHousePartStat>,
}
