use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::*;
use mysql_async::{
    Column, Opts, OptsBuilder, Params, Pool, PoolConstraints, PoolOpts, SslOpts, Value,
};

use crate::driver::ddl;
use crate::driver::sql_split::{
    is_read_only_statement_with_opts, leading_keyword_upper, quote_mysql_ident,
    split_sql_statements, SqlLexOptions,
};
use crate::driver::{
    CellValue, ColumnDesign, ColumnInfo, ColumnMeta, ConnectionConfig, DatabaseObjects,
    ExplainPlanResponse, FilterOp, ForeignKeyDesign, IndexDesign, IndexInfo, PingResult,
    ProcessInfo, QueryResultSet, RoutineInfo, SortDirection, TableDesignDraft, TableFilter,
    TableInfo, TableMaintenanceAction, TablePageResponse, TableSort, TlsMode,
};
use crate::error::AppError;

const MAX_BYTES_PREVIEW: usize = 4096;
const DEFAULT_MAX_ROWS: usize = 1000;
const HARD_MAX_ROWS: usize = 10_000;
const MAX_PAGE_SIZE: u32 = 2000;

pub fn build_opts(
    config: &ConnectionConfig,
    max_conns: usize,
    override_local_port: Option<u16>,
) -> Result<Opts, AppError> {
    let (target_host, target_port) = match override_local_port {
        Some(local_port) => ("127.0.0.1", local_port),
        None => (config.host.trim(), config.port),
    };

    let mut builder = OptsBuilder::default()
        .ip_or_hostname(target_host)
        .tcp_port(target_port)
        .user(Some(config.username.trim()))
        .pass(config.password.clone())
        .pool_opts(
            PoolOpts::default()
                .with_constraints(PoolConstraints::new(0, max_conns.max(1)).expect("valid pool")),
        );

    if let Some(db) = config.database.as_deref().filter(|s| !s.trim().is_empty()) {
        builder = builder.db_name(Some(db.trim()));
    }

    match config.options.tls_mode {
        TlsMode::Disabled => {}
        TlsMode::Preferred | TlsMode::Required => {
            let mut ssl_opts = SslOpts::default()
                .with_danger_accept_invalid_certs(config.options.accept_invalid_certs);
            if override_local_port.is_some() {
                ssl_opts = ssl_opts.with_danger_skip_domain_validation(true);
            }
            if let Some(ca_path) = config
                .options
                .ca_cert_path
                .as_deref()
                .filter(|p| !p.trim().is_empty())
            {
                let trimmed = ca_path.trim();
                let path = std::path::PathBuf::from(trimmed);
                if !path.is_file() {
                    return Err(AppError::InvalidInput(format!(
                        "CA certificate file not found: {trimmed}"
                    )));
                }
                ssl_opts = ssl_opts.with_root_certs(vec![path.into()]);
            }
            builder = builder.ssl_opts(ssl_opts);
        }
    }

    Ok(Opts::from(builder))
}

pub fn create_pool(
    config: &ConnectionConfig,
    max_conns: usize,
    override_local_port: Option<u16>,
) -> Result<Pool, AppError> {
    let opts = build_opts(config, max_conns, override_local_port)?;
    Ok(Pool::new(opts))
}

pub async fn ping_pool(pool: &Pool) -> Result<PingResult, AppError> {
    let started = Instant::now();
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Failed to connect: {e}")))?;
    let version: String = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|e| AppError::Driver(format!("Ping query failed: {e}")))?
        .unwrap_or_else(|| "unknown".into());
    drop(conn);

    Ok(PingResult {
        server_version: version,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let tunnel = crate::driver::tunnel::start_forwarder(config).await?;
    let local_port = tunnel.as_ref().map(|h| h.local_port);
    let pool = match create_pool(config, 1, local_port) {
        Ok(p) => p,
        Err(err) => {
            if let Some(t) = tunnel {
                t.shutdown().await;
            }
            return Err(err);
        }
    };
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let result = match tokio::time::timeout(timeout_dur, ping_pool(&pool)).await {
        Ok(res) => res,
        Err(_) => Err(AppError::Driver(format!(
            "Connection timed out after {}s",
            timeout_dur.as_secs()
        ))),
    };
    let _ = pool.disconnect().await;
    if let Some(t) = tunnel {
        let tunnel_err = t.last_error().await;
        t.shutdown().await;
        if let (Err(err), Some(t_err)) = (&result, tunnel_err) {
            return Err(AppError::Driver(format!("{t_err} (underlying: {err})")));
        }
    }
    result
}

pub async fn list_databases(pool: &Pool) -> Result<Vec<String>, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    let dbs: Vec<String> = conn
        .query("SHOW DATABASES")
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list databases: {e}")))?;
    Ok(dbs)
}

pub(crate) fn is_protected_mysql_db(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "information_schema" | "performance_schema" | "mysql" | "sys"
    )
}

fn validate_mysql_db_name(name: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Database name cannot be empty".into()));
    }
    if trimmed.chars().count() > 64 {
        return Err(AppError::InvalidInput(
            "Database name cannot exceed 64 characters".into(),
        ));
    }
    if trimmed.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(AppError::InvalidInput(
            "Database name contains disallowed control characters".into(),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_mysql_charset_or_collation(val: &str, label: &str) -> Result<String, AppError> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(format!("{label} cannot be empty")));
    }
    if trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AppError::InvalidInput(format!(
            "Invalid {label}: only ASCII letters, digits, and underscores are allowed"
        )));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn build_create_database_sql(
    name: &str,
    charset: Option<&str>,
    collation: Option<&str>,
) -> Result<String, AppError> {
    let db = validate_mysql_db_name(name)?;
    let mut sql = format!("CREATE DATABASE {}", quote_mysql_ident(&db)?);
    if let Some(cs) = charset.map(str::trim).filter(|s| !s.is_empty()) {
        let valid_cs = validate_mysql_charset_or_collation(cs, "character set")?;
        sql.push_str(&format!(" CHARACTER SET {valid_cs}"));
    }
    if let Some(col) = collation.map(str::trim).filter(|s| !s.is_empty()) {
        let valid_col = validate_mysql_charset_or_collation(col, "collation")?;
        sql.push_str(&format!(" COLLATE {valid_col}"));
    }
    Ok(sql)
}

pub(crate) fn build_drop_database_sql(name: &str) -> Result<String, AppError> {
    let db = validate_mysql_db_name(name)?;
    if is_protected_mysql_db(&db) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop system database '{db}'"
        )));
    }
    Ok(format!("DROP DATABASE {}", quote_mysql_ident(&db)?))
}

pub async fn create_database(
    pool: &Pool,
    name: &str,
    charset: Option<&str>,
    collation: Option<&str>,
) -> Result<(), AppError> {
    let sql = build_create_database_sql(name, charset, collation)?;
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    conn.query_drop(sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to create database: {e}")))?;
    Ok(())
}

pub async fn drop_database(pool: &Pool, name: &str) -> Result<(), AppError> {
    let sql = build_drop_database_sql(name)?;
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    conn.query_drop(sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to drop database: {e}")))?;
    Ok(())
}

type RawTableRow = (String, String, Option<String>, Option<u64>, Option<String>);
type RawColumnRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
);

pub async fn list_database_objects(
    pool: &Pool,
    database: &str,
) -> Result<DatabaseObjects, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let table_rows: Vec<RawTableRow> = conn
        .exec(
            "SELECT TABLE_NAME, TABLE_TYPE, ENGINE, TABLE_ROWS, TABLE_COMMENT
             FROM information_schema.TABLES
             WHERE TABLE_SCHEMA = ?
             ORDER BY TABLE_NAME ASC",
            (database,),
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list tables: {e}")))?;

    let mut tables = Vec::new();
    let mut views = Vec::new();
    for (name, table_type, engine, table_rows, comment) in table_rows {
        let info = TableInfo {
            name,
            table_type: table_type.clone(),
            engine,
            table_rows: table_rows.map(|r| r.to_string()),
            comment: comment.filter(|c| !c.is_empty()),
        };
        if table_type.to_ascii_uppercase().contains("VIEW") {
            views.push(info);
        } else {
            tables.push(info);
        }
    }

    let routine_rows: Vec<(String, String)> = conn
        .exec(
            "SELECT ROUTINE_NAME, ROUTINE_TYPE
             FROM information_schema.ROUTINES
             WHERE ROUTINE_SCHEMA = ?
             ORDER BY ROUTINE_TYPE ASC, ROUTINE_NAME ASC",
            (database,),
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list routines: {e}")))?;

    let mut routines: Vec<RoutineInfo> = routine_rows
        .into_iter()
        .map(|(name, routine_type)| RoutineInfo { name, routine_type })
        .collect();

    let trigger_rows: Vec<String> = conn
        .exec(
            "SELECT TRIGGER_NAME
             FROM information_schema.TRIGGERS
             WHERE TRIGGER_SCHEMA = ?
             ORDER BY TRIGGER_NAME ASC",
            (database,),
        )
        .await
        .unwrap_or_default();

    for name in trigger_rows {
        routines.push(RoutineInfo {
            name,
            routine_type: "TRIGGER".into(),
        });
    }

    Ok(DatabaseObjects {
        tables,
        views,
        routines,
    })
}

pub async fn list_table_columns(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let rows: Vec<RawColumnRow> = conn
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE, COLUMN_TYPE, IS_NULLABLE,
                    COLUMN_KEY, COLUMN_DEFAULT, EXTRA, COLUMN_COMMENT
             FROM information_schema.COLUMNS
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
             ORDER BY ORDINAL_POSITION ASC",
            (database, table),
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list columns: {e}")))?;

    Ok(rows
        .into_iter()
        .map(
            |(name, data_type, column_type, is_nullable, column_key, default_value, extra, comment)| {
                ColumnInfo {
                    name,
                    data_type,
                    column_type,
                    nullable: is_nullable.eq_ignore_ascii_case("YES"),
                    column_key,
                    default_value,
                    extra,
                    comment,
                }
            },
        )
        .collect())
}

pub async fn list_table_indexes(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<IndexInfo>, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let rows: Vec<(String, String, i64, String)> = conn
        .exec(
            "SELECT INDEX_NAME, COLUMN_NAME, NON_UNIQUE, INDEX_TYPE
             FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
             ORDER BY INDEX_NAME ASC, SEQ_IN_INDEX ASC",
            (database, table),
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list indexes: {e}")))?;

    let mut grouped: BTreeMap<String, IndexInfo> = BTreeMap::new();
    for (name, column, non_unique, index_type) in rows {
        grouped
            .entry(name.clone())
            .and_modify(|info| info.columns.push(column.clone()))
            .or_insert_with(|| IndexInfo {
                name,
                columns: vec![column],
                non_unique: non_unique != 0,
                index_type,
            });
    }

    Ok(grouped.into_values().collect())
}

pub async fn get_table_ddl(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<String, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database)?,
        quote_mysql_ident(table)?
    );

    let sql = format!("SHOW CREATE TABLE {qualified}");
    let row: Option<mysql_async::Row> = conn
        .query_first(sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to read DDL: {e}")))?;

    if let Some(row) = row {
        // MySQL returns (Table, Create Table) or (View, Create View, charset, collation)
        let ddl: Option<String> = row.get(1);
        if let Some(text) = ddl {
            return Ok(format!("{text};"));
        }
    }

    Err(AppError::NotFound(format!(
        "DDL not found for {database}.{table}"
    )))
}

fn ensure_create_or_replace_view(ddl: &str) -> String {
    let trimmed = ddl.trim().trim_end_matches(';');
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("CREATE ") && !upper.starts_with("CREATE OR REPLACE ") {
        format!("CREATE OR REPLACE {};", &trimmed["CREATE ".len()..])
    } else {
        format!("{trimmed};")
    }
}

pub async fn get_object_definition(
    pool: &Pool,
    database: &str,
    object_type: &str,
    name: &str,
) -> Result<String, AppError> {
    let kind = object_type.trim().to_ascii_lowercase();
    if kind == "table" {
        return get_table_ddl(pool, database, name).await;
    }

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let db_q = quote_mysql_ident(database)?;
    let name_q = quote_mysql_ident(name)?;
    let qualified = format!("{db_q}.{name_q}");

    let (sql, col_idx, drop_prefix): (String, usize, Option<String>) = match kind.as_str() {
        "view" => (format!("SHOW CREATE VIEW {qualified}"), 1, None),
        "procedure" => (
            format!("SHOW CREATE PROCEDURE {qualified}"),
            2,
            Some(format!("DROP PROCEDURE IF EXISTS {qualified};\n")),
        ),
        "function" => (
            format!("SHOW CREATE FUNCTION {qualified}"),
            2,
            Some(format!("DROP FUNCTION IF EXISTS {qualified};\n")),
        ),
        "trigger" => (
            format!("SHOW CREATE TRIGGER {qualified}"),
            2,
            Some(format!("DROP TRIGGER IF EXISTS {qualified};\n")),
        ),
        other => {
            return Err(AppError::InvalidInput(format!(
                "Unsupported object type for definition lookup: {other}"
            )));
        }
    };

    let row: Option<mysql_async::Row> = conn
        .query_first(sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to read {kind} definition: {e}")))?;

    let Some(row) = row else {
        return Err(AppError::NotFound(format!(
            "Definition not found for {kind} {database}.{name}"
        )));
    };

    let raw_ddl: Option<String> = row.get(col_idx);
    let Some(text) = raw_ddl.filter(|s| !s.trim().is_empty()) else {
        return Err(AppError::Driver(format!(
            "Definition for {kind} {database}.{name} is unavailable (insufficient privileges or NULL body)"
        )));
    };

    if kind == "view" {
        Ok(ensure_create_or_replace_view(&text))
    } else {
        let body = text.trim().trim_end_matches(';');
        Ok(format!("{}{body};", drop_prefix.unwrap_or_default()))
    }
}

fn escape_like_pattern(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn build_filter_clause(filters: &[TableFilter]) -> Result<(String, Vec<Value>), AppError> {
    if filters.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut parts = Vec::with_capacity(filters.len());
    let mut params = Vec::new();
    for f in filters {
        if f.column.trim().is_empty() {
            continue;
        }
        let col = quote_mysql_ident(f.column.trim())?;
        match f.op {
            FilterOp::IsNull => parts.push(format!("{col} IS NULL")),
            FilterOp::IsNotNull => parts.push(format!("{col} IS NOT NULL")),
            FilterOp::Eq => {
                parts.push(format!("{col} = ?"));
                params.push(Value::Bytes(
                    f.value.as_deref().unwrap_or("").as_bytes().to_vec(),
                ));
            }
            FilterOp::Neq => {
                parts.push(format!("{col} != ?"));
                params.push(Value::Bytes(
                    f.value.as_deref().unwrap_or("").as_bytes().to_vec(),
                ));
            }
            FilterOp::Gt => {
                parts.push(format!("{col} > ?"));
                params.push(Value::Bytes(
                    f.value.as_deref().unwrap_or("").as_bytes().to_vec(),
                ));
            }
            FilterOp::Gte => {
                parts.push(format!("{col} >= ?"));
                params.push(Value::Bytes(
                    f.value.as_deref().unwrap_or("").as_bytes().to_vec(),
                ));
            }
            FilterOp::Lt => {
                parts.push(format!("{col} < ?"));
                params.push(Value::Bytes(
                    f.value.as_deref().unwrap_or("").as_bytes().to_vec(),
                ));
            }
            FilterOp::Lte => {
                parts.push(format!("{col} <= ?"));
                params.push(Value::Bytes(
                    f.value.as_deref().unwrap_or("").as_bytes().to_vec(),
                ));
            }
            FilterOp::Contains => {
                let escaped = escape_like_pattern(f.value.as_deref().unwrap_or(""));
                parts.push(format!("{col} LIKE ? ESCAPE '\\\\'"));
                params.push(Value::Bytes(format!("%{escaped}%").into_bytes()));
            }
            FilterOp::StartsWith => {
                let escaped = escape_like_pattern(f.value.as_deref().unwrap_or(""));
                parts.push(format!("{col} LIKE ? ESCAPE '\\\\'"));
                params.push(Value::Bytes(format!("{escaped}%").into_bytes()));
            }
        }
    }
    if parts.is_empty() {
        Ok((String::new(), Vec::new()))
    } else {
        Ok((format!(" WHERE {}", parts.join(" AND ")), params))
    }
}

pub(crate) fn build_order_clause(sort: Option<&TableSort>) -> Result<String, AppError> {
    if let Some(s) = sort {
        if !s.column.trim().is_empty() {
            let dir = match s.direction {
                SortDirection::Asc => "ASC",
                SortDirection::Desc => "DESC",
            };
            return Ok(format!(
                " ORDER BY {} {dir}",
                quote_mysql_ident(s.column.trim())?
            ));
        }
    }
    Ok(String::new())
}

pub async fn browse_table(
    pool: &Pool,
    database: &str,
    table: &str,
    page: u32,
    page_size: u32,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<TablePageResponse, AppError> {
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, MAX_PAGE_SIZE);
    let offset = (safe_page as u64 - 1) * safe_size as u64;
    let fetch_limit = safe_size as u64 + 1;

    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database)?,
        quote_mysql_ident(table)?
    );

    let (where_sql, where_params) = build_filter_clause(filters)?;
    let order_sql = build_order_clause(sort)?;

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let started = Instant::now();
    let sql = format!(
        "SELECT * FROM {qualified}{where_sql}{order_sql} LIMIT {fetch_limit} OFFSET {offset}"
    );
    let mut result = if where_params.is_empty() {
        run_single_query(&mut conn, &sql, 0, fetch_limit as usize).await?
    } else {
        run_single_exec(&mut conn, &sql, where_params.clone(), 0, fetch_limit as usize).await?
    };
    let has_more = result.rows.len() > safe_size as usize;
    if has_more {
        result.rows.truncate(safe_size as usize);
        result.truncated = false;
    }
    result.duration_ms = started.elapsed().as_millis() as u64;

    // Best-effort exact count matching active filters.
    let count_sql = format!("SELECT COUNT(*) FROM {qualified}{where_sql}");
    let total_rows: Option<String> = if where_params.is_empty() {
        conn.query_first::<u64, _>(count_sql)
            .await
            .ok()
            .flatten()
            .map(|n| n.to_string())
    } else {
        conn.exec_first::<u64, _, _>(count_sql, Params::Positional(where_params))
            .await
            .ok()
            .flatten()
            .map(|n| n.to_string())
    };

    let primary_key_columns: Vec<String> = conn
        .exec(
            "SELECT COLUMN_NAME
             FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND INDEX_NAME = 'PRIMARY'
             ORDER BY SEQ_IN_INDEX ASC",
            (database, table),
        )
        .await
        .unwrap_or_default();

    Ok(TablePageResponse {
        database: database.to_string(),
        schema: None,
        table: table.to_string(),
        page: safe_page,
        page_size: safe_size,
        has_more,
        total_rows,
        primary_key_columns,
        result,
    })
}

type RawFkRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

pub async fn get_table_design(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<TableDesignDraft, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let meta: Option<(Option<String>, Option<String>, Option<String>)> = conn
        .exec_first(
            "SELECT ENGINE, TABLE_COLLATION, TABLE_COMMENT
             FROM information_schema.TABLES
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            (database, table),
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to read table metadata: {e}")))?;

    let (engine, collation, comment) = meta
        .ok_or_else(|| AppError::NotFound(format!("Table not found: {database}.{table}")))?;
    let engine = engine.unwrap_or_else(|| "InnoDB".into());
    let collation = collation.unwrap_or_else(|| "utf8mb4_unicode_ci".into());
    let charset = collation
        .split('_')
        .next()
        .unwrap_or("utf8mb4")
        .to_string();
    let comment = comment.unwrap_or_default();

    let raw_cols = list_table_columns(pool, database, table).await?;
    let columns = raw_cols
        .into_iter()
        .map(|c| ColumnDesign {
            original_name: Some(c.name.clone()),
            name: c.name,
            column_type: c.column_type,
            nullable: c.nullable,
            primary_key: c.column_key == "PRI",
            auto_increment: c.extra.to_ascii_lowercase().contains("auto_increment"),
            default_value: c.default_value,
            comment: c.comment,
        })
        .collect();

    let raw_idxs = list_table_indexes(pool, database, table).await?;
    let indexes = raw_idxs
        .into_iter()
        .filter(|i| i.name != "PRIMARY")
        .map(|i| IndexDesign {
            original_name: Some(i.name.clone()),
            name: i.name,
            columns: i.columns,
            unique: !i.non_unique,
            index_type: i.index_type,
        })
        .collect();

    let fk_rows: Vec<RawFkRow> = conn
        .exec(
            "SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_NAME,
                    k.REFERENCED_COLUMN_NAME, r.DELETE_RULE, r.UPDATE_RULE
             FROM information_schema.KEY_COLUMN_USAGE k
             JOIN information_schema.REFERENTIAL_CONSTRAINTS r
               ON r.CONSTRAINT_SCHEMA = k.TABLE_SCHEMA
              AND r.TABLE_NAME = k.TABLE_NAME
              AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME
             WHERE k.TABLE_SCHEMA = ? AND k.TABLE_NAME = ?
               AND k.REFERENCED_TABLE_NAME IS NOT NULL
             ORDER BY k.CONSTRAINT_NAME ASC, k.ORDINAL_POSITION ASC",
            (database, table),
        )
        .await
        .unwrap_or_default();

    let mut fk_map: BTreeMap<String, ForeignKeyDesign> = BTreeMap::new();
    for (name, col, ref_table, ref_col, delete_rule, update_rule) in fk_rows {
        fk_map
            .entry(name.clone())
            .and_modify(|fk| {
                fk.columns.push(col.clone());
                fk.ref_columns.push(ref_col.clone());
            })
            .or_insert_with(|| ForeignKeyDesign {
                original_name: Some(name.clone()),
                name,
                columns: vec![col],
                ref_table,
                ref_columns: vec![ref_col],
                on_delete: delete_rule.unwrap_or_else(|| "RESTRICT".into()),
                on_update: update_rule.unwrap_or_else(|| "RESTRICT".into()),
            });
    }

    Ok(TableDesignDraft {
        name: table.to_string(),
        engine,
        charset,
        collation,
        comment,
        columns,
        indexes,
        foreign_keys: fk_map.into_values().collect(),
    })
}

pub async fn apply_table_design(
    pool: &Pool,
    read_only: bool,
    database: &str,
    original: Option<&TableDesignDraft>,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if read_only {
        return Err(AppError::Driver(
            "Blocked by Read-Only mode: cannot modify table schema".into(),
        ));
    }

    let statements = match original {
        Some(orig) => ddl::generate_alter_table_sql(database, orig, draft)?,
        None => vec![ddl::generate_create_table_sql(database, draft)?],
    };

    if statements.is_empty() {
        return Ok(statements);
    }

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    for stmt in &statements {
        conn.query_drop(stmt)
            .await
            .map_err(|e| AppError::Driver(format!("DDL failed: {e}")))?;
    }

    Ok(statements)
}

pub async fn table_maintenance(
    pool: &Pool,
    read_only: bool,
    database: &str,
    table: &str,
    action: &TableMaintenanceAction,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::Driver(
            "Blocked by Read-Only mode: cannot run maintenance DDL".into(),
        ));
    }

    let qdb = quote_mysql_ident(database)?;
    let qtbl = quote_mysql_ident(table)?;
    let qualified = format!("{qdb}.{qtbl}");

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    match action {
        TableMaintenanceAction::Truncate => {
            let sql = format!("TRUNCATE TABLE {qualified};");
            conn.query_drop(&sql)
                .await
                .map_err(|e| AppError::Driver(format!("Truncate failed: {e}")))?;
            Ok(sql)
        }
        TableMaintenanceAction::DropTable => {
            let sql = format!("DROP TABLE {qualified};");
            conn.query_drop(&sql)
                .await
                .map_err(|e| AppError::Driver(format!("Drop table failed: {e}")))?;
            Ok(sql)
        }
        TableMaintenanceAction::DropView => {
            let sql = format!("DROP VIEW {qualified};");
            conn.query_drop(&sql)
                .await
                .map_err(|e| AppError::Driver(format!("Drop view failed: {e}")))?;
            Ok(sql)
        }
        TableMaintenanceAction::Rename { new_name } => {
            let target = format!("{qdb}.{}", quote_mysql_ident(new_name.trim())?);
            let sql = format!("RENAME TABLE {qualified} TO {target};");
            conn.query_drop(&sql)
                .await
                .map_err(|e| AppError::Driver(format!("Rename failed: {e}")))?;
            Ok(sql)
        }
        TableMaintenanceAction::Duplicate {
            new_name,
            with_data,
        } => {
            let target = format!("{qdb}.{}", quote_mysql_ident(new_name.trim())?);
            let create_sql = format!("CREATE TABLE {target} LIKE {qualified};");
            conn.query_drop(&create_sql)
                .await
                .map_err(|e| AppError::Driver(format!("Duplicate structure failed: {e}")))?;
            if *with_data {
                let copy_sql = format!("INSERT INTO {target} SELECT * FROM {qualified};");
                conn.query_drop(&copy_sql)
                    .await
                    .map_err(|e| AppError::Driver(format!("Duplicate data failed: {e}")))?;
                Ok(format!("{create_sql}\n{copy_sql}"))
            } else {
                Ok(create_sql)
            }
        }
    }
}

pub async fn execute_statements<F>(
    pool: &Pool,
    read_only: bool,
    database: Option<&str>,
    statements: &[String],
    max_rows: Option<usize>,
    on_thread_id: F,
) -> Result<Vec<QueryResultSet>, AppError>
where
    F: FnOnce(u32),
{
    if statements.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }

    if read_only {
        let lex = SqlLexOptions::for_db_type(crate::driver::DbType::Mysql);
        for stmt in statements {
            if !is_read_only_statement_with_opts(stmt, lex) {
                return Err(AppError::Driver(
                    "Blocked by Read-Only mode: only SELECT/SHOW/DESCRIBE/EXPLAIN statements are allowed".into(),
                ));
            }
        }
    }

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    on_thread_id(conn.id());

    let run_res = async {
        if read_only {
            let _ = conn.query_drop("SET SESSION TRANSACTION READ ONLY").await;
        }

        if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
            let use_sql = format!("USE {}", quote_mysql_ident(db)?);
            conn.query_drop(use_sql)
                .await
                .map_err(|e| AppError::Driver(format!("Failed to select database '{db}': {e}")))?;
        }

        let limit = max_rows.unwrap_or(DEFAULT_MAX_ROWS).clamp(1, HARD_MAX_ROWS);
        let mut results = Vec::with_capacity(statements.len());

        for (idx, stmt) in statements.iter().enumerate() {
            let res = run_single_query(&mut conn, stmt, idx, limit).await?;
            results.push(res);
        }

        Ok(results)
    }
    .await;

    // Always restore READ WRITE before returning the pooled connection so shared pools
    // (e.g. users::run_read_query passing read_only=true) are never poisoned with Error 1792.
    if read_only {
        let _ = conn.query_drop("SET SESSION TRANSACTION READ WRITE").await;
    }

    run_res
}

fn cell_as_opt_string(cell: &CellValue) -> Option<String> {
    match cell {
        CellValue::Null => None,
        CellValue::Bool(b) => Some(b.to_string()),
        CellValue::Int(s)
        | CellValue::Decimal(s)
        | CellValue::Text(s)
        | CellValue::Json(s)
        | CellValue::DateTime(s)
        | CellValue::Bytes(s) => Some(s.clone()),
        CellValue::Float(f) => Some(f.to_string()),
    }
}

pub async fn explain_query(
    pool: &Pool,
    read_only: bool,
    database: Option<&str>,
    sql: &str,
) -> Result<ExplainPlanResponse, AppError> {
    let stmts = split_sql_statements(sql);
    if stmts.len() != 1 {
        return Err(AppError::InvalidInput(
            "EXPLAIN requires exactly one SQL statement".into(),
        ));
    }
    let stmt = stmts[0].trim();
    let lex = SqlLexOptions::for_db_type(crate::driver::DbType::Mysql);
    if read_only && !is_read_only_statement_with_opts(stmt, lex) {
        return Err(AppError::InvalidInput(
            "Read-only connection cannot explain non-read statements".into(),
        ));
    }
    let first_word = leading_keyword_upper(stmt).unwrap_or_default();
    if first_word == "EXPLAIN" || first_word == "DESCRIBE" || first_word == "DESC" {
        return Err(AppError::InvalidInput(
            "Remove the leading EXPLAIN keyword before running execution plan".into(),
        ));
    }

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    if read_only {
        let _ = conn.query_drop("SET SESSION TRANSACTION READ ONLY").await;
    }
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        let use_sql = format!("USE {}", quote_mysql_ident(db.trim())?);
        conn.query_drop(use_sql)
            .await
            .map_err(|e| AppError::Driver(format!("Failed to select database '{db}': {e}")))?;
    }

    // MySQL 9+ may default `explain_format` to TREE; request TRADITIONAL explicitly
    // and fall back to bare `EXPLAIN` if a server rejects `FORMAT=TRADITIONAL`.
    let tabular = match run_single_query(
        &mut conn,
        &format!("EXPLAIN FORMAT=TRADITIONAL {stmt}"),
        0,
        200,
    )
    .await
    {
        Ok(res) => res,
        Err(_) => run_single_query(&mut conn, &format!("EXPLAIN {stmt}"), 0, 200).await?,
    };

    let json_plan: Option<String> = match conn
        .query_first::<mysql_async::Row, _>(format!("EXPLAIN FORMAT=JSON {stmt}"))
        .await
    {
        Ok(Some(row)) => row.get::<Option<String>, _>(0).flatten().or_else(|| {
            row.get::<Option<Vec<u8>>, _>(0)
                .flatten()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
        }),
        _ => None,
    };

    let col_idx = |name: &str| {
        tabular
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    };
    let table_i = col_idx("table");
    let type_i = col_idx("type");
    let extra_i = col_idx("Extra");

    let mut warnings = Vec::new();
    for row in &tabular.rows {
        let tbl = table_i
            .and_then(|i| row.get(i))
            .and_then(cell_as_opt_string)
            .unwrap_or_else(|| "?".into());
        if let Some(t) = type_i
            .and_then(|i| row.get(i))
            .and_then(cell_as_opt_string)
        {
            if t.eq_ignore_ascii_case("ALL") {
                warnings.push(format!("Full table scan (type=ALL) on `{tbl}`"));
            }
        }
        if let Some(extra) = extra_i
            .and_then(|i| row.get(i))
            .and_then(cell_as_opt_string)
        {
            if extra.contains("Using filesort") {
                warnings.push(format!("Using filesort on `{tbl}`"));
            }
            if extra.contains("Using temporary") {
                warnings.push(format!("Using temporary table on `{tbl}`"));
            }
        }
    }

    if read_only {
        let _ = conn.query_drop("SET SESSION TRANSACTION READ WRITE").await;
    }

    Ok(ExplainPlanResponse {
        tabular,
        json_plan,
        warnings,
    })
}

pub async fn list_processlist(pool: &Pool) -> Result<Vec<ProcessInfo>, AppError> {
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let result = run_single_query(&mut conn, "SHOW FULL PROCESSLIST", 0, 1000).await?;
    let col_idx = |name: &str| {
        result
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    };
    let id_i = col_idx("Id").unwrap_or(0);
    let user_i = col_idx("User").unwrap_or(1);
    let host_i = col_idx("Host").unwrap_or(2);
    let db_i = col_idx("db").unwrap_or(3);
    let cmd_i = col_idx("Command").unwrap_or(4);
    let time_i = col_idx("Time").unwrap_or(5);
    let state_i = col_idx("State").unwrap_or(6);
    let info_i = col_idx("Info").unwrap_or(7);

    let mut list = Vec::with_capacity(result.rows.len());
    for row in &result.rows {
        let id = row
            .get(id_i)
            .and_then(cell_as_opt_string)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let time = row
            .get(time_i)
            .and_then(cell_as_opt_string)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        list.push(ProcessInfo {
            id,
            user: row
                .get(user_i)
                .and_then(cell_as_opt_string)
                .unwrap_or_default(),
            host: row
                .get(host_i)
                .and_then(cell_as_opt_string)
                .unwrap_or_default(),
            db: row.get(db_i).and_then(cell_as_opt_string),
            command: row
                .get(cmd_i)
                .and_then(cell_as_opt_string)
                .unwrap_or_default(),
            time,
            state: row.get(state_i).and_then(cell_as_opt_string),
            info: row.get(info_i).and_then(cell_as_opt_string),
        });
    }

    Ok(list)
}

pub async fn kill_session(
    pool: &Pool,
    read_only: bool,
    process_id: u64,
    query_only: bool,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot kill sessions on a read-only connection".into(),
        ));
    }
    if process_id == 0 {
        return Err(AppError::InvalidInput("Invalid process ID".into()));
    }
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    let sql = if query_only {
        format!("KILL QUERY {process_id}")
    } else {
        format!("KILL CONNECTION {process_id}")
    };
    conn.query_drop(sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to kill session {process_id}: {e}")))?;
    Ok(())
}

async fn collect_query_result<P: mysql_async::prelude::Protocol>(
    mut query_result: mysql_async::QueryResult<'_, '_, P>,
    statement_index: usize,
    max_rows: usize,
    started: Instant,
) -> Result<QueryResultSet, AppError> {
    let columns_meta: Vec<ColumnMeta> = query_result
        .columns_ref()
        .iter()
        .map(|col| ColumnMeta {
            name: col.name_str().into_owned(),
            data_type: format_column_type(col),
            nullable: !col.flags().contains(ColumnFlags::NOT_NULL_FLAG),
            table: col.table_str().into_owned(),
        })
        .collect();

    let column_specs: Vec<Column> = query_result.columns_ref().to_vec();
    let mut rows = Vec::new();
    let mut truncated = false;

    if !columns_meta.is_empty() {
        while let Some(row) = query_result
            .next()
            .await
            .map_err(|e| AppError::Driver(format!("Failed reading row: {e}")))?
        {
            if rows.len() >= max_rows {
                truncated = true;
                break;
            }
            let raw_values = row.unwrap();
            let mut cells = Vec::with_capacity(column_specs.len());
            for (idx, val) in raw_values.into_iter().enumerate() {
                let col = &column_specs[idx];
                cells.push(value_to_cell(val, col));
            }
            rows.push(cells);
        }
    }

    let affected_rows = query_result.affected_rows();
    let last_insert_id = query_result.last_insert_id().map(|id| id.to_string());
    let _ = query_result.drop_result().await;

    Ok(QueryResultSet {
        statement_index,
        columns: columns_meta,
        rows,
        affected_rows,
        last_insert_id: last_insert_id.filter(|v| v != "0"),
        duration_ms: started.elapsed().as_millis() as u64,
        truncated,
    })
}

async fn run_single_query(
    conn: &mut mysql_async::Conn,
    sql: &str,
    statement_index: usize,
    max_rows: usize,
) -> Result<QueryResultSet, AppError> {
    let started = Instant::now();
    let query_result = conn
        .query_iter(sql)
        .await
        .map_err(|e| AppError::Driver(format!("Query failed: {e}")))?;
    collect_query_result(query_result, statement_index, max_rows, started).await
}

async fn run_single_exec(
    conn: &mut mysql_async::Conn,
    sql: &str,
    params: Vec<Value>,
    statement_index: usize,
    max_rows: usize,
) -> Result<QueryResultSet, AppError> {
    let started = Instant::now();
    let query_result = conn
        .exec_iter(sql, Params::Positional(params))
        .await
        .map_err(|e| AppError::Driver(format!("Query failed: {e}")))?;
    collect_query_result(query_result, statement_index, max_rows, started).await
}

fn format_column_type(col: &Column) -> String {
    let is_binary_charset =
        col.character_set() == 63 && col.flags().contains(ColumnFlags::BINARY_FLAG);
    let base = match col.column_type() {
        ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL => "DECIMAL",
        ColumnType::MYSQL_TYPE_TINY => "TINYINT",
        ColumnType::MYSQL_TYPE_SHORT => "SMALLINT",
        ColumnType::MYSQL_TYPE_LONG => "INT",
        ColumnType::MYSQL_TYPE_FLOAT => "FLOAT",
        ColumnType::MYSQL_TYPE_DOUBLE => "DOUBLE",
        ColumnType::MYSQL_TYPE_NULL => "NULL",
        ColumnType::MYSQL_TYPE_TIMESTAMP | ColumnType::MYSQL_TYPE_TIMESTAMP2 => "TIMESTAMP",
        ColumnType::MYSQL_TYPE_LONGLONG => "BIGINT",
        ColumnType::MYSQL_TYPE_INT24 => "MEDIUMINT",
        ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => "DATE",
        ColumnType::MYSQL_TYPE_TIME | ColumnType::MYSQL_TYPE_TIME2 => "TIME",
        ColumnType::MYSQL_TYPE_DATETIME | ColumnType::MYSQL_TYPE_DATETIME2 => "DATETIME",
        ColumnType::MYSQL_TYPE_YEAR => "YEAR",
        ColumnType::MYSQL_TYPE_VARCHAR | ColumnType::MYSQL_TYPE_VAR_STRING => {
            if is_binary_charset {
                "VARBINARY"
            } else {
                "VARCHAR"
            }
        }
        ColumnType::MYSQL_TYPE_BIT => "BIT",
        ColumnType::MYSQL_TYPE_JSON => "JSON",
        ColumnType::MYSQL_TYPE_ENUM => "ENUM",
        ColumnType::MYSQL_TYPE_SET => "SET",
        ColumnType::MYSQL_TYPE_TINY_BLOB => "TINYBLOB",
        ColumnType::MYSQL_TYPE_MEDIUM_BLOB => "MEDIUMBLOB",
        ColumnType::MYSQL_TYPE_LONG_BLOB => "LONGBLOB",
        ColumnType::MYSQL_TYPE_BLOB => "BLOB",
        ColumnType::MYSQL_TYPE_STRING => {
            if is_binary_charset {
                "BINARY"
            } else {
                "CHAR"
            }
        }
        ColumnType::MYSQL_TYPE_GEOMETRY => "GEOMETRY",
        _ => "UNKNOWN",
    };

    if col.flags().contains(ColumnFlags::UNSIGNED_FLAG)
        && matches!(
            col.column_type(),
            ColumnType::MYSQL_TYPE_TINY
                | ColumnType::MYSQL_TYPE_SHORT
                | ColumnType::MYSQL_TYPE_INT24
                | ColumnType::MYSQL_TYPE_LONG
                | ColumnType::MYSQL_TYPE_LONGLONG
        )
    {
        format!("{base} UNSIGNED")
    } else {
        base.to_string()
    }
}

pub fn value_to_cell(val: Value, col: &Column) -> CellValue {
    match val {
        Value::NULL => CellValue::Null,
        Value::Int(i) => CellValue::Int(i.to_string()),
        Value::UInt(u) => CellValue::Int(u.to_string()),
        Value::Float(f) => CellValue::Float(f as f64),
        Value::Double(d) => CellValue::Float(d),
        Value::Date(y, m, d, h, min, s, us) => {
            if matches!(
                col.column_type(),
                ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE
            ) {
                CellValue::DateTime(format!("{y:04}-{m:02}-{d:02}"))
            } else if us > 0 {
                CellValue::DateTime(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}.{us:06}"))
            } else {
                CellValue::DateTime(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"))
            }
        }
        Value::Time(is_neg, days, h, min, s, us) => {
            let sign = if is_neg { "-" } else { "" };
            let total_hours = days as u64 * 24 + h as u64;
            if us > 0 {
                CellValue::DateTime(format!("{sign}{total_hours:02}:{min:02}:{s:02}.{us:06}"))
            } else {
                CellValue::DateTime(format!("{sign}{total_hours:02}:{min:02}:{s:02}"))
            }
        }
        Value::Bytes(bytes) => {
            let col_type = col.column_type();
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL
            ) {
                return CellValue::Decimal(String::from_utf8_lossy(&bytes).into_owned());
            }
            if col_type == ColumnType::MYSQL_TYPE_JSON {
                return CellValue::Json(String::from_utf8_lossy(&bytes).into_owned());
            }
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE
            ) {
                let s = String::from_utf8_lossy(&bytes);
                return match s.parse::<f64>() {
                    Ok(n) if n.is_finite() => CellValue::Float(n),
                    _ => CellValue::Text(s.into_owned()),
                };
            }
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_LONGLONG
                    | ColumnType::MYSQL_TYPE_LONG
                    | ColumnType::MYSQL_TYPE_INT24
                    | ColumnType::MYSQL_TYPE_SHORT
                    | ColumnType::MYSQL_TYPE_TINY
            ) {
                return CellValue::Int(String::from_utf8_lossy(&bytes).into_owned());
            }
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE
                    | ColumnType::MYSQL_TYPE_DATETIME
                    | ColumnType::MYSQL_TYPE_DATETIME2
                    | ColumnType::MYSQL_TYPE_TIMESTAMP
                    | ColumnType::MYSQL_TYPE_TIMESTAMP2
                    | ColumnType::MYSQL_TYPE_TIME
                    | ColumnType::MYSQL_TYPE_TIME2
            ) {
                return CellValue::DateTime(String::from_utf8_lossy(&bytes).into_owned());
            }
            let is_binary = col_type == ColumnType::MYSQL_TYPE_BIT
                || (col.character_set() == 63 && col.flags().contains(ColumnFlags::BINARY_FLAG));
            if is_binary {
                return CellValue::Bytes(format_hex_preview(&bytes));
            }
            CellValue::Text(String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

fn format_hex_preview(bytes: &[u8]) -> String {
    let preview_len = bytes.len().min(MAX_BYTES_PREVIEW);
    let mut out = String::with_capacity(2 + preview_len * 2 + 24);
    out.push_str("0x");
    for b in &bytes[..preview_len] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    if bytes.len() > MAX_BYTES_PREVIEW {
        use std::fmt::Write;
        let _ = write!(&mut out, "... (+{} bytes)", bytes.len() - MAX_BYTES_PREVIEW);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_col(col_type: ColumnType, flags: ColumnFlags, charset: u16) -> Column {
        Column::new(col_type)
            .with_flags(flags)
            .with_character_set(charset)
    }

    #[test]
    fn converts_precision_safe_mysql_values() {
        let int_col = mock_col(ColumnType::MYSQL_TYPE_LONGLONG, ColumnFlags::empty(), 63);
        assert_eq!(
            value_to_cell(Value::Int(9_007_199_254_740_993), &int_col),
            CellValue::Int("9007199254740993".into())
        );
        assert_eq!(
            value_to_cell(Value::Bytes(b"18446744073709551615".to_vec()), &int_col),
            CellValue::Int("18446744073709551615".into())
        );

        let dec_col = mock_col(ColumnType::MYSQL_TYPE_NEWDECIMAL, ColumnFlags::empty(), 63);
        assert_eq!(
            value_to_cell(Value::Bytes(b"12345.678901".to_vec()), &dec_col),
            CellValue::Decimal("12345.678901".into())
        );

        let json_col = mock_col(ColumnType::MYSQL_TYPE_JSON, ColumnFlags::empty(), 45);
        assert_eq!(
            value_to_cell(Value::Bytes(br#"{"a":1}"#.to_vec()), &json_col),
            CellValue::Json(r#"{"a":1}"#.into())
        );

        let date_col = mock_col(ColumnType::MYSQL_TYPE_DATE, ColumnFlags::empty(), 63);
        assert_eq!(
            value_to_cell(Value::Date(2027, 1, 5, 0, 0, 0, 0), &date_col),
            CellValue::DateTime("2027-01-05".into())
        );

        let time_col = mock_col(ColumnType::MYSQL_TYPE_TIME, ColumnFlags::empty(), 63);
        assert_eq!(
            value_to_cell(Value::Time(true, 1, 2, 3, 4, 0), &time_col),
            CellValue::DateTime("-26:03:04".into())
        );

        let blob_col = mock_col(ColumnType::MYSQL_TYPE_BLOB, ColumnFlags::BINARY_FLAG, 63);
        assert_eq!(
            value_to_cell(Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef]), &blob_col),
            CellValue::Bytes("0xdeadbeef".into())
        );

        let double_col = mock_col(ColumnType::MYSQL_TYPE_DOUBLE, ColumnFlags::empty(), 63);
        assert_eq!(
            value_to_cell(Value::Bytes(b"12.75".to_vec()), &double_col),
            CellValue::Float(12.75)
        );
        assert_eq!(
            value_to_cell(Value::Bytes(b"NaN".to_vec()), &double_col),
            CellValue::Text("NaN".into())
        );

        let varbin_col = mock_col(ColumnType::MYSQL_TYPE_VAR_STRING, ColumnFlags::BINARY_FLAG, 63);
        assert_eq!(format_column_type(&varbin_col), "VARBINARY");
        let bin_col = mock_col(ColumnType::MYSQL_TYPE_STRING, ColumnFlags::BINARY_FLAG, 63);
        assert_eq!(format_column_type(&bin_col), "BINARY");

        assert_eq!(escape_like_pattern("100%_a\\b"), "100\\%\\_a\\\\b");

        assert_eq!(value_to_cell(Value::NULL, &int_col), CellValue::Null);
    }

    #[tokio::test]
    #[ignore = "requires DBCAT_TEST_HOST / DBCAT_TEST_PORT / DBCAT_TEST_TYPE / DBCAT_TEST_USER / DBCAT_TEST_PASS"]
    async fn live_e2e_suite() {
        use crate::driver::manager::ConnectionManager;
        use crate::driver::{ConnectionOptions, DbType};
        use uuid::Uuid;

        let host = std::env::var("DBCAT_TEST_HOST").expect("DBCAT_TEST_HOST required");
        let port: u16 = std::env::var("DBCAT_TEST_PORT")
            .expect("DBCAT_TEST_PORT required")
            .parse()
            .expect("valid port");
        let db_type = DbType::from_str_name(
            &std::env::var("DBCAT_TEST_TYPE").unwrap_or_else(|_| "mysql".into()),
        )
        .expect("valid db type");
        let username = std::env::var("DBCAT_TEST_USER").expect("DBCAT_TEST_USER required");
        let password = std::env::var("DBCAT_TEST_PASS").ok();

        let base_cfg = ConnectionConfig {
            id: format!("e2e-{}", Uuid::new_v4().simple()),
            db_type,
            host,
            port,
            username,
            password,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: ConnectionOptions {
                tls_mode: TlsMode::Disabled,
                accept_invalid_certs: false,
                ca_cert_path: None,
                connect_timeout_secs: 15,
                ssh: crate::driver::SshConfig::default(),
                proxy: crate::driver::ProxyConfig::default(),
            },
        };

        // 1. Plain ping
        let ping = ping_config(&base_cfg).await.expect("plain ping failed");
        println!(
            "[E2E {:?}] Plain ping OK: version={}, latency={}ms",
            db_type, ping.server_version, ping.latency_ms
        );

        // 2. TLS Preferred ping probe (must not panic)
        let mut tls_cfg = base_cfg.clone();
        tls_cfg.options.tls_mode = TlsMode::Preferred;
        tls_cfg.options.accept_invalid_certs = true;
        match ping_config(&tls_cfg).await {
            Ok(p) => println!(
                "[E2E {:?}] TLS ping OK: version={}, latency={}ms",
                db_type, p.server_version, p.latency_ms
            ),
            Err(e) => println!("[E2E {:?}] TLS ping returned error (non-fatal): {}", db_type, e),
        }

        // 3. Connect via ConnectionManager
        let manager = ConnectionManager::new();
        let mgr_ping = manager
            .connect(&base_cfg)
            .await
            .expect("manager.connect failed");
        assert!(!mgr_ping.server_version.is_empty());

        let active = manager
            .get_connection(&base_cfg.id)
            .await
            .expect("active connection missing");
        let crate::driver::manager::DriverBackend::Mysql(pool) = active.backend else {
            panic!("expected mysql backend");
        };

        let dbs = list_databases(&pool).await.expect("list_databases failed");
        assert!(!dbs.is_empty(), "expected at least one database");
        println!("[E2E {:?}] Found {} databases", db_type, dbs.len());

        let suffix = &Uuid::new_v4().simple().to_string()[..8];
        let test_db = format!("dbcat_e2e_{suffix}");
        let quoted_db = quote_mysql_ident(&test_db).unwrap();

        // Run main assertions inside async block so DROP DATABASE always runs.
        let body: Result<(), String> = async {
            let mut conn = pool.get_conn().await.map_err(|e| e.to_string())?;
            conn.query_drop(format!(
                "CREATE DATABASE {quoted_db} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
            ))
            .await
            .map_err(|e| format!("create db: {e}"))?;

            conn.query_drop(format!(
                "CREATE TABLE {quoted_db}.`sample_items` (
                    `id` BIGINT PRIMARY KEY,
                    `big_u` BIGINT UNSIGNED NOT NULL,
                    `amount` DECIMAL(20, 6) NOT NULL,
                    `ratio` DOUBLE,
                    `label` VARCHAR(64),
                    `payload` JSON,
                    `d_col` DATE,
                    `dt_col` DATETIME(6),
                    `t_col` TIME,
                    `raw_bin` VARBINARY(16),
                    INDEX `idx_label` (`label`)
                )"
            ))
            .await
            .map_err(|e| format!("create table: {e}"))?;

            conn.query_drop(format!(
                "INSERT INTO {quoted_db}.`sample_items` VALUES
                (9007199254740993, 18446744073709551615, 1234567890.123456, 12.75, '你好 DbCat', '{{\"k\":\"v\",\"n\":42}}', '2027-01-05', '2027-01-05 12:34:56.654321', '-02:03:04', 0xDEADBEEF),
                (9007199254740994, 42, 0.000001, NULL, NULL, NULL, '2027-01-06', '2027-01-06 00:00:00.000000', '12:00:00', 0x0102),
                (9007199254740995, 100, 99.500000, 1.5, 'row-3', '[]', '2027-01-07', '2027-01-07 01:02:03.000000', '00:00:01', 0xAABB),
                (9007199254740996, 200, 10.250000, 2.5, 'row-4', '{{\"ok\":true}}', '2027-01-08', '2027-01-08 04:05:06.000000', '05:06:07', 0xCCDD),
                (9007199254740997, 300, 0.000000, 0.0, 'row-5', 'null', '2027-01-09', '2027-01-09 07:08:09.000000', '09:10:11', 0xEEFF)"
            ))
            .await
            .map_err(|e| format!("insert rows: {e}"))?;

            conn.query_drop(format!(
                "CREATE VIEW {quoted_db}.`v_sample_items` AS SELECT `id`, `label` FROM {quoted_db}.`sample_items`"
            ))
            .await
            .map_err(|e| format!("create view: {e}"))?;
            drop(conn);

            // Metadata: objects, columns, indexes, DDL
            let objects = list_database_objects(&pool, &test_db)
                .await
                .map_err(|e| format!("list_database_objects: {e}"))?;
            if !objects.tables.iter().any(|t| t.name == "sample_items") {
                return Err(format!("missing table sample_items in {:?}", objects.tables));
            }
            if !objects.views.iter().any(|v| v.name == "v_sample_items") {
                return Err(format!("missing view v_sample_items in {:?}", objects.views));
            }

            let cols = list_table_columns(&pool, &test_db, "sample_items")
                .await
                .map_err(|e| format!("list_table_columns: {e}"))?;
            if cols.len() != 10 {
                return Err(format!("expected 10 columns, got {}", cols.len()));
            }
            if cols[0].column_key != "PRI" {
                return Err(format!("expected PRI on id, got {:?}", cols[0]));
            }

            let idxs = list_table_indexes(&pool, &test_db, "sample_items")
                .await
                .map_err(|e| format!("list_table_indexes: {e}"))?;
            if !idxs.iter().any(|i| i.name == "PRIMARY")
                || !idxs.iter().any(|i| i.name == "idx_label")
            {
                return Err(format!("unexpected indexes: {:?}", idxs));
            }

            let table_ddl = get_table_ddl(&pool, &test_db, "sample_items")
                .await
                .map_err(|e| format!("get_table_ddl(table): {e}"))?;
            if !table_ddl.contains("CREATE TABLE") {
                return Err(format!("unexpected table DDL: {table_ddl}"));
            }
            let view_ddl = get_table_ddl(&pool, &test_db, "v_sample_items")
                .await
                .map_err(|e| format!("get_table_ddl(view): {e}"))?;
            if !view_ddl.to_ascii_uppercase().contains("VIEW") {
                return Err(format!("unexpected view DDL: {view_ddl}"));
            }

            // Pagination + precision-safe decoding
            let page1 = browse_table(&pool, &test_db, "sample_items", 1, 2, &[], None)
                .await
                .map_err(|e| format!("browse page 1: {e}"))?;
            if page1.primary_key_columns != vec!["id".to_string()] {
                return Err(format!("unexpected pk cols: {:?}", page1.primary_key_columns));
            }
            if page1.result.rows.len() != 2 || !page1.has_more {
                return Err(format!(
                    "page1 unexpected: len={}, has_more={}",
                    page1.result.rows.len(),
                    page1.has_more
                ));
            }
            if page1.total_rows.as_deref() != Some("5") {
                return Err(format!("expected total_rows=5, got {:?}", page1.total_rows));
            }
            let r0 = &page1.result.rows[0];
            println!("[E2E {:?}] Sample row 0: {:?}", db_type, r0);
            println!(
                "[E2E {:?}] Column types: {:?}",
                db_type,
                page1
                    .result
                    .columns
                    .iter()
                    .map(|c| format!("{}:{}", c.name, c.data_type))
                    .collect::<Vec<_>>()
            );
            if r0[0] != CellValue::Int("9007199254740993".into()) {
                return Err(format!("id precision mismatch: {:?}", r0[0]));
            }
            if r0[1] != CellValue::Int("18446744073709551615".into()) {
                return Err(format!("big_u precision mismatch: {:?}", r0[1]));
            }
            if r0[2] != CellValue::Decimal("1234567890.123456".into()) {
                return Err(format!("amount mismatch: {:?}", r0[2]));
            }
            if r0[3] != CellValue::Float(12.75) {
                return Err(format!("ratio float mismatch: {:?}", r0[3]));
            }
            if page1.result.columns[9].data_type != "VARBINARY" {
                return Err(format!(
                    "expected VARBINARY column type, got {}",
                    page1.result.columns[9].data_type
                ));
            }
            if r0[4] != CellValue::Text("你好 DbCat".into()) {
                return Err(format!("utf8 label mismatch: {:?}", r0[4]));
            }
            if r0[9] != CellValue::Bytes("0xdeadbeef".into()) {
                return Err(format!("binary mismatch: {:?}", r0[9]));
            }
            let r1 = &page1.result.rows[1];
            if r1[4] != CellValue::Null {
                return Err(format!("expected NULL label on row 1, got {:?}", r1[4]));
            }

            let page3 = browse_table(&pool, &test_db, "sample_items", 3, 2, &[], None)
                .await
                .map_err(|e| format!("browse page 3: {e}"))?;
            if page3.result.rows.len() != 1 || page3.has_more {
                return Err(format!(
                    "page3 unexpected: len={}, has_more={}",
                    page3.result.rows.len(),
                    page3.has_more
                ));
            }

            // Multi-statement + truncation
            let multi = execute_statements(
                &pool,
                false,
                Some(&test_db),
                &["SELECT 1 AS a".into(), "SELECT 2 AS b".into()],
                Some(10),
                |_| {},
            )
            .await
            .map_err(|e| format!("multi stmt: {e}"))?;
            if multi.len() != 2 {
                return Err(format!("expected 2 result sets, got {}", multi.len()));
            }

            let trunc = execute_statements(
                &pool,
                false,
                Some(&test_db),
                &["SELECT * FROM sample_items".into()],
                Some(2),
                |_| {},
            )
            .await
            .map_err(|e| format!("trunc stmt: {e}"))?;
            if trunc[0].rows.len() != 2 || !trunc[0].truncated {
                return Err(format!(
                    "expected truncated 2 rows, got len={}, truncated={}",
                    trunc[0].rows.len(),
                    trunc[0].truncated
                ));
            }

            // Read-only guard
            let ro_blocked = execute_statements(
                &pool,
                true,
                Some(&test_db),
                &["DELETE FROM sample_items".into()],
                Some(10),
                |_| {},
            )
            .await;
            if ro_blocked.is_ok() {
                return Err("read_only failed to block DELETE".into());
            }
            let ro_allowed = execute_statements(
                &pool,
                true,
                Some(&test_db),
                &["SELECT COUNT(*) FROM sample_items".into()],
                Some(10),
                |_| {},
            )
            .await
            .map_err(|e| format!("read_only unexpectedly blocked SELECT: {e}"))?;
            if ro_allowed[0].rows.len() != 1 {
                return Err("read_only SELECT returned unexpected row count".into());
            }

            // Query cancellation via KILL QUERY
            let cancel_qid = format!("cancel-{}", Uuid::new_v4().simple());
            let mgr_bg = manager.clone();
            let cfg_bg = std::sync::Arc::new(base_cfg.clone());
            let qid_bg = cancel_qid.clone();
            let pool_bg = pool.clone();
            let (tx, rx) = tokio::sync::oneshot::channel::<u32>();

            let reg_task = tokio::spawn(async move {
                if let Ok(tid) = rx.await {
                    mgr_bg
                        .register_running_query(
                            qid_bg,
                            crate::driver::manager::CancelHandle::Mysql {
                                config: cfg_bg,
                                local_port: None,
                                thread_id: tid,
                            },
                        )
                        .await;
                }
            });

            let sleep_started = Instant::now();
            let query_task = tokio::spawn(async move {
                execute_statements(
                    &pool_bg,
                    false,
                    None,
                    &["SELECT SLEEP(10)".into()],
                    Some(10),
                    move |tid| {
                        let _ = tx.send(tid);
                    },
                )
                .await
            });

            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = reg_task.await;
            let cancelled = manager
                .cancel_query(&cancel_qid)
                .await
                .map_err(|e| format!("cancel_query: {e}"))?;
            if !cancelled {
                return Err("cancel_query returned false".into());
            }
            let query_outcome = query_task.await.map_err(|e| format!("join sleep: {e}"))?;
            let elapsed = sleep_started.elapsed();
            manager.unregister_running_query(&cancel_qid).await;
            println!(
                "[E2E {:?}] KILL QUERY finished in {:?}, outcome={:?}",
                db_type,
                elapsed,
                query_outcome.is_ok()
            );
            if elapsed >= Duration::from_secs(5) {
                return Err(format!("SLEEP(10) was not cancelled promptly: {:?}", elapsed));
            }

            // === Phase 2 E2E: Filter + Sort + Transactional Mutations + Table Designer + Maintenance ===
            use crate::driver::mutate::apply_mutations;
            use crate::driver::{ColumnValueInput, TableMutation};

            let filtered = browse_table(
                &pool,
                &test_db,
                "sample_items",
                1,
                10,
                &[TableFilter {
                    column: "label".into(),
                    op: FilterOp::StartsWith,
                    value: Some("row-".into()),
                }],
                Some(&TableSort {
                    column: "id".into(),
                    direction: SortDirection::Desc,
                }),
            )
            .await
            .map_err(|e| format!("filtered browse: {e}"))?;
            if filtered.result.rows.len() != 3 || filtered.total_rows.as_deref() != Some("3") {
                return Err(format!(
                    "filtered unexpected: rows={}, total={:?}",
                    filtered.result.rows.len(),
                    filtered.total_rows
                ));
            }
            if filtered.result.rows[0][0] != CellValue::Int("9007199254740997".into()) {
                return Err(format!("sort DESC mismatch: {:?}", filtered.result.rows[0][0]));
            }

            let mut_res = apply_mutations(
                &pool,
                false,
                &test_db,
                "sample_items",
                &[
                    TableMutation::Insert {
                        values: vec![
                            ColumnValueInput {
                                column: "id".into(),
                                value: Some("9007199254740999".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "big_u".into(),
                                value: Some("10".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "amount".into(),
                                value: Some("1.230000".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "label".into(),
                                value: Some("inserted".into()),
                                is_null: false,
                            },
                        ],
                    },
                    TableMutation::Update {
                        pk: vec![ColumnValueInput {
                            column: "id".into(),
                            value: Some("9007199254740999".into()),
                            is_null: false,
                        }],
                        changes: vec![ColumnValueInput {
                            column: "label".into(),
                            value: Some("updated".into()),
                            is_null: false,
                        }],
                    },
                    TableMutation::Delete {
                        pk: vec![ColumnValueInput {
                            column: "id".into(),
                            value: Some("9007199254740999".into()),
                            is_null: false,
                        }],
                    },
                ],
            )
            .await
            .map_err(|e| format!("apply_mutations: {e}"))?;
            if mut_res.inserted != 1 || mut_res.updated != 1 || mut_res.deleted != 1 {
                return Err(format!("unexpected mutation counts: {:?}", mut_res));
            }

            // Rollback verification: valid insert followed by duplicate PK must roll back the valid row.
            let rb_err = apply_mutations(
                &pool,
                false,
                &test_db,
                "sample_items",
                &[
                    TableMutation::Insert {
                        values: vec![
                            ColumnValueInput {
                                column: "id".into(),
                                value: Some("9007199254741000".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "big_u".into(),
                                value: Some("1".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "amount".into(),
                                value: Some("0".into()),
                                is_null: false,
                            },
                        ],
                    },
                    TableMutation::Insert {
                        values: vec![
                            ColumnValueInput {
                                column: "id".into(),
                                value: Some("9007199254740993".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "big_u".into(),
                                value: Some("1".into()),
                                is_null: false,
                            },
                            ColumnValueInput {
                                column: "amount".into(),
                                value: Some("0".into()),
                                is_null: false,
                            },
                        ],
                    },
                ],
            )
            .await;
            if rb_err.is_ok() {
                return Err("expected duplicate PK error for rollback check".into());
            }
            let after_rb = browse_table(&pool, &test_db, "sample_items", 1, 10, &[], None)
                .await
                .map_err(|e| format!("browse after rollback: {e}"))?;
            if after_rb.total_rows.as_deref() != Some("5") {
                return Err(format!(
                    "rollback failed! expected 5 rows, got {:?}",
                    after_rb.total_rows
                ));
            }

            // Table Designer: create -> inspect -> alter
            let draft = TableDesignDraft {
                name: "orders".into(),
                engine: "InnoDB".into(),
                charset: "utf8mb4".into(),
                collation: "utf8mb4_unicode_ci".into(),
                comment: "Phase 2 test table".into(),
                columns: vec![
                    ColumnDesign {
                        original_name: None,
                        name: "id".into(),
                        column_type: "BIGINT".into(),
                        nullable: false,
                        primary_key: true,
                        auto_increment: true,
                        default_value: None,
                        comment: String::new(),
                    },
                    ColumnDesign {
                        original_name: None,
                        name: "item_id".into(),
                        column_type: "BIGINT".into(),
                        nullable: false,
                        primary_key: false,
                        auto_increment: false,
                        default_value: None,
                        comment: String::new(),
                    },
                ],
                indexes: vec![IndexDesign {
                    original_name: None,
                    name: "idx_item_id".into(),
                    columns: vec!["item_id".into()],
                    unique: false,
                    index_type: "BTREE".into(),
                }],
                foreign_keys: vec![ForeignKeyDesign {
                    original_name: None,
                    name: "fk_orders_item".into(),
                    columns: vec!["item_id".into()],
                    ref_table: "sample_items".into(),
                    ref_columns: vec!["id".into()],
                    on_delete: "CASCADE".into(),
                    on_update: "RESTRICT".into(),
                }],
            };
            apply_table_design(&pool, false, &test_db, None, &draft)
                .await
                .map_err(|e| format!("create orders: {e}"))?;

            let loaded = get_table_design(&pool, &test_db, "orders")
                .await
                .map_err(|e| format!("get_table_design: {e}"))?;
            if loaded.foreign_keys.len() != 1 || loaded.columns.len() != 2 {
                return Err(format!("unexpected loaded design: {:?}", loaded));
            }

            let mut altered = loaded.clone();
            altered.columns.push(ColumnDesign {
                original_name: None,
                name: "note".into(),
                column_type: "VARCHAR(128)".into(),
                nullable: true,
                primary_key: false,
                auto_increment: false,
                default_value: None,
                comment: "order note".into(),
            });
            apply_table_design(&pool, false, &test_db, Some(&loaded), &altered)
                .await
                .map_err(|e| format!("alter orders: {e}"))?;

            // Maintenance: duplicate, rename, truncate, drop
            table_maintenance(
                &pool,
                false,
                &test_db,
                "sample_items",
                &TableMaintenanceAction::Duplicate {
                    new_name: "sample_copy".into(),
                    with_data: true,
                },
            )
            .await
            .map_err(|e| format!("duplicate: {e}"))?;

            table_maintenance(
                &pool,
                false,
                &test_db,
                "sample_copy",
                &TableMaintenanceAction::Rename {
                    new_name: "sample_renamed".into(),
                },
            )
            .await
            .map_err(|e| format!("rename: {e}"))?;

            table_maintenance(
                &pool,
                false,
                &test_db,
                "sample_renamed",
                &TableMaintenanceAction::Truncate,
            )
            .await
            .map_err(|e| format!("truncate: {e}"))?;

            table_maintenance(
                &pool,
                false,
                &test_db,
                "sample_renamed",
                &TableMaintenanceAction::DropTable,
            )
            .await
            .map_err(|e| format!("drop: {e}"))?;

            // Milestone 3B: streaming export & re-import round-trip (CSV, JSON, XLSX, SQL)
            {
                use crate::driver::transfer::{
                    export_table, import_sql_file, import_table_data, ColumnMapping, ExportFormat,
                    ExportOptions, ImportFormat, ImportMode, ImportTableInput,
                };
                use std::sync::atomic::AtomicBool;
                use std::sync::Arc;
                use uuid::Uuid;

                let tmp_dir =
                    std::env::temp_dir().join(format!("dbcat-e2e-transfer-{}", Uuid::new_v4()));
                std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("tmp_dir: {e}"))?;
                let cancel = Arc::new(AtomicBool::new(false));

                let mut conn = pool.get_conn().await.map_err(|e| format!("conn: {e}"))?;
                conn.query_drop(format!(
                    "CREATE TABLE {quoted_db}.`xfer_src` (
                        `id` BIGINT NOT NULL PRIMARY KEY,
                        `amount` DECIMAL(18,6) NOT NULL,
                        `label` VARCHAR(100) NULL
                    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"
                ))
                .await
                .map_err(|e| format!("create xfer_src: {e}"))?;
                conn.query_drop(format!(
                    "INSERT INTO {quoted_db}.`xfer_src` (`id`, `amount`, `label`) VALUES
                        (9007199254740993, 1234567890.123456, '你好 DbCat'),
                        (9007199254740994, 0.000001, NULL),
                        (42, -99.500000, 'quote''here')"
                ))
                .await
                .map_err(|e| format!("seed xfer_src: {e}"))?;
                drop(conn);

                let base_opts = |format: ExportFormat| ExportOptions {
                    format,
                    csv_delimiter: ",".into(),
                    include_header: true,
                    csv_bom: false,
                    null_string: String::new(),
                    include_ddl: true,
                    include_data: true,
                    drop_table: true,
                    disable_fk_checks: true,
                    batch_size: 2,
                    json_pretty: true,
                };

                for (ext, ef, inf) in [
                    ("csv", ExportFormat::Csv, ImportFormat::Csv),
                    ("json", ExportFormat::Json, ImportFormat::Json),
                    ("xlsx", ExportFormat::Xlsx, ImportFormat::Xlsx),
                ] {
                    let out_path = tmp_dir.join(format!("xfer.{ext}"));
                    let exp = export_table(
                        &pool,
                        false,
                        &test_db,
                        "xfer_src",
                        &[],
                        None,
                        &base_opts(ef),
                        &out_path,
                        &format!("e2e-exp-{ext}"),
                        &cancel,
                        |_| {},
                    )
                    .await
                    .map_err(|e| format!("export {ext}: {e}"))?;
                    if exp.processed_rows != 3 {
                        return Err(format!("export {ext} rows mismatch: {}", exp.processed_rows));
                    }

                    // Preview exported file and map columns by name (matching ImportModal behavior).
                    let preview =
                        crate::driver::transfer::preview_import_file(&out_path, inf, ",", true, None)
                            .map_err(|e| format!("preview {ext}: {e}"))?;
                    let mapped: Vec<ColumnMapping> = preview
                        .columns
                        .iter()
                        .enumerate()
                        .map(|(idx, col_name)| ColumnMapping {
                            source_index: idx,
                            source_name: col_name.clone(),
                            target_column: col_name.clone(),
                        })
                        .collect();

                    let dst_tbl = format!("xfer_dst_{ext}");
                    let mut conn = pool.get_conn().await.map_err(|e| format!("conn: {e}"))?;
                    conn.query_drop(format!(
                        "CREATE TABLE {quoted_db}.`{dst_tbl}` LIKE {quoted_db}.`xfer_src`"
                    ))
                    .await
                    .map_err(|e| format!("create {dst_tbl}: {e}"))?;
                    drop(conn);

                    let imp = import_table_data(
                        &pool,
                        false,
                        &test_db,
                        &dst_tbl,
                        &ImportTableInput {
                            file_path: out_path.to_string_lossy().into_owned(),
                            format: inf,
                            csv_delimiter: ",".into(),
                            has_header: true,
                            sheet_name: None,
                            column_mappings: mapped,
                            mode: ImportMode::Insert,
                            batch_size: 2,
                            empty_as_null: true,
                            truncate_before_import: false,
                            continue_on_error: false,
                        },
                        &format!("e2e-imp-{ext}"),
                        &cancel,
                        |_| {},
                    )
                    .await
                    .map_err(|e| format!("import {ext}: {e}"))?;
                    if imp.inserted_rows != 3 || imp.failed_rows != 0 {
                        return Err(format!("import {ext} mismatch: {:?}", imp));
                    }

                    let page = browse_table(&pool, &test_db, &dst_tbl, 1, 10, &[], None)
                        .await
                        .map_err(|e| format!("verify {ext}: {e}"))?;
                    if page.result.rows.len() != 3 {
                        return Err(format!("verify {ext} count mismatch"));
                    }
                    // Verify BIGINT + DECIMAL + UTF-8 + NULL preservation
                    let r_big = page
                        .result
                        .rows
                        .iter()
                        .find(|r| r[0] == CellValue::Int("9007199254740993".into()))
                        .ok_or_else(|| format!("{ext} lost BIGINT precision!"))?;
                    if r_big[1] != CellValue::Decimal("1234567890.123456".into())
                        || r_big[2] != CellValue::Text("你好 DbCat".into())
                    {
                        return Err(format!("{ext} value mismatch: {:?}", r_big));
                    }
                    let r_null = page
                        .result
                        .rows
                        .iter()
                        .find(|r| r[0] == CellValue::Int("9007199254740994".into()))
                        .ok_or_else(|| format!("{ext} missing null row"))?;
                    if r_null[2] != CellValue::Null {
                        return Err(format!("{ext} lost NULL: {:?}", r_null));
                    }
                    println!("[E2E {db_type:?}] Transfer {ext} round-trip OK");
                }

                // SQL dump export + drop + streaming re-import
                let sql_path = tmp_dir.join("xfer.sql");
                let exp_sql = export_table(
                    &pool,
                    false,
                    &test_db,
                    "xfer_src",
                    &[],
                    None,
                    &base_opts(ExportFormat::Sql),
                    &sql_path,
                    "e2e-exp-sql",
                    &cancel,
                    |_| {},
                )
                .await
                .map_err(|e| format!("export sql: {e}"))?;
                if exp_sql.processed_rows != 3 {
                    return Err(format!("export sql rows mismatch: {}", exp_sql.processed_rows));
                }
                let imp_sql = import_sql_file(
                    &pool,
                    false,
                    Some(&test_db),
                    &sql_path,
                    false,
                    "e2e-imp-sql",
                    &cancel,
                    |_| {},
                )
                .await
                .map_err(|e| format!("import sql: {e}"))?;
                if imp_sql.failed_statements != 0 || imp_sql.executed_statements < 4 {
                    return Err(format!("import sql mismatch: {:?}", imp_sql));
                }
                let page_sql = browse_table(&pool, &test_db, "xfer_src", 1, 10, &[], None)
                    .await
                    .map_err(|e| format!("verify sql: {e}"))?;
                if page_sql.result.rows.len() != 3 {
                    return Err("verify sql count mismatch".into());
                }
                println!("[E2E {db_type:?}] Transfer sql dump round-trip OK");

                // Milestone 3C: EXPLAIN plan & SHOW FULL PROCESSLIST
                let plan = explain_query(
                    &pool,
                    true,
                    Some(&test_db),
                    "SELECT * FROM `xfer_src` ORDER BY `label`",
                )
                .await
                .map_err(|e| format!("explain_query: {e}"))?;
                if plan.tabular.rows.is_empty() {
                    return Err("explain_query returned empty tabular plan".into());
                }
                if plan.json_plan.is_none() {
                    return Err("explain_query returned no json_plan".into());
                }
                println!(
                    "[E2E {db_type:?}] EXPLAIN OK: {} row(s), row0={:?}, warnings={:?}",
                    plan.tabular.rows.len(),
                    plan.tabular.rows.first(),
                    plan.warnings
                );

                let procs = list_processlist(&pool)
                    .await
                    .map_err(|e| format!("list_processlist: {e}"))?;
                if procs.is_empty() {
                    return Err("list_processlist returned empty list".into());
                }
                println!("[E2E {db_type:?}] Processlist OK: {} session(s)", procs.len());

                let _ = std::fs::remove_dir_all(&tmp_dir);
            }

            Ok(())
        }
        .await;

        // Always clean up temp database and pool.
        if let Ok(mut conn) = pool.get_conn().await {
            let _ = conn.query_drop(format!("DROP DATABASE IF EXISTS {quoted_db}")).await;
        }
        manager.disconnect(&base_cfg.id).await;

        body.expect("live E2E suite failed");
        println!("[E2E {:?}] ALL CHECKS PASSED", db_type);
    }

    #[test]
    fn builds_and_validates_mysql_database_ddl() {
        assert_eq!(
            build_create_database_sql("my_app", Some("utf8mb4"), Some("utf8mb4_unicode_ci"))
                .unwrap(),
            "CREATE DATABASE `my_app` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
        );
        assert_eq!(
            build_create_database_sql("db`weird", None, None).unwrap(),
            "CREATE DATABASE `db``weird`"
        );
        assert!(build_create_database_sql("  ", None, None).is_err());
        assert!(build_create_database_sql("bad\nname", None, None).is_err());
        assert!(build_create_database_sql("ok", Some("utf8mb4; DROP TABLE x"), None).is_err());
        assert!(build_create_database_sql("ok", None, Some("ci--comment")).is_err());

        assert_eq!(
            build_drop_database_sql("old_db").unwrap(),
            "DROP DATABASE `old_db`"
        );
        assert!(build_drop_database_sql("mysql").is_err());
        assert!(build_drop_database_sql("INFORMATION_SCHEMA").is_err());
        assert!(build_drop_database_sql("sys").is_err());
    }

    #[test]
    fn rewrites_view_ddl_to_create_or_replace() {
        assert_eq!(
            ensure_create_or_replace_view("CREATE ALGORITHM=UNDEFINED VIEW `db`.`v` AS select 1"),
            "CREATE OR REPLACE ALGORITHM=UNDEFINED VIEW `db`.`v` AS select 1;"
        );
        assert_eq!(
            ensure_create_or_replace_view("CREATE OR REPLACE VIEW `db`.`v` AS select 1;"),
            "CREATE OR REPLACE VIEW `db`.`v` AS select 1;"
        );
    }
}
