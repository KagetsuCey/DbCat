use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rusqlite::types::{Value as SqliteValue, ValueRef};
use rusqlite::{Connection, OpenFlags};

use crate::driver::sql_split::quote_double_ident;
use crate::driver::transfer::ExportVal;
use crate::driver::{
    CellValue, ColumnDesign, ColumnInfo, ColumnMeta, ColumnValueInput, ConnectionConfig,
    DatabaseObjects, ExplainPlanResponse, FilterOp, ForeignKeyDesign, IndexDesign, IndexInfo,
    MutationResult, PingResult, QueryResultSet, RoutineInfo, SortDirection, TableDesignDraft,
    TableFilter, TableInfo, TableMaintenanceAction, TableMutation, TablePageResponse, TableSort,
};
use crate::error::AppError;

const MAX_BYTES_PREVIEW: usize = 4096;
const DEFAULT_MAX_ROWS: usize = 1000;
const HARD_MAX_ROWS: usize = 10_000;
const MAX_PAGE_SIZE: u32 = 2000;

#[derive(Clone)]
pub struct SqliteHandle {
    pub(crate) conn: Arc<Mutex<Connection>>,
    #[allow(dead_code)]
    pub path: String,
    pub read_only: bool,
}

impl SqliteHandle {
    pub(crate) async fn run<F, T>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Connection) -> Result<T, AppError> + Send + 'static,
        T: Send + 'static,
    {
        let conn_arc = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn_arc
                .lock()
                .map_err(|_| AppError::Driver("SQLite connection mutex poisoned".into()))?;
            f(&mut guard)
        })
        .await
        .map_err(|e| AppError::Driver(format!("SQLite task failed: {e}")))?
    }
}

fn validate_sqlite_path(path_str: &str) -> Result<String, AppError> {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "SQLite database file path cannot be empty".into(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(AppError::InvalidInput(
            "SQLite database file path cannot contain NUL bytes".into(),
        ));
    }
    Ok(trimmed.to_string())
}

fn open_raw_connection(path: &str, read_only: bool) -> Result<Connection, AppError> {
    if read_only && path != ":memory:" && !Path::new(path).exists() {
        return Err(AppError::NotFound(format!(
            "SQLite file not found: {path}"
        )));
    }

    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };

    let conn = if path == ":memory:" {
        Connection::open_in_memory()
    } else {
        Connection::open_with_flags(path, flags)
    }
    .map_err(|e| AppError::Driver(format!("Failed to open SQLite database: {e}")))?;

    let _ = conn.busy_timeout(std::time::Duration::from_millis(5000));
    if !read_only {
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
    } else {
        let _ = conn.execute_batch("PRAGMA query_only = ON;");
    }
    Ok(conn)
}

pub async fn open_connection(
    config: &ConnectionConfig,
) -> Result<(SqliteHandle, PingResult), AppError> {
    let path = validate_sqlite_path(&config.host)?;
    let read_only = config.read_only;

    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let conn = open_raw_connection(&path, read_only)?;
        let version: String = conn
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .map_err(|e| AppError::Driver(format!("SQLite ping failed: {e}")))?;
        let ping = PingResult {
            server_version: format!("SQLite {version}"),
            latency_ms: started.elapsed().as_millis() as u64,
        };
        Ok((
            SqliteHandle {
                conn: Arc::new(Mutex::new(conn)),
                path,
                read_only,
            },
            ping,
        ))
    })
    .await
    .map_err(|e| AppError::Driver(format!("SQLite open task failed: {e}")))?
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let (_handle, ping) = open_connection(config).await?;
    Ok(ping)
}

fn format_bytes_preview(bytes: &[u8]) -> String {
    if bytes.len() <= MAX_BYTES_PREVIEW {
        format!("0x{}", hex::encode(bytes))
    } else {
        format!(
            "0x{}… ({} bytes)",
            hex::encode(&bytes[..MAX_BYTES_PREVIEW]),
            bytes.len()
        )
    }
}

pub fn value_ref_to_cell(v: ValueRef<'_>) -> CellValue {
    match v {
        ValueRef::Null => CellValue::Null,
        ValueRef::Integer(i) => CellValue::Int(i.to_string()),
        ValueRef::Real(f) => {
            if f.is_finite() {
                CellValue::Float(f)
            } else {
                CellValue::Text(f.to_string())
            }
        }
        ValueRef::Text(b) => CellValue::Text(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Blob(b) => CellValue::Bytes(format_bytes_preview(b)),
    }
}

pub fn value_ref_to_export_val(v: ValueRef<'_>) -> ExportVal {
    match v {
        ValueRef::Null => ExportVal::Null,
        ValueRef::Integer(i) => ExportVal::Int(i.to_string()),
        ValueRef::Real(f) => ExportVal::Float(f),
        ValueRef::Text(b) => ExportVal::Text(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Blob(b) => ExportVal::Binary(b.to_vec()),
    }
}

fn normalize_db(database: &str) -> Result<String, AppError> {
    let trimmed = database.trim();
    let db = if trimmed.is_empty() { "main" } else { trimmed };
    quote_double_ident(db)
}

pub async fn list_databases(handle: &SqliteHandle) -> Result<Vec<String>, AppError> {
    handle
        .run(|conn| {
            let mut stmt = conn
                .prepare("PRAGMA database_list")
                .map_err(|e| AppError::Driver(format!("Failed to list SQLite databases: {e}")))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(|e| AppError::Driver(format!("Failed to read database_list: {e}")))?;
            let mut out = Vec::new();
            for r in rows {
                let name = r.map_err(|e| AppError::Driver(e.to_string()))?;
                if name != "temp" {
                    out.push(name);
                }
            }
            if out.is_empty() {
                out.push("main".into());
            }
            Ok(out)
        })
        .await
}

pub async fn list_database_objects(
    handle: &SqliteHandle,
    database: &str,
) -> Result<DatabaseObjects, AppError> {
    let db = database.to_string();
    handle
        .run(move |conn| {
            let db_q = normalize_db(&db)?;
            let sql = format!(
                "SELECT name, type FROM {db_q}.sqlite_master \
                 WHERE name NOT LIKE 'sqlite_%' AND type IN ('table', 'view', 'trigger') \
                 ORDER BY name"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| AppError::Driver(format!("Failed to list SQLite objects: {e}")))?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| AppError::Driver(e.to_string()))?;

            let mut tables = Vec::new();
            let mut views = Vec::new();
            let mut routines = Vec::new();
            for row in rows {
                let (name, obj_type) = row.map_err(|e| AppError::Driver(e.to_string()))?;
                match obj_type.as_str() {
                    "table" => tables.push(TableInfo {
                        name,
                        table_type: "BASE TABLE".into(),
                        engine: Some("SQLite".into()),
                        table_rows: None,
                        comment: None,
                    }),
                    "view" => views.push(TableInfo {
                        name,
                        table_type: "VIEW".into(),
                        engine: None,
                        table_rows: None,
                        comment: None,
                    }),
                    "trigger" => routines.push(RoutineInfo {
                        name,
                        routine_type: "TRIGGER".into(),
                    }),
                    _ => {}
                }
            }
            Ok(DatabaseObjects {
                tables,
                views,
                routines,
            })
        })
        .await
}

fn read_table_columns_sync(
    conn: &Connection,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let db_q = normalize_db(database)?;
    let tbl_q = quote_double_ident(table)?;

    let create_sql: Option<String> = conn
        .query_row(
            &format!("SELECT sql FROM {db_q}.sqlite_master WHERE name = ?1 AND type IN ('table','view')"),
            [table],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let has_autoincrement_kw = create_sql
        .as_deref()
        .map(|s| s.to_ascii_uppercase().contains("AUTOINCREMENT"))
        .unwrap_or(false);

    let pragma_sql = format!("PRAGMA {db_q}.table_info({tbl_q})");
    let mut stmt = conn
        .prepare(&pragma_sql)
        .map_err(|e| AppError::Driver(format!("Failed to inspect SQLite columns: {e}")))?;

    struct RawCol {
        name: String,
        col_type: String,
        notnull: i64,
        dflt_value: Option<String>,
        pk: i64,
    }
    let raw_rows = stmt
        .query_map([], |r| {
            Ok(RawCol {
                name: r.get(1)?,
                col_type: r.get(2)?,
                notnull: r.get(3)?,
                dflt_value: r.get(4)?,
                pk: r.get(5)?,
            })
        })
        .map_err(|e| AppError::Driver(e.to_string()))?;

    let mut raw_cols = Vec::new();
    for r in raw_rows {
        raw_cols.push(r.map_err(|e| AppError::Driver(e.to_string()))?);
    }
    let pk_count = raw_cols.iter().filter(|c| c.pk > 0).count();

    let cols = raw_cols
        .into_iter()
        .map(|c| {
            let ct = if c.col_type.trim().is_empty() {
                "ANY".to_string()
            } else {
                c.col_type.trim().to_string()
            };
            let base_type = ct
                .split('(')
                .next()
                .unwrap_or(&ct)
                .trim()
                .to_ascii_uppercase();
            let is_pk = c.pk > 0;
            let is_auto = is_pk
                && pk_count == 1
                && base_type == "INTEGER"
                && has_autoincrement_kw;
            ColumnInfo {
                name: c.name,
                data_type: base_type,
                column_type: ct,
                nullable: c.notnull == 0 && !is_pk,
                column_key: if is_pk { "PRI".into() } else { String::new() },
                default_value: c.dflt_value,
                extra: if is_auto {
                    "auto_increment".into()
                } else {
                    String::new()
                },
                comment: String::new(),
            }
        })
        .collect();
    Ok(cols)
}

fn read_primary_keys_sync(
    conn: &Connection,
    database: &str,
    table: &str,
) -> Result<Vec<String>, AppError> {
    let db_q = normalize_db(database)?;
    let tbl_q = quote_double_ident(table)?;
    let mut stmt = conn
        .prepare(&format!("PRAGMA {db_q}.table_info({tbl_q})"))
        .map_err(|e| AppError::Driver(format!("Failed to inspect primary keys: {e}")))?;
    let mut pks: Vec<(i64, String)> = Vec::new();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(5)?, r.get::<_, String>(1)?)))
        .map_err(|e| AppError::Driver(e.to_string()))?;
    for row in rows {
        let (ord, name) = row.map_err(|e| AppError::Driver(e.to_string()))?;
        if ord > 0 {
            pks.push((ord, name));
        }
    }
    pks.sort_by_key(|(ord, _)| *ord);
    Ok(pks.into_iter().map(|(_, n)| n).collect())
}

pub async fn list_table_columns(
    handle: &SqliteHandle,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let db = database.to_string();
    let tbl = table.to_string();
    handle
        .run(move |conn| read_table_columns_sync(conn, &db, &tbl))
        .await
}

fn read_table_indexes_sync(
    conn: &Connection,
    database: &str,
    table: &str,
) -> Result<Vec<(IndexInfo, String)>, AppError> {
    let db_q = normalize_db(database)?;
    let tbl_q = quote_double_ident(table)?;

    let mut idx_stmt = conn
        .prepare(&format!("PRAGMA {db_q}.index_list({tbl_q})"))
        .map_err(|e| AppError::Driver(format!("Failed to list SQLite indexes: {e}")))?;
    let idx_rows = idx_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3).unwrap_or_else(|_| "c".into()),
            ))
        })
        .map_err(|e| AppError::Driver(e.to_string()))?;

    let mut out = Vec::new();
    for row in idx_rows {
        let (name, unique, origin) = row.map_err(|e| AppError::Driver(e.to_string()))?;
        let idx_q = quote_double_ident(&name)?;
        let mut info_stmt = conn
            .prepare(&format!("PRAGMA {db_q}.index_info({idx_q})"))
            .map_err(|e| AppError::Driver(e.to_string()))?;
        let col_rows = info_stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(2)?)))
            .map_err(|e| AppError::Driver(e.to_string()))?;
        let mut cols: Vec<(i64, String)> = Vec::new();
        for cr in col_rows {
            let (seq, cname) = cr.map_err(|e| AppError::Driver(e.to_string()))?;
            if let Some(c) = cname {
                cols.push((seq, c));
            }
        }
        cols.sort_by_key(|(s, _)| *s);
        out.push((
            IndexInfo {
                name,
                columns: cols.into_iter().map(|(_, c)| c).collect(),
                non_unique: unique == 0,
                index_type: "BTREE".into(),
            },
            origin,
        ));
    }
    Ok(out)
}

pub async fn list_table_indexes(
    handle: &SqliteHandle,
    database: &str,
    table: &str,
) -> Result<Vec<IndexInfo>, AppError> {
    let db = database.to_string();
    let tbl = table.to_string();
    handle
        .run(move |conn| {
            let rows = read_table_indexes_sync(conn, &db, &tbl)?;
            Ok(rows.into_iter().map(|(i, _)| i).collect())
        })
        .await
}

pub(crate) fn read_table_ddl_sync(
    conn: &Connection,
    database: &str,
    table: &str,
) -> Result<String, AppError> {
    let db_q = normalize_db(database)?;
    let main_sql: String = conn
        .query_row(
            &format!("SELECT sql FROM {db_q}.sqlite_master WHERE name = ?1 AND type IN ('table','view')"),
            [table],
            |r| r.get(0),
        )
        .map_err(|e| AppError::NotFound(format!("Object DDL not found for {table}: {e}")))?;

    let mut ddl = format!("{};", main_sql.trim_end_matches(';'));
    let mut idx_stmt = conn
        .prepare(&format!(
            "SELECT sql FROM {db_q}.sqlite_master \
             WHERE tbl_name = ?1 AND type = 'index' AND sql IS NOT NULL \
             ORDER BY name"
        ))
        .map_err(|e| AppError::Driver(e.to_string()))?;
    let idx_rows = idx_stmt
        .query_map([table], |r| r.get::<_, String>(0))
        .map_err(|e| AppError::Driver(e.to_string()))?;
    for r in idx_rows {
        let s = r.map_err(|e| AppError::Driver(e.to_string()))?;
        ddl.push_str(&format!("\n\n{};", s.trim_end_matches(';')));
    }
    Ok(ddl)
}

pub async fn get_table_ddl(
    handle: &SqliteHandle,
    database: &str,
    table: &str,
) -> Result<String, AppError> {
    let db = database.to_string();
    let tbl = table.to_string();
    handle
        .run(move |conn| read_table_ddl_sync(conn, &db, &tbl))
        .await
}

pub async fn get_object_definition(
    handle: &SqliteHandle,
    database: &str,
    object_type: &str,
    name: &str,
) -> Result<String, AppError> {
    let db = database.to_string();
    let kind = object_type.trim().to_ascii_lowercase();
    let obj_name = name.to_string();
    handle
        .run(move |conn| match kind.as_str() {
            "table" => read_table_ddl_sync(conn, &db, &obj_name),
            "view" | "trigger" => {
                let db_q = normalize_db(&db)?;
                let obj_q = quote_double_ident(&obj_name)?;
                let sql: String = conn
                    .query_row(
                        &format!(
                            "SELECT sql FROM {db_q}.sqlite_master WHERE name = ?1 AND type = ?2"
                        ),
                        rusqlite::params![obj_name, kind],
                        |r| r.get(0),
                    )
                    .map_err(|e| {
                        AppError::NotFound(format!("Definition not found for {kind} {obj_name}: {e}"))
                    })?;
                let kw = if kind == "view" { "VIEW" } else { "TRIGGER" };
                let body = sql.trim().trim_end_matches(';');
                Ok(format!("DROP {kw} IF EXISTS {db_q}.{obj_q};\n{body};"))
            }
            "procedure" | "function" => Err(AppError::InvalidInput(
                "SQLite does not support stored procedures or functions".into(),
            )),
            other => Err(AppError::InvalidInput(format!(
                "Unsupported object type for definition lookup: {other}"
            ))),
        })
        .await
}

fn escape_like_value(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub fn build_sqlite_filter_clause(
    filters: &[TableFilter],
) -> Result<(String, Vec<SqliteValue>), AppError> {
    if filters.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut clauses = Vec::with_capacity(filters.len());
    let mut params = Vec::new();
    for f in filters {
        let col = quote_double_ident(&f.column)?;
        match f.op {
            FilterOp::IsNull => clauses.push(format!("{col} IS NULL")),
            FilterOp::IsNotNull => clauses.push(format!("{col} IS NOT NULL")),
            FilterOp::Eq => {
                clauses.push(format!("{col} = ?"));
                params.push(SqliteValue::Text(f.value.clone().unwrap_or_default()));
            }
            FilterOp::Neq => {
                clauses.push(format!("{col} != ?"));
                params.push(SqliteValue::Text(f.value.clone().unwrap_or_default()));
            }
            FilterOp::Gt => {
                clauses.push(format!("{col} > ?"));
                params.push(SqliteValue::Text(f.value.clone().unwrap_or_default()));
            }
            FilterOp::Gte => {
                clauses.push(format!("{col} >= ?"));
                params.push(SqliteValue::Text(f.value.clone().unwrap_or_default()));
            }
            FilterOp::Lt => {
                clauses.push(format!("{col} < ?"));
                params.push(SqliteValue::Text(f.value.clone().unwrap_or_default()));
            }
            FilterOp::Lte => {
                clauses.push(format!("{col} <= ?"));
                params.push(SqliteValue::Text(f.value.clone().unwrap_or_default()));
            }
            FilterOp::Contains => {
                let escaped = escape_like_value(f.value.as_deref().unwrap_or(""));
                clauses.push(format!("{col} LIKE ? ESCAPE '\\'"));
                params.push(SqliteValue::Text(format!("%{escaped}%")));
            }
            FilterOp::StartsWith => {
                let escaped = escape_like_value(f.value.as_deref().unwrap_or(""));
                clauses.push(format!("{col} LIKE ? ESCAPE '\\'"));
                params.push(SqliteValue::Text(format!("{escaped}%")));
            }
        }
    }
    Ok((format!(" WHERE {}", clauses.join(" AND ")), params))
}

pub fn build_sqlite_order_clause(sort: Option<&TableSort>) -> Result<String, AppError> {
    let Some(s) = sort else {
        return Ok(String::new());
    };
    let col = quote_double_ident(&s.column)?;
    let dir = match s.direction {
        SortDirection::Asc => "ASC",
        SortDirection::Desc => "DESC",
    };
    Ok(format!(" ORDER BY {col} {dir}"))
}

pub async fn browse_table(
    handle: &SqliteHandle,
    database: &str,
    table: &str,
    page: u32,
    page_size: u32,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<TablePageResponse, AppError> {
    let db = database.to_string();
    let tbl = table.to_string();
    let filters_owned = filters.to_vec();
    let sort_owned = sort.cloned();

    handle
        .run(move |conn| {
            let safe_page = page.max(1);
            let safe_size = page_size.clamp(1, MAX_PAGE_SIZE);
            let offset = (safe_page as i64 - 1) * safe_size as i64;
            let limit_plus_one = safe_size as i64 + 1;

            let db_q = normalize_db(&db)?;
            let tbl_q = quote_double_ident(&tbl)?;
            let pk_cols = read_primary_keys_sync(conn, &db, &tbl).unwrap_or_default();
            let col_info = read_table_columns_sync(conn, &db, &tbl).unwrap_or_default();
            let col_type_map: BTreeMap<String, String> = col_info
                .into_iter()
                .map(|c| (c.name, c.column_type))
                .collect();

            let (where_sql, mut params) = build_sqlite_filter_clause(&filters_owned)?;
            let order_sql = build_sqlite_order_clause(sort_owned.as_ref())?;

            let count_sql = format!("SELECT COUNT(*) FROM {db_q}.{tbl_q}{where_sql}");
            let total_rows: Option<String> = conn
                .query_row(
                    &count_sql,
                    rusqlite::params_from_iter(params.iter()),
                    |r| r.get::<_, i64>(0),
                )
                .ok()
                .map(|n| n.to_string());

            let started = Instant::now();
            let data_sql =
                format!("SELECT * FROM {db_q}.{tbl_q}{where_sql}{order_sql} LIMIT ? OFFSET ?");
            params.push(SqliteValue::Integer(limit_plus_one));
            params.push(SqliteValue::Integer(offset));

            let mut stmt = conn
                .prepare(&data_sql)
                .map_err(|e| AppError::Driver(format!("Failed to browse SQLite table: {e}")))?;

            let col_count = stmt.column_count();
            let columns: Vec<ColumnMeta> = stmt
                .column_names()
                .map(|n| {
                    let dt = col_type_map
                        .get(n)
                        .cloned()
                        .unwrap_or_else(|| "ANY".into());
                    ColumnMeta {
                        name: n.to_string(),
                        data_type: dt,
                        nullable: true,
                        table: tbl.clone(),
                    }
                })
                .collect();

            let mut rows = Vec::new();
            let mut has_more = false;
            let mut query_rows = stmt
                .query(rusqlite::params_from_iter(params.iter()))
                .map_err(|e| AppError::Driver(format!("Browse query failed: {e}")))?;

            while let Some(r) = query_rows
                .next()
                .map_err(|e| AppError::Driver(format!("Failed to read row: {e}")))?
            {
                if rows.len() >= safe_size as usize {
                    has_more = true;
                    break;
                }
                let mut cells = Vec::with_capacity(col_count);
                for idx in 0..col_count {
                    let v = r
                        .get_ref(idx)
                        .map_err(|e| AppError::Driver(format!("Failed to decode column: {e}")))?;
                    cells.push(value_ref_to_cell(v));
                }
                rows.push(cells);
            }

            Ok(TablePageResponse {
                database: db,
                schema: None,
                table: tbl,
                page: safe_page,
                page_size: safe_size,
                has_more,
                total_rows,
                primary_key_columns: pk_cols,
                result: QueryResultSet {
                    statement_index: 0,
                    columns,
                    rows,
                    affected_rows: 0,
                    last_insert_id: None,
                    duration_ms: started.elapsed().as_millis() as u64,
                    truncated: false,
                },
            })
        })
        .await
}

fn format_sql_literal(v: &ColumnValueInput) -> String {
    if v.is_null {
        "NULL".into()
    } else {
        let s = v.value.as_deref().unwrap_or("");
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn input_to_sqlite_value(v: &ColumnValueInput) -> SqliteValue {
    if v.is_null {
        SqliteValue::Null
    } else {
        SqliteValue::Text(v.value.clone().unwrap_or_default())
    }
}

fn build_where_pk(pk: &[ColumnValueInput]) -> Result<(String, Vec<SqliteValue>), AppError> {
    if pk.is_empty() {
        return Err(AppError::InvalidInput(
            "Primary key values are required for row modification".into(),
        ));
    }
    let mut parts = Vec::with_capacity(pk.len());
    let mut params = Vec::new();
    for item in pk {
        let col = quote_double_ident(&item.column)?;
        if item.is_null {
            parts.push(format!("{col} IS NULL"));
        } else {
            parts.push(format!("{col} = ?"));
            params.push(input_to_sqlite_value(item));
        }
    }
    Ok((parts.join(" AND "), params))
}

pub fn preview_mutations_sql(
    database: &str,
    table: &str,
    mutations: &[TableMutation],
) -> Result<Vec<String>, AppError> {
    let db_q = normalize_db(database)?;
    let tbl_q = quote_double_ident(table)?;
    let mut out = Vec::with_capacity(mutations.len());

    for m in mutations {
        match m {
            TableMutation::Insert { values } => {
                if values.is_empty() {
                    out.push(format!("INSERT INTO {db_q}.{tbl_q} DEFAULT VALUES;"));
                } else {
                    let cols = values
                        .iter()
                        .map(|v| quote_double_ident(&v.column))
                        .collect::<Result<Vec<_>, _>>()?;
                    let vals: Vec<String> = values.iter().map(format_sql_literal).collect();
                    out.push(format!(
                        "INSERT INTO {db_q}.{tbl_q} ({}) VALUES ({});",
                        cols.join(", "),
                        vals.join(", ")
                    ));
                }
            }
            TableMutation::Update { pk, changes } => {
                let sets = changes
                    .iter()
                    .map(|c| {
                        Ok(format!(
                            "{} = {}",
                            quote_double_ident(&c.column)?,
                            format_sql_literal(c)
                        ))
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                let wheres = pk
                    .iter()
                    .map(|p| {
                        let col = quote_double_ident(&p.column)?;
                        if p.is_null {
                            Ok(format!("{col} IS NULL"))
                        } else {
                            Ok(format!("{col} = {}", format_sql_literal(p)))
                        }
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                out.push(format!(
                    "UPDATE {db_q}.{tbl_q} SET {} WHERE {};",
                    sets.join(", "),
                    wheres.join(" AND ")
                ));
            }
            TableMutation::Delete { pk } => {
                let wheres = pk
                    .iter()
                    .map(|p| {
                        let col = quote_double_ident(&p.column)?;
                        if p.is_null {
                            Ok(format!("{col} IS NULL"))
                        } else {
                            Ok(format!("{col} = {}", format_sql_literal(p)))
                        }
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                out.push(format!(
                    "DELETE FROM {db_q}.{tbl_q} WHERE {};",
                    wheres.join(" AND ")
                ));
            }
        }
    }
    Ok(out)
}

pub async fn apply_mutations(
    handle: &SqliteHandle,
    read_only: bool,
    database: &str,
    table: &str,
    mutations: &[TableMutation],
) -> Result<MutationResult, AppError> {
    if read_only || handle.read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; mutations are blocked".into(),
        ));
    }
    if mutations.is_empty() {
        return Ok(MutationResult {
            inserted: 0,
            updated: 0,
            deleted: 0,
            duration_ms: 0,
        });
    }

    let db = database.to_string();
    let tbl = table.to_string();
    let muts = mutations.to_vec();

    handle
        .run(move |conn| {
            let started = Instant::now();
            let db_q = normalize_db(&db)?;
            let tbl_q = quote_double_ident(&tbl)?;

            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| AppError::Driver(format!("Failed to start transaction: {e}")))?;

            let mut inserted = 0usize;
            let mut updated = 0usize;
            let mut deleted = 0usize;

            for m in muts {
                match m {
                    TableMutation::Insert { values } => {
                        if values.is_empty() {
                            tx.execute(&format!("INSERT INTO {db_q}.{tbl_q} DEFAULT VALUES"), [])
                                .map_err(|e| AppError::Driver(format!("Insert failed: {e}")))?;
                        } else {
                            let cols = values
                                .iter()
                                .map(|v| quote_double_ident(&v.column))
                                .collect::<Result<Vec<_>, _>>()?;
                            let placeholders = vec!["?"; values.len()].join(", ");
                            let sql = format!(
                                "INSERT INTO {db_q}.{tbl_q} ({}) VALUES ({placeholders})",
                                cols.join(", ")
                            );
                            let params: Vec<SqliteValue> =
                                values.iter().map(input_to_sqlite_value).collect();
                            tx.execute(&sql, rusqlite::params_from_iter(params.iter()))
                                .map_err(|e| AppError::Driver(format!("Insert failed: {e}")))?;
                        }
                        inserted += 1;
                    }
                    TableMutation::Update { pk, changes } => {
                        if changes.is_empty() {
                            continue;
                        }
                        let mut sets = Vec::with_capacity(changes.len());
                        let mut params = Vec::new();
                        for c in &changes {
                            sets.push(format!("{} = ?", quote_double_ident(&c.column)?));
                            params.push(input_to_sqlite_value(c));
                        }
                        let (where_sql, pk_params) = build_where_pk(&pk)?;
                        params.extend(pk_params);
                        let sql = format!(
                            "UPDATE {db_q}.{tbl_q} SET {} WHERE {where_sql}",
                            sets.join(", ")
                        );
                        tx.execute(&sql, rusqlite::params_from_iter(params.iter()))
                            .map_err(|e| AppError::Driver(format!("Update failed: {e}")))?;
                        updated += 1;
                    }
                    TableMutation::Delete { pk } => {
                        let (where_sql, pk_params) = build_where_pk(&pk)?;
                        let sql = format!("DELETE FROM {db_q}.{tbl_q} WHERE {where_sql}");
                        tx.execute(&sql, rusqlite::params_from_iter(pk_params.iter()))
                            .map_err(|e| AppError::Driver(format!("Delete failed: {e}")))?;
                        deleted += 1;
                    }
                }
            }

            tx.commit()
                .map_err(|e| AppError::Driver(format!("Failed to commit transaction: {e}")))?;

            Ok(MutationResult {
                inserted,
                updated,
                deleted,
                duration_ms: started.elapsed().as_millis() as u64,
            })
        })
        .await
}

pub async fn get_table_design(
    handle: &SqliteHandle,
    database: &str,
    table: &str,
) -> Result<TableDesignDraft, AppError> {
    let db = database.to_string();
    let tbl = table.to_string();
    handle
        .run(move |conn| {
            let db_q = normalize_db(&db)?;
            let tbl_q = quote_double_ident(&tbl)?;
            let col_infos = read_table_columns_sync(conn, &db, &tbl)?;
            let columns: Vec<ColumnDesign> = col_infos
                .into_iter()
                .map(|c| ColumnDesign {
                    original_name: Some(c.name.clone()),
                    name: c.name,
                    column_type: c.column_type,
                    nullable: c.nullable,
                    primary_key: c.column_key == "PRI",
                    auto_increment: c.extra == "auto_increment",
                    default_value: c.default_value,
                    comment: String::new(),
                })
                .collect();

            let idx_rows = read_table_indexes_sync(conn, &db, &tbl)?;
            let indexes: Vec<IndexDesign> = idx_rows
                .into_iter()
                .filter(|(_, origin)| origin == "c")
                .map(|(idx, _)| IndexDesign {
                    original_name: Some(idx.name.clone()),
                    name: idx.name,
                    columns: idx.columns,
                    unique: !idx.non_unique,
                    index_type: "BTREE".into(),
                })
                .collect();

            type RawFkEntry = (i64, String, String, String, String, String);
            let mut fk_map: BTreeMap<i64, Vec<RawFkEntry>> = BTreeMap::new();
            if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA {db_q}.foreign_key_list({tbl_q})"))
            {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                    ))
                }) {
                    for row in rows.flatten() {
                        fk_map
                            .entry(row.0)
                            .or_default()
                            .push((row.1, row.2, row.3, row.4, row.5, row.6));
                    }
                }
            }

            let mut foreign_keys = Vec::new();
            for (fk_id, mut items) in fk_map {
                items.sort_by_key(|i| i.0);
                let ref_table = items[0].1.clone();
                let on_update = items[0].4.clone();
                let on_delete = items[0].5.clone();
                let name = format!("fk_{tbl}_{fk_id}");
                foreign_keys.push(ForeignKeyDesign {
                    original_name: Some(name.clone()),
                    name,
                    columns: items.iter().map(|i| i.2.clone()).collect(),
                    ref_table,
                    ref_columns: items.iter().map(|i| i.3.clone()).collect(),
                    on_delete,
                    on_update,
                });
            }

            Ok(TableDesignDraft {
                name: tbl,
                engine: "SQLite".into(),
                charset: "UTF-8".into(),
                collation: "BINARY".into(),
                comment: String::new(),
                columns,
                indexes,
                foreign_keys,
            })
        })
        .await
}

fn has_balanced_quotes_and_parens(s: &str) -> bool {
    let mut in_single = false;
    let mut depth: i32 = 0;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                if chars.get(i + 1).copied() == Some('\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
        i += 1;
    }
    !in_single && depth == 0
}

fn format_sqlite_default_value(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.contains(';')
        || trimmed.contains("--")
        || trimmed.contains("/*")
        || trimmed.contains("*/")
        || trimmed.contains('\0')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
    {
        return Err(AppError::InvalidInput(format!(
            "Invalid default value '{trimmed}': contains disallowed characters"
        )));
    }
    let upper = trimmed.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "NULL" | "TRUE" | "FALSE" | "CURRENT_TIMESTAMP" | "CURRENT_DATE" | "CURRENT_TIME"
    ) {
        return Ok(trimmed.to_string());
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if let Ok(n) = trimmed.parse::<f64>() {
            if n.is_finite() {
                return Ok(trimmed.to_string());
            }
        }
    }
    if has_balanced_quotes_and_parens(trimmed) {
        if trimmed.starts_with('\'') && trimmed.ends_with('\'') {
            return Ok(trimmed.to_string());
        }
        if trimmed.starts_with('(') && trimmed.ends_with(')') {
            let inner = &trimmed[1..trimmed.len() - 1];
            if inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.' | ' ' | '-' | '+' | '*' | '/' | '(' | ')'))
            {
                return Ok(trimmed.to_string());
            }
        }
    }
    Ok(format!("'{}'", trimmed.replace('\'', "''")))
}

fn format_column_def(col: &ColumnDesign, single_int_auto_pk: bool) -> Result<String, AppError> {
    let col_q = quote_double_ident(col.name.trim())?;
    let col_type = col.column_type.trim();
    crate::driver::ddl::validate_column_type(col_type)?;

    let mut def = if single_int_auto_pk {
        format!("{col_q} INTEGER PRIMARY KEY AUTOINCREMENT")
    } else {
        format!("{col_q} {col_type}")
    };

    if !single_int_auto_pk && !col.nullable {
        def.push_str(" NOT NULL");
    }

    if let Some(ref dflt) = col.default_value {
        let trimmed = dflt.trim();
        if !trimmed.is_empty() {
            def.push_str(&format!(" DEFAULT {}", format_sqlite_default_value(trimmed)?));
        }
    }

    Ok(def)
}

fn validate_fk_rule(rule: &str) -> Result<&'static str, AppError> {
    match rule.trim().to_ascii_uppercase().as_str() {
        "CASCADE" => Ok("CASCADE"),
        "RESTRICT" => Ok("RESTRICT"),
        "SET NULL" => Ok("SET NULL"),
        "SET DEFAULT" => Ok("SET DEFAULT"),
        "NO ACTION" | "" => Ok("NO ACTION"),
        other => Err(AppError::InvalidInput(format!(
            "Unsupported foreign key rule: {other}"
        ))),
    }
}

pub fn generate_create_table_sql(
    database: &str,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if draft.columns.is_empty() {
        return Err(AppError::InvalidInput(
            "Table must have at least one column".into(),
        ));
    }
    let mut seen_cols = BTreeSet::new();
    for col in &draft.columns {
        let key = col.name.trim().to_ascii_lowercase();
        if !seen_cols.insert(key) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate column name: '{}'",
                col.name.trim()
            )));
        }
    }
    let db_q = normalize_db(database)?;
    let tbl_q = quote_double_ident(draft.name.trim())?;

    let pk_cols: Vec<&ColumnDesign> = draft.columns.iter().filter(|c| c.primary_key).collect();
    let single_auto_pk_name = if pk_cols.len() == 1
        && pk_cols[0].auto_increment
        && pk_cols[0]
            .column_type
            .trim()
            .eq_ignore_ascii_case("INTEGER")
    {
        Some(pk_cols[0].name.trim().to_string())
    } else {
        None
    };

    let mut defs = Vec::new();
    for col in &draft.columns {
        let is_auto_pk = single_auto_pk_name.as_deref() == Some(col.name.trim());
        defs.push(format_column_def(col, is_auto_pk)?);
    }

    if !pk_cols.is_empty() && single_auto_pk_name.is_none() {
        let pk_quoted = pk_cols
            .iter()
            .map(|c| quote_double_ident(c.name.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        defs.push(format!("PRIMARY KEY ({})", pk_quoted.join(", ")));
    }

    for fk in &draft.foreign_keys {
        let cols = fk
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let ref_tbl = quote_double_ident(fk.ref_table.trim())?;
        let ref_cols = fk
            .ref_columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let on_del = validate_fk_rule(&fk.on_delete)?;
        let on_upd = validate_fk_rule(&fk.on_update)?;
        defs.push(format!(
            "FOREIGN KEY ({}) REFERENCES {ref_tbl} ({}) ON DELETE {on_del} ON UPDATE {on_upd}",
            cols.join(", "),
            ref_cols.join(", ")
        ));
    }

    let mut stmts = vec![format!(
        "CREATE TABLE {db_q}.{tbl_q} (\n  {}\n);",
        defs.join(",\n  ")
    )];

    for idx in &draft.indexes {
        if idx.columns.is_empty() {
            continue;
        }
        let idx_q = quote_double_ident(idx.name.trim())?;
        let cols = idx
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let uniq = if idx.unique { "UNIQUE " } else { "" };
        stmts.push(format!(
            "CREATE {uniq}INDEX {db_q}.{idx_q} ON {tbl_q} ({});",
            cols.join(", ")
        ));
    }

    Ok(stmts)
}

fn col_structure_changed(orig: &ColumnDesign, next: &ColumnDesign) -> bool {
    !orig
        .column_type
        .trim()
        .eq_ignore_ascii_case(next.column_type.trim())
        || orig.nullable != next.nullable
        || orig.primary_key != next.primary_key
        || orig.auto_increment != next.auto_increment
        || orig.default_value.as_deref().map(str::trim)
            != next.default_value.as_deref().map(str::trim)
}

pub fn generate_alter_table_sql(
    database: &str,
    orig: &TableDesignDraft,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if draft.columns.is_empty() {
        return Err(AppError::InvalidInput(
            "Table must have at least one column".into(),
        ));
    }
    let mut seen_cols = BTreeSet::new();
    for col in &draft.columns {
        let key = col.name.trim().to_ascii_lowercase();
        if !seen_cols.insert(key) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate column name: '{}'",
                col.name.trim()
            )));
        }
    }
    let db_q = normalize_db(database)?;
    let orig_name = orig.name.trim();
    let new_name = draft.name.trim();

    let orig_by_name: BTreeMap<&str, &ColumnDesign> = orig
        .columns
        .iter()
        .map(|c| (c.original_name.as_deref().unwrap_or(&c.name), c))
        .collect();

    let mut needs_rebuild = orig.foreign_keys != draft.foreign_keys;
    if !needs_rebuild {
        for next in &draft.columns {
            if let Some(orig_key) = next.original_name.as_deref() {
                if let Some(prev) = orig_by_name.get(orig_key) {
                    if col_structure_changed(prev, next) {
                        needs_rebuild = true;
                        break;
                    }
                }
            } else if next.primary_key || !next.nullable && next.default_value.is_none() {
                needs_rebuild = true;
                break;
            }
        }
    }

    if needs_rebuild {
        let orig_q = quote_double_ident(orig_name)?;
        let new_q = quote_double_ident(new_name)?;
        let tmp_name = format!("__dbcat_rebuild_{new_name}");
        let tmp_q = quote_double_ident(&tmp_name)?;

        let mut tmp_draft = draft.clone();
        tmp_draft.name = tmp_name.clone();
        tmp_draft.indexes.clear();

        let create_tmp = generate_create_table_sql(database, &tmp_draft)?;

        let mut copy_src = Vec::new();
        let mut copy_dst = Vec::new();
        for next in &draft.columns {
            if let Some(orig_key) = next.original_name.as_deref() {
                if orig_by_name.contains_key(orig_key) {
                    copy_src.push(quote_double_ident(orig_key)?);
                    copy_dst.push(quote_double_ident(next.name.trim())?);
                }
            }
        }

        let mut stmts = vec![
            "PRAGMA foreign_keys = OFF;".to_string(),
            "BEGIN TRANSACTION;".to_string(),
        ];
        stmts.extend(create_tmp);
        if !copy_dst.is_empty() {
            stmts.push(format!(
                "INSERT INTO {db_q}.{tmp_q} ({}) SELECT {} FROM {db_q}.{orig_q};",
                copy_dst.join(", "),
                copy_src.join(", ")
            ));
        }
        stmts.push(format!("DROP TABLE {db_q}.{orig_q};"));
        stmts.push(format!("ALTER TABLE {db_q}.{tmp_q} RENAME TO {new_q};"));
        for idx in &draft.indexes {
            if idx.columns.is_empty() {
                continue;
            }
            let idx_q = quote_double_ident(idx.name.trim())?;
            let cols = idx
                .columns
                .iter()
                .map(|c| quote_double_ident(c.trim()))
                .collect::<Result<Vec<_>, _>>()?;
            let uniq = if idx.unique { "UNIQUE " } else { "" };
            stmts.push(format!(
                "CREATE {uniq}INDEX {db_q}.{idx_q} ON {new_q} ({});",
                cols.join(", ")
            ));
        }
        stmts.push("COMMIT;".to_string());
        stmts.push("PRAGMA foreign_keys = ON;".to_string());
        return Ok(stmts);
    }

    let mut stmts = Vec::new();
    let mut cur_name = orig_name.to_string();
    let cur_q = quote_double_ident(&cur_name)?;

    if cur_name != new_name {
        let new_q = quote_double_ident(new_name)?;
        stmts.push(format!("ALTER TABLE {db_q}.{cur_q} RENAME TO {new_q};"));
        cur_name = new_name.to_string();
    }
    let tbl_q = quote_double_ident(&cur_name)?;

    let kept_orig_names: BTreeSet<&str> = draft
        .columns
        .iter()
        .filter_map(|c| c.original_name.as_deref())
        .collect();

    for c in &orig.columns {
        let key = c.original_name.as_deref().unwrap_or(&c.name);
        if !kept_orig_names.contains(key) {
            stmts.push(format!(
                "ALTER TABLE {db_q}.{tbl_q} DROP COLUMN {};",
                quote_double_ident(key)?
            ));
        }
    }

    for next in &draft.columns {
        match next.original_name.as_deref() {
            Some(orig_key) => {
                if orig_key != next.name.trim() {
                    stmts.push(format!(
                        "ALTER TABLE {db_q}.{tbl_q} RENAME COLUMN {} TO {};",
                        quote_double_ident(orig_key)?,
                        quote_double_ident(next.name.trim())?
                    ));
                }
            }
            None => {
                let col_def = format_column_def(next, false)?;
                stmts.push(format!("ALTER TABLE {db_q}.{tbl_q} ADD COLUMN {col_def};"));
            }
        }
    }

    // Index diff
    let orig_idx_by_name: BTreeMap<&str, &IndexDesign> = orig
        .indexes
        .iter()
        .map(|i| (i.original_name.as_deref().unwrap_or(&i.name), i))
        .collect();
    let mut kept_idx = BTreeSet::new();
    for idx in &draft.indexes {
        if let Some(orig_name) = idx.original_name.as_deref() {
            if let Some(prev) = orig_idx_by_name.get(orig_name) {
                if prev.name == idx.name
                    && prev.columns == idx.columns
                    && prev.unique == idx.unique
                {
                    kept_idx.insert(orig_name);
                    continue;
                }
            }
        }
    }
    for old_idx in &orig.indexes {
        let key = old_idx.original_name.as_deref().unwrap_or(&old_idx.name);
        if !kept_idx.contains(key) {
            stmts.push(format!(
                "DROP INDEX IF EXISTS {db_q}.{};",
                quote_double_ident(key)?
            ));
        }
    }
    for new_idx in &draft.indexes {
        if let Some(orig_name) = new_idx.original_name.as_deref() {
            if kept_idx.contains(orig_name) {
                continue;
            }
        }
        if new_idx.columns.is_empty() {
            continue;
        }
        let cols = new_idx
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let uniq = if new_idx.unique { "UNIQUE " } else { "" };
        stmts.push(format!(
            "CREATE {uniq}INDEX {db_q}.{} ON {tbl_q} ({});",
            quote_double_ident(new_idx.name.trim())?,
            cols.join(", ")
        ));
    }

    Ok(stmts)
}

pub async fn apply_table_design(
    handle: &SqliteHandle,
    read_only: bool,
    database: &str,
    original: Option<&TableDesignDraft>,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if read_only || handle.read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; DDL changes are blocked".into(),
        ));
    }
    let stmts = match original {
        Some(orig) => generate_alter_table_sql(database, orig, draft)?,
        None => generate_create_table_sql(database, draft)?,
    };
    if stmts.is_empty() {
        return Ok(stmts);
    }
    let stmts_owned = stmts.clone();
    handle
        .run(move |conn| {
            let script = stmts_owned.join("\n");
            if let Err(e) = conn.execute_batch(&script) {
                if !conn.is_autocommit() {
                    let _ = conn.execute_batch("ROLLBACK;");
                }
                let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
                return Err(AppError::Driver(format!("Failed to apply SQLite DDL: {e}")));
            }
            Ok(())
        })
        .await?;
    Ok(stmts)
}

pub async fn table_maintenance(
    handle: &SqliteHandle,
    read_only: bool,
    database: &str,
    table: &str,
    action: &TableMaintenanceAction,
) -> Result<String, AppError> {
    if read_only || handle.read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; maintenance operations are blocked".into(),
        ));
    }
    let db = database.to_string();
    let tbl = table.to_string();
    let action_owned = action.clone();

    handle
        .run(move |conn| {
            let db_q = normalize_db(&db)?;
            let tbl_q = quote_double_ident(&tbl)?;
            let sql = match action_owned {
                TableMaintenanceAction::Truncate => {
                    let s = format!("DELETE FROM {db_q}.{tbl_q};");
                    conn.execute(&s, [])
                        .map_err(|e| AppError::Driver(format!("Truncate failed: {e}")))?;
                    // Best-effort reset sqlite_sequence
                    let _ = conn.execute(
                        &format!("DELETE FROM {db_q}.sqlite_sequence WHERE name = ?1"),
                        [&tbl],
                    );
                    s
                }
                TableMaintenanceAction::DropTable => {
                    let s = format!("DROP TABLE {db_q}.{tbl_q};");
                    conn.execute(&s, [])
                        .map_err(|e| AppError::Driver(format!("Drop table failed: {e}")))?;
                    s
                }
                TableMaintenanceAction::DropView => {
                    let s = format!("DROP VIEW {db_q}.{tbl_q};");
                    conn.execute(&s, [])
                        .map_err(|e| AppError::Driver(format!("Drop view failed: {e}")))?;
                    s
                }
                TableMaintenanceAction::Rename { new_name } => {
                    let new_q = quote_double_ident(new_name.trim())?;
                    let s = format!("ALTER TABLE {db_q}.{tbl_q} RENAME TO {new_q};");
                    conn.execute(&s, [])
                        .map_err(|e| AppError::Driver(format!("Rename failed: {e}")))?;
                    s
                }
                TableMaintenanceAction::Duplicate {
                    new_name,
                    with_data,
                } => {
                    let new_q = quote_double_ident(new_name.trim())?;
                    let s = if with_data {
                        format!("CREATE TABLE {db_q}.{new_q} AS SELECT * FROM {db_q}.{tbl_q};")
                    } else {
                        format!(
                            "CREATE TABLE {db_q}.{new_q} AS SELECT * FROM {db_q}.{tbl_q} WHERE 1 = 0;"
                        )
                    };
                    conn.execute(&s, [])
                        .map_err(|e| AppError::Driver(format!("Duplicate failed: {e}")))?;
                    s
                }
            };
            Ok(sql)
        })
        .await
}

pub async fn execute_statements(
    handle: &SqliteHandle,
    read_only: bool,
    statements: &[String],
    max_rows: Option<usize>,
) -> Result<Vec<QueryResultSet>, AppError> {
    let enforce_ro = read_only || handle.read_only;
    if enforce_ro {
        let lex = crate::driver::sql_split::SqlLexOptions::for_db_type(crate::driver::DbType::Sqlite);
        for stmt in statements {
            if !crate::driver::sql_split::is_read_only_statement_with_opts(stmt, lex) {
                return Err(AppError::InvalidInput(format!(
                    "Connection is read-only; statement blocked: {}",
                    stmt.chars().take(60).collect::<String>()
                )));
            }
        }
    }

    let limit = max_rows.unwrap_or(DEFAULT_MAX_ROWS).clamp(1, HARD_MAX_ROWS);
    let stmts_owned = statements.to_vec();

    handle
        .run(move |conn| {
            let mut results = Vec::with_capacity(stmts_owned.len());
            for (idx, sql) in stmts_owned.iter().enumerate() {
                let started = Instant::now();
                let mut stmt = conn
                    .prepare(sql)
                    .map_err(|e| AppError::Driver(format!("SQL prepare error: {e}")))?;
                let col_count = stmt.column_count();
                if col_count > 0 {
                    let columns: Vec<ColumnMeta> = stmt
                        .column_names()
                        .map(|n| ColumnMeta {
                            name: n.to_string(),
                            data_type: String::new(),
                            nullable: true,
                            table: String::new(),
                        })
                        .collect();

                    let mut rows = Vec::new();
                    let mut truncated = false;
                    let mut qrows = stmt
                        .query([])
                        .map_err(|e| AppError::Driver(format!("SQL query error: {e}")))?;
                    while let Some(r) = qrows
                        .next()
                        .map_err(|e| AppError::Driver(format!("Failed to read row: {e}")))?
                    {
                        if rows.len() >= limit {
                            truncated = true;
                            break;
                        }
                        let mut cells = Vec::with_capacity(col_count);
                        for c in 0..col_count {
                            let vr = r
                                .get_ref(c)
                                .map_err(|e| AppError::Driver(format!("Decode error: {e}")))?;
                            cells.push(value_ref_to_cell(vr));
                        }
                        rows.push(cells);
                    }
                    results.push(QueryResultSet {
                        statement_index: idx,
                        columns,
                        rows,
                        affected_rows: 0,
                        last_insert_id: None,
                        duration_ms: started.elapsed().as_millis() as u64,
                        truncated,
                    });
                } else {
                    let affected = stmt
                        .execute([])
                        .map_err(|e| AppError::Driver(format!("SQL execute error: {e}")))?
                        as u64;
                    let last_id = conn.last_insert_rowid();
                    results.push(QueryResultSet {
                        statement_index: idx,
                        columns: Vec::new(),
                        rows: Vec::new(),
                        affected_rows: affected,
                        last_insert_id: if last_id > 0 {
                            Some(last_id.to_string())
                        } else {
                            None
                        },
                        duration_ms: started.elapsed().as_millis() as u64,
                        truncated: false,
                    });
                }
            }
            Ok(results)
        })
        .await
}

pub async fn explain_query(
    handle: &SqliteHandle,
    read_only: bool,
    sql: &str,
) -> Result<ExplainPlanResponse, AppError> {
    let trimmed = sql.trim().trim_end_matches(';');
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }
    let lex = crate::driver::sql_split::SqlLexOptions::for_db_type(crate::driver::DbType::Sqlite);
    if (read_only || handle.read_only)
        && !crate::driver::sql_split::is_read_only_statement_with_opts(trimmed, lex)
    {
        return Err(AppError::InvalidInput(
            "Connection is read-only; EXPLAIN blocked for non-read statement".into(),
        ));
    }

    let explain_sql = format!("EXPLAIN QUERY PLAN {trimmed}");
    handle
        .run(move |conn| {
            let started = Instant::now();
            let mut stmt = conn
                .prepare(&explain_sql)
                .map_err(|e| AppError::Driver(format!("EXPLAIN QUERY PLAN failed: {e}")))?;
            let col_count = stmt.column_count();
            let columns: Vec<ColumnMeta> = stmt
                .column_names()
                .map(|n| ColumnMeta {
                    name: n.to_string(),
                    data_type: String::new(),
                    nullable: true,
                    table: String::new(),
                })
                .collect();

            let mut rows = Vec::new();
            let mut warnings = Vec::new();
            let mut qrows = stmt
                .query([])
                .map_err(|e| AppError::Driver(format!("EXPLAIN QUERY PLAN failed: {e}")))?;
            while let Some(r) = qrows
                .next()
                .map_err(|e| AppError::Driver(e.to_string()))?
            {
                let mut cells = Vec::with_capacity(col_count);
                for c in 0..col_count {
                    let vr = r.get_ref(c).map_err(|e| AppError::Driver(e.to_string()))?;
                    let cell = value_ref_to_cell(vr);
                    if c == col_count.saturating_sub(1) {
                        if let CellValue::Text(ref detail) = cell {
                            let upper = detail.to_ascii_uppercase();
                            if upper.starts_with("SCAN ")
                                && !upper.contains("USING COVERING INDEX")
                            {
                                warnings.push(format!("Full table scan: {detail}"));
                            }
                            if upper.contains("USE TEMP B-TREE") {
                                warnings.push(format!("Temporary B-tree sort/group: {detail}"));
                            }
                        }
                    }
                    cells.push(cell);
                }
                rows.push(cells);
            }

            Ok(ExplainPlanResponse {
                tabular: QueryResultSet {
                    statement_index: 0,
                    columns,
                    rows,
                    affected_rows: 0,
                    last_insert_id: None,
                    duration_ms: started.elapsed().as_millis() as u64,
                    truncated: false,
                },
                json_plan: None,
                warnings,
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ConnectionOptions, DbType};
    use uuid::Uuid;

    struct TempDb(std::path::PathBuf);
    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn make_config(path: &Path, read_only: bool) -> ConnectionConfig {
        ConnectionConfig {
            id: "sqlite-test".into(),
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
        }
    }

    #[tokio::test]
    async fn sqlite_full_lifecycle_test() {
        let tmp = TempDb(std::env::temp_dir().join(format!("dbcat_test_{}.sqlite", Uuid::new_v4())));
        let cfg = make_config(&tmp.0, false);

        let (handle, ping) = open_connection(&cfg).await.unwrap();
        assert!(ping.server_version.starts_with("SQLite "));

        let dbs = list_databases(&handle).await.unwrap();
        assert!(dbs.contains(&"main".to_string()));

        // Table Designer CREATE
        let draft = TableDesignDraft {
            name: "items".into(),
            engine: "SQLite".into(),
            charset: "UTF-8".into(),
            collation: "BINARY".into(),
            comment: String::new(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    column_type: "INTEGER".into(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: true,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "title".into(),
                    column_type: "TEXT".into(),
                    nullable: false,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "price".into(),
                    column_type: "REAL".into(),
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    default_value: Some("0".into()),
                    comment: String::new(),
                },
            ],
            indexes: vec![IndexDesign {
                original_name: None,
                name: "idx_items_title".into(),
                columns: vec!["title".into()],
                unique: false,
                index_type: "BTREE".into(),
            }],
            foreign_keys: vec![],
        };
        apply_table_design(&handle, false, "main", None, &draft)
            .await
            .unwrap();

        let objs = list_database_objects(&handle, "main").await.unwrap();
        assert_eq!(objs.tables.len(), 1);
        assert_eq!(objs.tables[0].name, "items");

        let cols = list_table_columns(&handle, "main", "items").await.unwrap();
        assert_eq!(cols.len(), 3);
        assert_eq!(cols[0].extra, "auto_increment");
        assert_eq!(cols[0].column_key, "PRI");

        let idxs = list_table_indexes(&handle, "main", "items").await.unwrap();
        assert_eq!(idxs.len(), 1);
        assert_eq!(idxs[0].name, "idx_items_title");

        let ddl = get_table_ddl(&handle, "main", "items").await.unwrap();
        assert!(ddl.contains("CREATE TABLE"));
        assert!(ddl.contains("idx_items_title"));

        // Mutations: insert, update, delete
        let res = apply_mutations(
            &handle,
            false,
            "main",
            "items",
            &[
                TableMutation::Insert {
                    values: vec![
                        ColumnValueInput {
                            column: "title".into(),
                            value: Some("Widget".into()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "price".into(),
                            value: Some("12.5".into()),
                            is_null: false,
                        },
                    ],
                },
                TableMutation::Insert {
                    values: vec![
                        ColumnValueInput {
                            column: "title".into(),
                            value: Some("Gadget".into()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "price".into(),
                            value: Some("99.9".into()),
                            is_null: false,
                        },
                    ],
                },
            ],
        )
        .await
        .unwrap();
        assert_eq!(res.inserted, 2);

        // Browse with filter & sort
        let page = browse_table(
            &handle,
            "main",
            "items",
            1,
            10,
            &[TableFilter {
                column: "title".into(),
                op: FilterOp::Contains,
                value: Some("Wid".into()),
            }],
            Some(&TableSort {
                column: "id".into(),
                direction: SortDirection::Desc,
            }),
        )
        .await
        .unwrap();
        assert_eq!(page.result.rows.len(), 1);
        assert_eq!(page.total_rows.as_deref(), Some("1"));
        assert_eq!(page.primary_key_columns, vec!["id"]);

        // Read-only handle blocks writes
        let ro_cfg = make_config(&tmp.0, true);
        let (ro_handle, _) = open_connection(&ro_cfg).await.unwrap();
        assert!(
            execute_statements(&ro_handle, true, &["DELETE FROM items".into()], None)
                .await
                .is_err()
        );
        let explain = explain_query(&ro_handle, true, "SELECT * FROM items ORDER BY price")
            .await
            .unwrap();
        assert!(!explain.tabular.rows.is_empty());
        assert!(!explain.warnings.is_empty());

        // Table designer ADD COLUMN + rebuild ALTER
        let orig = get_table_design(&handle, "main", "items").await.unwrap();
        let mut altered = orig.clone();
        altered.columns.push(ColumnDesign {
            original_name: None,
            name: "note".into(),
            column_type: "TEXT".into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            default_value: None,
            comment: String::new(),
        });
        apply_table_design(&handle, false, "main", Some(&orig), &altered)
            .await
            .unwrap();
        let cols_after = list_table_columns(&handle, "main", "items").await.unwrap();
        assert_eq!(cols_after.len(), 4);

        // Rebuild path (change price type & nullability)
        let orig2 = get_table_design(&handle, "main", "items").await.unwrap();
        let mut altered2 = orig2.clone();
        altered2.columns[2].column_type = "NUMERIC".into();
        apply_table_design(&handle, false, "main", Some(&orig2), &altered2)
            .await
            .unwrap();
        let cols_rebuilt = list_table_columns(&handle, "main", "items").await.unwrap();
        assert_eq!(cols_rebuilt[2].column_type, "NUMERIC");

        // Maintenance duplicate / rename / truncate / drop
        table_maintenance(
            &handle,
            false,
            "main",
            "items",
            &TableMaintenanceAction::Duplicate {
                new_name: "items_copy".into(),
                with_data: true,
            },
        )
        .await
        .unwrap();
        let copy_page = browse_table(&handle, "main", "items_copy", 1, 10, &[], None)
            .await
            .unwrap();
        assert_eq!(copy_page.total_rows.as_deref(), Some("2"));

        table_maintenance(
            &handle,
            false,
            "main",
            "items_copy",
            &TableMaintenanceAction::Truncate,
        )
        .await
        .unwrap();
        let empty_page = browse_table(&handle, "main", "items_copy", 1, 10, &[], None)
            .await
            .unwrap();
        assert_eq!(empty_page.total_rows.as_deref(), Some("0"));

        table_maintenance(
            &handle,
            false,
            "main",
            "items_copy",
            &TableMaintenanceAction::DropTable,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn sqlite_blocks_ddl_injection_and_recovers_from_failed_rebuild() {
        let tmp = TempDb(std::env::temp_dir().join(format!("dbcat_audit_{}.sqlite", Uuid::new_v4())));
        let cfg = make_config(&tmp.0, false);
        let (handle, _) = open_connection(&cfg).await.unwrap();

        // DDL injection rejection
        let bad_type = TableDesignDraft {
            name: "t".into(),
            engine: "SQLite".into(),
            charset: "UTF-8".into(),
            collation: "BINARY".into(),
            comment: String::new(),
            columns: vec![ColumnDesign {
                original_name: None,
                name: "a".into(),
                column_type: "TEXT; DROP TABLE x--".into(),
                nullable: true,
                primary_key: false,
                auto_increment: false,
                default_value: None,
                comment: String::new(),
            }],
            indexes: vec![],
            foreign_keys: vec![],
        };
        assert!(generate_create_table_sql("main", &bad_type).is_err());

        let mut bad_default = bad_type.clone();
        bad_default.columns[0].column_type = "TEXT".into();
        bad_default.columns[0].default_value = Some("'ok'--bad".into());
        assert!(generate_create_table_sql("main", &bad_default).is_err());

        let mut dup_cols = bad_type.clone();
        dup_cols.columns[0].column_type = "TEXT".into();
        dup_cols.columns.push(ColumnDesign {
            original_name: None,
            name: "A".into(),
            column_type: "INTEGER".into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            default_value: None,
            comment: String::new(),
        });
        assert!(generate_create_table_sql("main", &dup_cols).is_err());

        // Failed rebuild recovery: insert NULL then alter column to NOT NULL
        handle
            .run(|conn| {
                conn.execute_batch(
                    "CREATE TABLE r (id INTEGER PRIMARY KEY, note TEXT);
                     INSERT INTO r (id, note) VALUES (1, NULL);",
                )
                .map_err(|e| AppError::Driver(e.to_string()))
            })
            .await
            .unwrap();
        let orig = get_table_design(&handle, "main", "r").await.unwrap();
        let mut altered = orig.clone();
        altered.columns[1].nullable = false;
        assert!(apply_table_design(&handle, false, "main", Some(&orig), &altered)
            .await
            .is_err());

        // Connection must be clean: autocommit == true, foreign_keys == 1, queries still work
        let (autocommit, fk_on, cnt): (bool, i64, i64) = handle
            .run(|conn| {
                let ac = conn.is_autocommit();
                let fk: i64 = conn
                    .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
                    .map_err(|e| AppError::Driver(e.to_string()))?;
                let c: i64 = conn
                    .query_row("SELECT COUNT(*) FROM r", [], |r| r.get(0))
                    .map_err(|e| AppError::Driver(e.to_string()))?;
                Ok((ac, fk, c))
            })
            .await
            .unwrap();
        assert!(autocommit);
        assert_eq!(fk_on, 1);
        assert_eq!(cnt, 1);
    }

    #[tokio::test]
    async fn sqlite_get_object_definition_handles_views_triggers_and_guards() {
        let dir = std::env::temp_dir().join(format!("dbcat-sqlite-def-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.sqlite");
        let cfg = ConnectionConfig {
            id: "s1".into(),
            db_type: DbType::Sqlite,
            host: db_path.to_string_lossy().into_owned(),
            port: 0,
            username: String::new(),
            password: None,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: crate::driver::ConnectionOptions::default(),
        };
        let (handle, _) = open_connection(&cfg).await.unwrap();
        execute_statements(
            &handle,
            false,
            &[
                "CREATE TABLE \"users\" (\"id\" INTEGER PRIMARY KEY, \"name\" TEXT)".into(),
                "CREATE VIEW \"active_users\" AS SELECT \"id\", \"name\" FROM \"users\"".into(),
                "CREATE TRIGGER \"tr_users\" AFTER INSERT ON \"users\" BEGIN UPDATE \"users\" SET \"name\" = 'ok' WHERE \"id\" = NEW.\"id\"; END".into(),
            ],
            Some(10),
        )
        .await
        .unwrap();

        let view_def = get_object_definition(&handle, "main", "view", "active_users")
            .await
            .unwrap();
        assert!(view_def.contains("DROP VIEW IF EXISTS \"main\".\"active_users\";"));
        assert!(view_def.contains("CREATE VIEW"));

        let trig_def = get_object_definition(&handle, "main", "trigger", "tr_users")
            .await
            .unwrap();
        assert!(trig_def.contains("DROP TRIGGER IF EXISTS \"main\".\"tr_users\";"));
        assert!(trig_def.contains("CREATE TRIGGER"));

        assert!(get_object_definition(&handle, "main", "procedure", "p")
            .await
            .is_err());
        assert!(get_object_definition(&handle, "main", "view", "missing")
            .await
            .is_err());

        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
