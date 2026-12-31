use serde::{Deserialize, Serialize};

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbType {
    Mysql,
    Mariadb,
}

impl DbType {
    #[allow(dead_code)]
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
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: String,
    pub name: String,
    pub db_type: DbType,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub database: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnMeta {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
}

/// Precision-safe cell representation: integers and decimals are encoded as
/// strings so 64-bit IDs and fixed-point numbers never lose precision in JS.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(String),
    Decimal(String),
    Float(f64),
    Text(String),
    Bytes(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResult {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<CellValue>>,
    pub affected_rows: u64,
    pub duration_ms: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverCapabilities {
    pub supports_schemas: bool,
    pub supports_transactions: bool,
    pub supports_cancel_query: bool,
    pub supports_explain: bool,
}

/// Core driver boundary implemented per database engine starting in Phase 1.
#[allow(async_fn_in_trait, dead_code)]
pub trait DbDriver: Send + Sync {
    fn db_type(&self) -> DbType;
    fn capabilities(&self) -> DriverCapabilities;

    async fn ping(&self) -> Result<(), AppError>;
    async fn list_databases(&self) -> Result<Vec<String>, AppError>;
    async fn list_tables(&self, database: &str) -> Result<Vec<String>, AppError>;
    async fn execute_query(&self, sql: &str, limit: Option<usize>) -> Result<QueryResult, AppError>;
    async fn cancel_query(&self, query_id: &str) -> Result<(), AppError>;
    async fn close(&self) -> Result<(), AppError>;
}
