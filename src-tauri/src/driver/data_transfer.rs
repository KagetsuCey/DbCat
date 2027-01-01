use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::driver::clickhouse;
use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::mssql;
use crate::driver::mysql;
use crate::driver::postgres;
use crate::driver::sql_split::{
    is_read_only_statement_with_opts, quote_double_ident, quote_mysql_ident,
    split_sql_statements_with_lex, SqlLexOptions,
};
use crate::driver::sqlite;
use crate::driver::transfer::{TransferProgress, PROGRESS_INTERVAL};
use crate::driver::{CellValue, ColumnMeta, DbType, QueryResultSet};
use crate::error::AppError;

const DEFAULT_BATCH_SIZE: usize = 500;
const HARD_MAX_BATCH_SIZE: usize = 2000;
const MSSQL_MAX_BATCH_ROWS: usize = 1000;
const DEFAULT_MAX_ROWS: usize = 10_000;
const HARD_MAX_ROWS: usize = 50_000;
const MAX_SOURCE_SQL_LEN: usize = 2_000_000;

#[derive(Debug, Clone, Deserialize)]
pub struct DataTransferRequest {
    pub source_connection_id: String,
    #[serde(default)]
    pub source_database: Option<String>,
    #[serde(default)]
    pub source_schema: Option<String>,
    #[serde(default)]
    pub source_table: Option<String>,
    #[serde(default)]
    pub source_sql: Option<String>,
    pub target_connection_id: String,
    #[serde(default)]
    pub target_database: Option<String>,
    #[serde(default)]
    pub target_schema: Option<String>,
    pub target_table: String,
    #[serde(default)]
    pub create_table: bool,
    #[serde(default)]
    pub truncate_target: bool,
    #[serde(default)]
    pub batch_size: Option<usize>,
    #[serde(default)]
    pub max_rows: Option<usize>,
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DataTransferResult {
    pub transferred_rows: u64,
    pub batches: usize,
    pub table_created: bool,
    pub truncated_target: bool,
    pub source_truncated: bool,
    pub duration_ms: u64,
    pub cancelled: bool,
}

pub fn quote_ident(name: &str, db_type: DbType) -> Result<String, AppError> {
    match db_type {
        DbType::Mysql | DbType::Mariadb | DbType::Clickhouse => quote_mysql_ident(name),
        DbType::Postgres | DbType::Sqlite => quote_double_ident(name),
        DbType::Mssql => mssql::quote_mssql_ident(name),
        DbType::Redis | DbType::Mongo => Err(AppError::InvalidInput(
            "Direct SQL data transfer is only supported for SQL engines".into(),
        )),
    }
}

pub fn format_qualified_table(
    db: Option<&str>,
    schema: Option<&str>,
    table: &str,
    db_type: DbType,
) -> Result<String, AppError> {
    let tbl = table.trim();
    if tbl.is_empty() {
        return Err(AppError::InvalidInput("Table name cannot be empty".into()));
    }
    let db_opt = db.map(str::trim).filter(|s| !s.is_empty());
    let sch_opt = schema.map(str::trim).filter(|s| !s.is_empty());
    let tbl_q = quote_ident(tbl, db_type)?;

    match db_type {
        DbType::Mysql | DbType::Mariadb | DbType::Clickhouse => {
            if let Some(d) = db_opt {
                Ok(format!("{}.{}", quote_ident(d, db_type)?, tbl_q))
            } else {
                Ok(tbl_q)
            }
        }
        DbType::Postgres => {
            let sch = sch_opt.unwrap_or("public");
            Ok(format!("{}.{}", quote_ident(sch, db_type)?, tbl_q))
        }
        DbType::Mssql => {
            let sch = sch_opt.unwrap_or("dbo");
            let sch_q = quote_ident(sch, db_type)?;
            if let Some(d) = db_opt {
                Ok(format!("{}.{}.{}", quote_ident(d, db_type)?, sch_q, tbl_q))
            } else {
                Ok(format!("{sch_q}.{tbl_q}"))
            }
        }
        DbType::Sqlite => {
            if let Some(d) = db_opt {
                Ok(format!("{}.{}", quote_ident(d, db_type)?, tbl_q))
            } else {
                Ok(tbl_q)
            }
        }
        DbType::Redis | DbType::Mongo => Err(AppError::InvalidInput(
            "Direct SQL data transfer is only supported for SQL engines".into(),
        )),
    }
}

fn unwrap_clickhouse_type(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        if let Some(inner) = s
            .strip_prefix("Nullable(")
            .and_then(|v| v.strip_suffix(')'))
        {
            s = inner.trim();
            continue;
        }
        if let Some(inner) = s
            .strip_prefix("LowCardinality(")
            .and_then(|v| v.strip_suffix(')'))
        {
            s = inner.trim();
            continue;
        }
        break;
    }
    s
}

/// Maps a source column data type string into a compatible target-dialect column type.
pub fn map_column_type(src_type: &str, target_db: DbType) -> String {
    let t = unwrap_clickhouse_type(src_type).to_ascii_lowercase();
    let is_bool = t == "bool" || t == "boolean" || t == "bit" || t == "tinyint(1)";
    let is_bigint = t.contains("bigint")
        || t.contains("int64")
        || t.contains("uint64")
        || t.contains("int128")
        || t.contains("int256")
        || t == "int8"
        || t == "serial8"
        || t == "bigserial";
    let is_int = !is_bool
        && !is_bigint
        && (t.contains("int") || t.contains("serial") || t == "year");
    let is_decimal = t.contains("decimal")
        || t.contains("numeric")
        || t.contains("money")
        || t.contains("fixed");
    let is_float = t.contains("float")
        || t.contains("double")
        || t.contains("real");
    let is_datetime = t.contains("timestamp") || t.contains("datetime");
    let is_date = !is_datetime && t.starts_with("date");
    let is_time = !is_datetime && t.starts_with("time");
    let is_json = t.contains("json");
    let is_blob = t.contains("blob")
        || t.contains("bytea")
        || t.contains("binary")
        || t.contains("varbinary")
        || t.contains("image");

    match target_db {
        DbType::Mysql | DbType::Mariadb => {
            if is_bool {
                "TINYINT(1)"
            } else if is_bigint {
                "BIGINT"
            } else if is_int {
                "INT"
            } else if is_decimal {
                "DECIMAL(38, 10)"
            } else if is_float {
                "DOUBLE"
            } else if is_datetime {
                "DATETIME(6)"
            } else if is_date {
                "DATE"
            } else if is_time {
                "TIME"
            } else if is_json {
                "JSON"
            } else if is_blob {
                "LONGBLOB"
            } else {
                "LONGTEXT"
            }
        }
        DbType::Postgres => {
            if is_bool {
                "BOOLEAN"
            } else if is_bigint {
                "BIGINT"
            } else if is_int {
                "INTEGER"
            } else if is_decimal {
                "NUMERIC"
            } else if is_float {
                "DOUBLE PRECISION"
            } else if is_datetime {
                "TIMESTAMP"
            } else if is_date {
                "DATE"
            } else if is_time {
                "TIME"
            } else if is_json {
                "JSONB"
            } else if is_blob {
                "BYTEA"
            } else {
                "TEXT"
            }
        }
        DbType::Sqlite => {
            if is_bool || is_bigint || is_int {
                "INTEGER"
            } else if is_float || is_decimal {
                "REAL"
            } else if is_blob {
                "BLOB"
            } else {
                "TEXT"
            }
        }
        DbType::Clickhouse => {
            if is_bool {
                "Nullable(Bool)"
            } else if is_bigint {
                "Nullable(Int64)"
            } else if is_int {
                "Nullable(Int32)"
            } else if is_decimal {
                "Nullable(Decimal(38, 10))"
            } else if is_float {
                "Nullable(Float64)"
            } else if is_datetime {
                "Nullable(DateTime64(6))"
            } else if is_date {
                "Nullable(Date)"
            } else {
                "Nullable(String)"
            }
        }
        DbType::Mssql => {
            if is_bool {
                "BIT"
            } else if is_bigint {
                "BIGINT"
            } else if is_int {
                "INT"
            } else if is_decimal {
                "DECIMAL(38, 10)"
            } else if is_float {
                "FLOAT"
            } else if is_datetime {
                "DATETIME2"
            } else if is_date {
                "DATE"
            } else if is_time {
                "TIME"
            } else if is_blob {
                "VARBINARY(MAX)"
            } else {
                "NVARCHAR(MAX)"
            }
        }
        DbType::Redis | DbType::Mongo => "TEXT",
    }
    .to_string()
}

pub fn build_create_table_ddl(
    target_db: DbType,
    db: Option<&str>,
    schema: Option<&str>,
    table: &str,
    columns: &[ColumnMeta],
) -> Result<String, AppError> {
    if columns.is_empty() {
        return Err(AppError::InvalidInput(
            "Cannot create target table with zero columns".into(),
        ));
    }
    let qualified = format_qualified_table(db, schema, table, target_db)?;
    let mut defs = Vec::with_capacity(columns.len());
    for col in columns {
        let col_q = quote_ident(&col.name, target_db)?;
        let mapped = map_column_type(&col.data_type, target_db);
        let null_suffix = match target_db {
            DbType::Clickhouse => "",
            _ => " NULL",
        };
        defs.push(format!("{col_q} {mapped}{null_suffix}"));
    }
    let cols_sql = defs.join(", ");

    let ddl = match target_db {
        DbType::Mysql | DbType::Mariadb => {
            format!("CREATE TABLE IF NOT EXISTS {qualified} ({cols_sql}) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4")
        }
        DbType::Postgres | DbType::Sqlite => {
            format!("CREATE TABLE IF NOT EXISTS {qualified} ({cols_sql})")
        }
        DbType::Clickhouse => {
            format!("CREATE TABLE IF NOT EXISTS {qualified} ({cols_sql}) ENGINE = MergeTree() ORDER BY tuple()")
        }
        DbType::Mssql => {
            let obj_lit = format!("N'{}'", qualified.replace('\'', "''"));
            format!("IF OBJECT_ID({obj_lit}, N'U') IS NULL CREATE TABLE {qualified} ({cols_sql})")
        }
        DbType::Redis | DbType::Mongo => {
            return Err(AppError::InvalidInput(
                "Direct SQL data transfer is only supported for SQL engines".into(),
            ));
        }
    };
    Ok(ddl)
}

pub fn build_truncate_sql(
    target_db: DbType,
    db: Option<&str>,
    schema: Option<&str>,
    table: &str,
) -> Result<String, AppError> {
    let qualified = format_qualified_table(db, schema, table, target_db)?;
    match target_db {
        DbType::Sqlite => Ok(format!("DELETE FROM {qualified}")),
        DbType::Mysql | DbType::Mariadb | DbType::Postgres | DbType::Clickhouse | DbType::Mssql => {
            Ok(format!("TRUNCATE TABLE {qualified}"))
        }
        DbType::Redis | DbType::Mongo => Err(AppError::InvalidInput(
            "Direct SQL data transfer is only supported for SQL engines".into(),
        )),
    }
}

fn is_safe_numeric_literal(raw: &str) -> bool {
    if raw.is_empty()
        || !raw.is_ascii()
        || raw.bytes().any(|b| b.is_ascii_whitespace())
        || raw.starts_with("--")
        || raw.starts_with("++")
    {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        return false;
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
    {
        return false;
    }
    raw.parse::<i128>().is_ok() || raw.parse::<f64>().is_ok_and(|f| f.is_finite())
}

/// Normalizes empty or duplicate column names returned by custom `SELECT` queries
/// so `CREATE TABLE` and `INSERT` statements remain valid across SQL engines.
pub fn normalize_transfer_columns(columns: &[ColumnMeta]) -> Vec<ColumnMeta> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(columns.len());
    for (idx, col) in columns.iter().enumerate() {
        let base = {
            let trimmed = col.name.trim();
            if trimmed.is_empty() {
                format!("col_{}", idx + 1)
            } else {
                trimmed.to_string()
            }
        };
        let mut candidate = base.clone();
        let mut suffix = 2usize;
        while !seen.insert(candidate.to_ascii_lowercase()) {
            candidate = format!("{base}_{suffix}");
            suffix += 1;
        }
        let mut next = col.clone();
        next.name = candidate;
        out.push(next);
    }
    out
}

fn escape_string_literal(s: &str, target_db: DbType) -> String {
    match target_db {
        DbType::Mysql | DbType::Mariadb | DbType::Clickhouse => {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('\'');
            for ch in s.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '\'' => out.push_str("\\'"),
                    '\0' => out.push_str("\\0"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    _ => out.push(ch),
                }
            }
            out.push('\'');
            out
        }
        DbType::Postgres => {
            let cleaned = s.replace('\0', "");
            if cleaned.contains('\\') || cleaned.contains('\n') || cleaned.contains('\r') {
                let mut out = String::with_capacity(cleaned.len() + 4);
                out.push_str("E'");
                for ch in cleaned.chars() {
                    match ch {
                        '\\' => out.push_str("\\\\"),
                        '\'' => out.push_str("''"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        _ => out.push(ch),
                    }
                }
                out.push('\'');
                out
            } else {
                format!("'{}'", cleaned.replace('\'', "''"))
            }
        }
        DbType::Sqlite => format!("'{}'", s.replace('\0', "").replace('\'', "''")),
        DbType::Mssql => format!("N'{}'", s.replace('\0', "").replace('\'', "''")),
        DbType::Redis | DbType::Mongo => format!("'{}'", s.replace('\'', "''")),
    }
}

fn format_bytes_literal(raw: &str, target_db: DbType) -> String {
    let trimmed = raw
        .trim()
        .strip_prefix("0x")
        .or_else(|| raw.trim().strip_prefix("0X"))
        .or_else(|| raw.trim().strip_prefix("\\x"))
        .unwrap_or_else(|| raw.trim());
    if !trimmed.is_empty() && trimmed.len() % 2 == 0 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let upper = trimmed.to_ascii_uppercase();
        return match target_db {
            DbType::Mysql | DbType::Mariadb | DbType::Sqlite => format!("X'{upper}'"),
            DbType::Postgres => format!("'\\x{trimmed}'::bytea"),
            DbType::Mssql => format!("0x{upper}"),
            DbType::Clickhouse => format!("unhex('{trimmed}')"),
            DbType::Redis | DbType::Mongo => escape_string_literal(raw, target_db),
        };
    }
    escape_string_literal(raw, target_db)
}

/// Formats a `CellValue` into a dialect-safe SQL literal.
pub fn format_cell_literal(cell: &CellValue, target_db: DbType) -> String {
    match cell {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => match target_db {
            DbType::Postgres => if *b { "TRUE" } else { "FALSE" }.into(),
            DbType::Clickhouse => if *b { "true" } else { "false" }.into(),
            _ => if *b { "1" } else { "0" }.into(),
        },
        CellValue::Int(s) | CellValue::Decimal(s) => {
            if is_safe_numeric_literal(s) {
                s.clone()
            } else {
                escape_string_literal(s, target_db)
            }
        }
        CellValue::Float(f) => {
            if f.is_finite() {
                f.to_string()
            } else {
                "NULL".into()
            }
        }
        CellValue::Text(s) | CellValue::Json(s) | CellValue::DateTime(s) => {
            escape_string_literal(s, target_db)
        }
        CellValue::Bytes(s) => format_bytes_literal(s, target_db),
    }
}

pub fn build_batch_insert_sql(
    target_db: DbType,
    db: Option<&str>,
    schema: Option<&str>,
    table: &str,
    columns: &[ColumnMeta],
    rows: &[Vec<CellValue>],
) -> Result<String, AppError> {
    if rows.is_empty() {
        return Err(AppError::InvalidInput("Insert batch cannot be empty".into()));
    }
    let qualified = format_qualified_table(db, schema, table, target_db)?;
    let col_list = columns
        .iter()
        .map(|c| quote_ident(&c.name, target_db))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");

    let mut values_sql = Vec::with_capacity(rows.len());
    for row in rows {
        let mut vals = Vec::with_capacity(columns.len());
        for idx in 0..columns.len() {
            let cell = row.get(idx).unwrap_or(&CellValue::Null);
            vals.push(format_cell_literal(cell, target_db));
        }
        values_sql.push(format!("({})", vals.join(", ")));
    }
    Ok(format!(
        "INSERT INTO {qualified} ({col_list}) VALUES {}",
        values_sql.join(", ")
    ))
}

async fn execute_single_write(
    target: &ActiveConnection,
    db: Option<&str>,
    schema: Option<&str>,
    sql: &str,
    query_id: &str,
) -> Result<(), AppError> {
    let stmts = vec![sql.to_string()];
    match &target.backend {
        DriverBackend::Mysql(pool) => {
            mysql::execute_statements(pool, false, db, &stmts, None, |_| {}).await?;
        }
        DriverBackend::Postgres(handle) => {
            postgres::execute_statements(handle, false, db, schema, &stmts, None, |_| {}).await?;
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::execute_statements(handle, false, &stmts, None).await?;
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::execute_statements(handle, false, db, &stmts, None, query_id).await?;
        }
        DriverBackend::Mssql(handle) => {
            mssql::execute_statements(handle, false, db, &stmts, None, |_| {}).await?;
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => {
            return Err(AppError::InvalidInput(
                "Direct SQL data transfer is only supported for SQL engines".into(),
            ));
        }
    }
    Ok(())
}

async fn read_source_result(
    source: &ActiveConnection,
    req: &DataTransferRequest,
    max_rows: usize,
) -> Result<QueryResultSet, AppError> {
    let sql = if let Some(custom) = req.source_sql.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        if custom.len() > MAX_SOURCE_SQL_LEN {
            return Err(AppError::InvalidInput("Source SQL exceeds 2 MB limit".into()));
        }
        let lex = SqlLexOptions::for_db_type(source.db_type);
        let stmts = split_sql_statements_with_lex(custom, lex);
        if stmts.len() != 1 {
            return Err(AppError::InvalidInput(
                "Source SQL must contain exactly one read-only statement".into(),
            ));
        }
        let stmt = &stmts[0];
        let is_ro = if source.db_type == DbType::Mssql {
            let batches = mssql::split_tsql_batches(std::slice::from_ref(stmt));
            if batches.len() != 1 {
                return Err(AppError::InvalidInput(
                    "Source SQL must contain exactly one read-only batch".into(),
                ));
            }
            mssql::is_read_only_tsql(&batches[0])
        } else {
            is_read_only_statement_with_opts(stmt, lex)
        };
        if !is_ro {
            return Err(AppError::InvalidInput(
                "Source SQL must be a read-only SELECT statement".into(),
            ));
        }
        stmt.clone()
    } else if let Some(tbl) = req
        .source_table
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let qualified = format_qualified_table(
            req.source_database.as_deref(),
            req.source_schema.as_deref(),
            tbl,
            source.db_type,
        )?;
        match source.db_type {
            DbType::Mssql => format!("SELECT TOP ({max_rows}) * FROM {qualified}"),
            _ => format!("SELECT * FROM {qualified} LIMIT {max_rows}"),
        }
    } else {
        return Err(AppError::InvalidInput(
            "Either source_table or source_sql must be specified".into(),
        ));
    };

    let stmts = vec![sql];
    let qid = format!("xfer-src-{}", req.task_id);
    let results = match &source.backend {
        DriverBackend::Mysql(pool) => {
            mysql::execute_statements(
                pool,
                true,
                req.source_database.as_deref(),
                &stmts,
                Some(max_rows),
                |_| {},
            )
            .await?
        }
        DriverBackend::Postgres(handle) => {
            postgres::execute_statements(
                handle,
                true,
                req.source_database.as_deref(),
                req.source_schema.as_deref(),
                &stmts,
                Some(max_rows),
                |_| {},
            )
            .await?
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::execute_statements(handle, true, &stmts, Some(max_rows)).await?
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::execute_statements(
                handle,
                true,
                req.source_database.as_deref(),
                &stmts,
                Some(max_rows),
                &qid,
            )
            .await?
        }
        DriverBackend::Mssql(handle) => {
            mssql::execute_statements(
                handle,
                true,
                req.source_database.as_deref(),
                &stmts,
                Some(max_rows),
                |_| {},
            )
            .await?
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => {
            return Err(AppError::InvalidInput(
                "Direct SQL data transfer is only supported for SQL engines".into(),
            ));
        }
    };
    results
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Driver("Source query returned no result set".into()))
}

pub async fn transfer_data_direct<F>(
    source: &ActiveConnection,
    target: &ActiveConnection,
    req: &DataTransferRequest,
    cancel_flag: &AtomicBool,
    mut progress_cb: F,
) -> Result<DataTransferResult, AppError>
where
    F: FnMut(TransferProgress),
{
    if matches!(source.db_type, DbType::Redis | DbType::Mongo)
        || matches!(target.db_type, DbType::Redis | DbType::Mongo)
    {
        return Err(AppError::InvalidInput(
            "Direct cross-engine data transfer is only supported for SQL engines".into(),
        ));
    }
    if target.read_only {
        return Err(AppError::InvalidInput(
            "Target connection is read-only; data transfer blocked".into(),
        ));
    }
    let target_table = req.target_table.trim();
    if target_table.is_empty() {
        return Err(AppError::InvalidInput(
            "Target table name cannot be empty".into(),
        ));
    }

    let started = Instant::now();
    let max_rows = req
        .max_rows
        .unwrap_or(DEFAULT_MAX_ROWS)
        .clamp(1, HARD_MAX_ROWS);
    let mut batch_size = req
        .batch_size
        .unwrap_or(DEFAULT_BATCH_SIZE)
        .clamp(1, HARD_MAX_BATCH_SIZE);
    if target.db_type == DbType::Mssql {
        batch_size = batch_size.min(MSSQL_MAX_BATCH_ROWS);
    }

    progress_cb(TransferProgress {
        task_id: req.task_id.clone(),
        direction: "transfer".into(),
        processed_rows: 0,
        total_rows: None,
        bytes_processed: 0,
        current_item: Some(target_table.to_string()),
        done: false,
        cancelled: false,
        error: None,
    });

    let rs = read_source_result(source, req, max_rows).await?;
    let normalized_cols = normalize_transfer_columns(&rs.columns);
    let total_rows = rs.rows.len() as u64;
    let source_truncated = rs.truncated;

    if cancel_flag.load(Ordering::Relaxed) {
        progress_cb(TransferProgress {
            task_id: req.task_id.clone(),
            direction: "transfer".into(),
            processed_rows: 0,
            total_rows: Some(total_rows),
            bytes_processed: 0,
            current_item: Some(target_table.to_string()),
            done: true,
            cancelled: true,
            error: None,
        });
        return Ok(DataTransferResult {
            transferred_rows: 0,
            batches: 0,
            table_created: false,
            truncated_target: false,
            source_truncated,
            duration_ms: started.elapsed().as_millis() as u64,
            cancelled: true,
        });
    }

    let mut table_created = false;
    if req.create_table {
        let ddl = build_create_table_ddl(
            target.db_type,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            target_table,
            &normalized_cols,
        )?;
        execute_single_write(
            target,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            &ddl,
            &format!("xfer-ddl-{}", req.task_id),
        )
        .await?;
        table_created = true;
    }

    let mut truncated_target = false;
    if req.truncate_target {
        if cancel_flag.load(Ordering::Relaxed) {
            progress_cb(TransferProgress {
                task_id: req.task_id.clone(),
                direction: "transfer".into(),
                processed_rows: 0,
                total_rows: Some(total_rows),
                bytes_processed: 0,
                current_item: Some(target_table.to_string()),
                done: true,
                cancelled: true,
                error: None,
            });
            return Ok(DataTransferResult {
                transferred_rows: 0,
                batches: 0,
                table_created,
                truncated_target: false,
                source_truncated,
                duration_ms: started.elapsed().as_millis() as u64,
                cancelled: true,
            });
        }
        let trunc_sql = build_truncate_sql(
            target.db_type,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            target_table,
        )?;
        execute_single_write(
            target,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            &trunc_sql,
            &format!("xfer-trunc-{}", req.task_id),
        )
        .await?;
        truncated_target = true;
    }

    let mut transferred = 0u64;
    let mut batches = 0usize;
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    for (batch_idx, chunk) in rs.rows.chunks(batch_size).enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let insert_sql = build_batch_insert_sql(
            target.db_type,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            target_table,
            &normalized_cols,
            chunk,
        )?;
        execute_single_write(
            target,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            &insert_sql,
            &format!("xfer-ins-{}-{batch_idx}", req.task_id),
        )
        .await?;
        transferred += chunk.len() as u64;
        batches += 1;
        if last_emit.elapsed() >= PROGRESS_INTERVAL || transferred == total_rows {
            last_emit = Instant::now();
            progress_cb(TransferProgress {
                task_id: req.task_id.clone(),
                direction: "transfer".into(),
                processed_rows: transferred,
                total_rows: Some(total_rows),
                bytes_processed: 0,
                current_item: Some(target_table.to_string()),
                done: false,
                cancelled: false,
                error: None,
            });
        }
    }

    progress_cb(TransferProgress {
        task_id: req.task_id.clone(),
        direction: "transfer".into(),
        processed_rows: transferred,
        total_rows: Some(total_rows),
        bytes_processed: 0,
        current_item: Some(target_table.to_string()),
        done: true,
        cancelled,
        error: None,
    });

    Ok(DataTransferResult {
        transferred_rows: transferred,
        batches,
        table_created,
        truncated_target,
        source_truncated,
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ConnectionConfig, ConnectionOptions};
    use std::sync::Arc;

    #[test]
    fn map_column_type_handles_all_sql_dialects() {
        assert_eq!(map_column_type("Nullable(Int64)", DbType::Postgres), "BIGINT");
        assert_eq!(map_column_type("tinyint(1)", DbType::Postgres), "BOOLEAN");
        assert_eq!(map_column_type("VARCHAR(255)", DbType::Mssql), "NVARCHAR(MAX)");
        assert_eq!(map_column_type("JSONB", DbType::Mysql), "JSON");
        assert_eq!(map_column_type("BYTEA", DbType::Sqlite), "BLOB");
        assert_eq!(map_column_type("BIGINT", DbType::Clickhouse), "Nullable(Int64)");
    }

    #[test]
    fn format_cell_literal_escapes_safely_per_dialect() {
        assert_eq!(format_cell_literal(&CellValue::Null, DbType::Mysql), "NULL");
        assert_eq!(format_cell_literal(&CellValue::Float(f64::NAN), DbType::Postgres), "NULL");
        assert_eq!(format_cell_literal(&CellValue::Bool(true), DbType::Postgres), "TRUE");
        assert_eq!(format_cell_literal(&CellValue::Bool(true), DbType::Mssql), "1");
        assert_eq!(format_cell_literal(&CellValue::Bool(false), DbType::Clickhouse), "false");
        assert_eq!(
            format_cell_literal(&CellValue::Text("a'b\\c\nd".into()), DbType::Mysql),
            "'a\\'b\\\\c\\nd'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Text("a'b\\c".into()), DbType::Postgres),
            "E'a''b\\\\c'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Text("O'Reilly".into()), DbType::Mssql),
            "N'O''Reilly'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Int("1; DROP TABLE x".into()), DbType::Sqlite),
            "'1; DROP TABLE x'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Int("--1".into()), DbType::Mysql),
            "'--1'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Decimal("1e".into()), DbType::Postgres),
            "'1e'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Decimal(".".into()), DbType::Sqlite),
            "'.'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Decimal("123.45".into()), DbType::Postgres),
            "123.45"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Int("-42".into()), DbType::Mysql),
            "-42"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Bytes("0xdeaf".into()), DbType::Mysql),
            "X'DEAF'"
        );
        assert_eq!(
            format_cell_literal(&CellValue::Bytes("deadbeef".into()), DbType::Postgres),
            "'\\xdeadbeef'::bytea"
        );
    }

    #[test]
    fn build_create_table_ddl_covers_all_five_engines() {
        let cols = vec![
            ColumnMeta {
                name: "id".into(),
                data_type: "INTEGER".into(),
                nullable: false,
                table: "t".into(),
            },
            ColumnMeta {
                name: "name".into(),
                data_type: "TEXT".into(),
                nullable: true,
                table: "t".into(),
            },
        ];
        let mysql_ddl = build_create_table_ddl(DbType::Mysql, Some("app"), None, "t", &cols).unwrap();
        assert!(mysql_ddl.starts_with("CREATE TABLE IF NOT EXISTS `app`.`t`"));

        let pg_ddl = build_create_table_ddl(DbType::Postgres, None, Some("public"), "t", &cols).unwrap();
        assert!(pg_ddl.starts_with("CREATE TABLE IF NOT EXISTS \"public\".\"t\""));

        let ch_ddl = build_create_table_ddl(DbType::Clickhouse, Some("analytics"), None, "t", &cols).unwrap();
        assert!(ch_ddl.contains("ENGINE = MergeTree() ORDER BY tuple()"));

        let mssql_ddl = build_create_table_ddl(DbType::Mssql, Some("sales"), Some("dbo"), "t", &cols).unwrap();
        assert!(mssql_ddl.starts_with("IF OBJECT_ID(N'[sales].[dbo].[t]', N'U') IS NULL CREATE TABLE"));
    }

    #[test]
    fn normalize_transfer_columns_handles_empty_and_duplicates() {
        let cols = vec![
            ColumnMeta { name: "".into(), data_type: "INT".into(), nullable: true, table: "".into() },
            ColumnMeta { name: "id".into(), data_type: "INT".into(), nullable: true, table: "".into() },
            ColumnMeta { name: "ID".into(), data_type: "INT".into(), nullable: true, table: "".into() },
            ColumnMeta { name: "id".into(), data_type: "INT".into(), nullable: true, table: "".into() },
        ];
        let norm = normalize_transfer_columns(&cols);
        let names: Vec<&str> = norm.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["col_1", "id", "ID_2", "id_3"]);
    }

    async fn make_temp_sqlite(read_only: bool) -> (ActiveConnection, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("dbcat-xfer-{}.sqlite", uuid::Uuid::new_v4()));
        let cfg = ConnectionConfig {
            id: uuid::Uuid::new_v4().to_string(),
            db_type: DbType::Sqlite,
            host: path.to_string_lossy().into_owned(),
            port: 0,
            username: String::new(),
            password: None,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only,
            options: ConnectionOptions::default(),
        };
        let (handle, _) = sqlite::open_connection(&cfg).await.unwrap();
        let active = ActiveConnection {
            backend: DriverBackend::Sqlite(handle),
            read_only,
            db_type: DbType::Sqlite,
            config: Arc::new(cfg),
            local_port: None,
            tunnel: None,
        };
        (active, path)
    }

    #[tokio::test]
    async fn sqlite_direct_transfer_end_to_end() {
        let (src, src_path) = make_temp_sqlite(false).await;
        let (dst, dst_path) = make_temp_sqlite(false).await;

        if let DriverBackend::Sqlite(ref h) = src.backend {
            sqlite::execute_statements(
                h,
                false,
                &[
                    "CREATE TABLE src_users (id INTEGER PRIMARY KEY, name TEXT, score REAL)".into(),
                    "INSERT INTO src_users VALUES (1, 'Alice', 9.5), (2, 'Bob''s', NULL), (3, 'Carol', 7.25), (4, 'Dan', 8.0), (5, 'Eve', 6.5)".into(),
                ],
                None,
            )
            .await
            .unwrap();
        }

        let cancel = AtomicBool::new(false);
        let req = DataTransferRequest {
            source_connection_id: "src".into(),
            source_database: Some("main".into()),
            source_schema: None,
            source_table: Some("src_users".into()),
            source_sql: None,
            target_connection_id: "dst".into(),
            target_database: Some("main".into()),
            target_schema: None,
            target_table: "dst_users".into(),
            create_table: true,
            truncate_target: false,
            batch_size: Some(2),
            max_rows: Some(100),
            task_id: "t1".into(),
        };
        let mut events = 0usize;
        let res = transfer_data_direct(&src, &dst, &req, &cancel, |_| events += 1)
            .await
            .unwrap();
        assert_eq!(res.transferred_rows, 5);
        assert_eq!(res.batches, 3);
        assert!(res.table_created);
        assert!(!res.cancelled);
        assert!(events >= 2);

        // Second run with truncate_target + custom read-only SQL
        let req2 = DataTransferRequest {
            source_table: None,
            source_sql: Some("SELECT id, name, score FROM src_users WHERE id <= 2".into()),
            create_table: false,
            truncate_target: true,
            task_id: "t2".into(),
            ..req.clone()
        };
        let res2 = transfer_data_direct(&src, &dst, &req2, &cancel, |_| {}).await.unwrap();
        assert_eq!(res2.transferred_rows, 2);
        assert!(res2.truncated_target);

        if let DriverBackend::Sqlite(ref h) = dst.backend {
            let check = sqlite::execute_statements(
                h,
                true,
                &["SELECT COUNT(*) FROM dst_users".into()],
                None,
            )
            .await
            .unwrap();
            assert_eq!(check[0].rows[0][0], CellValue::Int("2".into()));
        }

        // Reject non-read-only source SQL
        let bad_sql_req = DataTransferRequest {
            source_table: None,
            source_sql: Some("DELETE FROM src_users".into()),
            task_id: "t3".into(),
            ..req.clone()
        };
        assert!(transfer_data_direct(&src, &dst, &bad_sql_req, &cancel, |_| {})
            .await
            .is_err());

        // Reject read-only target
        let mut ro_dst = dst.clone();
        ro_dst.read_only = true;
        assert!(transfer_data_direct(&src, &ro_dst, &req, &cancel, |_| {})
            .await
            .is_err());

        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&dst_path);
    }
}
