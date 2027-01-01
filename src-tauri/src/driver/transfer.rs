use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use calamine::{open_workbook_auto, Data, Reader};
use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{Column, Params, Pool, TxOpts, Value};
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::driver::mysql::{build_filter_clause, build_order_clause, get_table_ddl};
use crate::driver::sql_split::{is_read_only_statement, quote_mysql_ident, split_sql_statements};
use crate::driver::{TableFilter, TableSort};
use crate::error::AppError;

const JS_MAX_SAFE_INT: i128 = 9_007_199_254_740_991;
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
pub(crate) const PROGRESS_ROW_STEP: u64 = 500;
pub(crate) const MAX_COLLECTED_ERRORS: usize = 50;
const MAX_SQL_STMT_BYTES: usize = 32 * 1024 * 1024;
const PREVIEW_MAX_ROWS: usize = 20;

#[derive(Clone, Default)]
pub struct TransferManager {
    tasks: Arc<RwLock<HashMap<String, Arc<AtomicBool>>>>,
}

impl TransferManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn register(&self, task_id: String) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        let mut guard = self.tasks.write().await;
        guard.insert(task_id, flag.clone());
        flag
    }

    pub async fn cancel(&self, task_id: &str) -> bool {
        let guard = self.tasks.read().await;
        if let Some(flag) = guard.get(task_id) {
            flag.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    pub async fn unregister(&self, task_id: &str) {
        let mut guard = self.tasks.write().await;
        guard.remove(task_id);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferProgress {
    pub task_id: String,
    pub direction: String,
    pub processed_rows: u64,
    pub total_rows: Option<u64>,
    pub bytes_processed: u64,
    pub current_item: Option<String>,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Csv,
    Json,
    Ndjson,
    Xlsx,
    Sql,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportFormat {
    Csv,
    Json,
    Xlsx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    Insert,
    InsertIgnore,
    Replace,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExportOptions {
    pub format: ExportFormat,
    #[serde(default = "default_csv_delimiter")]
    pub csv_delimiter: String,
    #[serde(default = "default_true")]
    pub include_header: bool,
    #[serde(default)]
    pub csv_bom: bool,
    #[serde(default)]
    pub null_string: String,
    #[serde(default = "default_true")]
    pub include_ddl: bool,
    #[serde(default = "default_true")]
    pub include_data: bool,
    #[serde(default = "default_true")]
    pub drop_table: bool,
    #[serde(default = "default_true")]
    pub disable_fk_checks: bool,
    #[serde(default = "default_export_batch")]
    pub batch_size: usize,
    #[serde(default = "default_true")]
    pub json_pretty: bool,
}

fn default_csv_delimiter() -> String {
    ",".into()
}
fn default_true() -> bool {
    true
}
fn default_export_batch() -> usize {
    200
}
fn default_import_batch() -> usize {
    500
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferResult {
    pub processed_rows: u64,
    pub bytes_written: u64,
    pub cancelled: bool,
    pub output_path: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportPreview {
    pub columns: Vec<String>,
    pub sample_rows: Vec<Vec<String>>,
    pub sheet_names: Vec<String>,
    pub file_size_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ColumnMapping {
    pub source_index: usize,
    #[allow(dead_code)]
    pub source_name: String,
    pub target_column: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportTableInput {
    pub file_path: String,
    pub format: ImportFormat,
    #[serde(default = "default_csv_delimiter")]
    pub csv_delimiter: String,
    #[serde(default = "default_true")]
    pub has_header: bool,
    #[serde(default)]
    pub sheet_name: Option<String>,
    pub column_mappings: Vec<ColumnMapping>,
    #[serde(default)]
    pub mode: ImportMode,
    #[serde(default = "default_import_batch")]
    pub batch_size: usize,
    #[serde(default = "default_true")]
    pub empty_as_null: bool,
    #[serde(default)]
    pub truncate_before_import: bool,
    #[serde(default)]
    pub continue_on_error: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub inserted_rows: u64,
    pub failed_rows: u64,
    pub cancelled: bool,
    pub errors: Vec<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SqlImportResult {
    pub executed_statements: u64,
    pub failed_statements: u64,
    pub bytes_processed: u64,
    pub cancelled: bool,
    pub errors: Vec<String>,
    pub duration_ms: u64,
}

/// Full-precision export cell (no 4 KB binary truncation).
#[derive(Debug, Clone, PartialEq)]
pub enum ExportVal {
    Null,
    Int(String),
    Decimal(String),
    Float(f64),
    Text(String),
    Binary(Vec<u8>),
    DateTime(String),
}

pub fn mysql_value_to_export_val(val: Value, col: &Column) -> ExportVal {
    match val {
        Value::NULL => ExportVal::Null,
        Value::Int(i) => ExportVal::Int(i.to_string()),
        Value::UInt(u) => ExportVal::Int(u.to_string()),
        Value::Float(f) => ExportVal::Float(f as f64),
        Value::Double(d) => ExportVal::Float(d),
        Value::Date(y, m, d, h, min, s, us) => {
            if matches!(
                col.column_type(),
                ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE
            ) {
                ExportVal::DateTime(format!("{y:04}-{m:02}-{d:02}"))
            } else if us > 0 {
                ExportVal::DateTime(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}.{us:06}"))
            } else {
                ExportVal::DateTime(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"))
            }
        }
        Value::Time(is_neg, days, h, min, s, us) => {
            let sign = if is_neg { "-" } else { "" };
            let total_hours = days as u64 * 24 + h as u64;
            if us > 0 {
                ExportVal::DateTime(format!("{sign}{total_hours:02}:{min:02}:{s:02}.{us:06}"))
            } else {
                ExportVal::DateTime(format!("{sign}{total_hours:02}:{min:02}:{s:02}"))
            }
        }
        Value::Bytes(bytes) => {
            let col_type = col.column_type();
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL
            ) {
                return ExportVal::Decimal(String::from_utf8_lossy(&bytes).into_owned());
            }
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE
            ) {
                let s = String::from_utf8_lossy(&bytes);
                return match s.parse::<f64>() {
                    Ok(n) if n.is_finite() => ExportVal::Float(n),
                    _ => ExportVal::Text(s.into_owned()),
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
                return ExportVal::Int(String::from_utf8_lossy(&bytes).into_owned());
            }
            if matches!(
                col_type,
                ColumnType::MYSQL_TYPE_DATE
                    | ColumnType::MYSQL_TYPE_NEWDATE
                    | ColumnType::MYSQL_TYPE_DATETIME
                    | ColumnType::MYSQL_TYPE_DATETIME2
                    | ColumnType::MYSQL_TYPE_TIMESTAMP
                    | ColumnType::MYSQL_TYPE_TIMESTAMP2
                    | ColumnType::MYSQL_TYPE_TIME
                    | ColumnType::MYSQL_TYPE_TIME2
            ) {
                return ExportVal::DateTime(String::from_utf8_lossy(&bytes).into_owned());
            }
            let is_binary = col_type == ColumnType::MYSQL_TYPE_BIT
                || (col.character_set() == 63 && col.flags().contains(ColumnFlags::BINARY_FLAG));
            if is_binary {
                return ExportVal::Binary(bytes);
            }
            ExportVal::Text(String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

pub fn format_sql_literal(val: &ExportVal) -> String {
    match val {
        ExportVal::Null => "NULL".into(),
        ExportVal::Int(s) | ExportVal::Decimal(s) => {
            if !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
            {
                s.clone()
            } else {
                escape_sql_string(s)
            }
        }
        ExportVal::Float(n) => {
            if n.is_finite() {
                n.to_string()
            } else {
                "NULL".into()
            }
        }
        ExportVal::Binary(bytes) => format!("X'{}'", hex::encode_upper(bytes)),
        ExportVal::Text(s) | ExportVal::DateTime(s) => escape_sql_string(s),
    }
}

fn escape_sql_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x1a' => out.push_str("\\Z"),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}

pub(crate) fn parse_csv_delimiter(raw: &str) -> u8 {
    match raw {
        "\\t" | "\t" => b'\t',
        ";" => b';',
        "|" => b'|',
        _ => raw.bytes().next().unwrap_or(b','),
    }
}

pub(crate) fn export_val_to_csv_field<'a>(val: &'a ExportVal, null_str: &'a str) -> String {
    match val {
        ExportVal::Null => null_str.to_string(),
        ExportVal::Int(s) | ExportVal::Decimal(s) | ExportVal::Text(s) | ExportVal::DateTime(s) => {
            s.clone()
        }
        ExportVal::Float(n) => n.to_string(),
        ExportVal::Binary(bytes) => format!("0x{}", hex::encode(bytes)),
    }
}

pub(crate) fn export_val_to_json_value(val: &ExportVal) -> serde_json::Value {
    match val {
        ExportVal::Null => serde_json::Value::Null,
        ExportVal::Int(s) => {
            if let Ok(n) = s.parse::<i128>() {
                if (-JS_MAX_SAFE_INT..=JS_MAX_SAFE_INT).contains(&n) {
                    return serde_json::Value::Number(serde_json::Number::from(n as i64));
                }
            }
            serde_json::Value::String(s.clone())
        }
        ExportVal::Float(n) => serde_json::Number::from_f64(*n)
            .map(serde_json::Value::Number)
            .unwrap_or_else(|| serde_json::Value::String(n.to_string())),
        ExportVal::Decimal(s) | ExportVal::Text(s) | ExportVal::DateTime(s) => {
            serde_json::Value::String(s.clone())
        }
        ExportVal::Binary(bytes) => serde_json::Value::String(format!("0x{}", hex::encode(bytes))),
    }
}

pub(crate) fn validate_output_path(path: &Path) -> Result<(), AppError> {
    if path.as_os_str().is_empty() {
        return Err(AppError::InvalidInput("Output path cannot be empty".into()));
    }
    if path.is_dir() {
        return Err(AppError::InvalidInput(
            "Output path points to a directory".into(),
        ));
    }
    Ok(())
}

pub(crate) struct CountingWriter<W: Write> {
    inner: W,
    written: u64,
}

impl<W: Write> CountingWriter<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self { inner, written: 0 }
    }

    pub(crate) fn bytes_written(&self) -> u64 {
        self.written
    }

    pub(crate) fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) fn file_size_or_zero(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
async fn stream_result_to_file<P, F>(
    mut query_result: mysql_async::QueryResult<'_, '_, P>,
    table_name_for_sql: Option<&str>,
    options: &ExportOptions,
    output_path: &Path,
    task_id: &str,
    total_rows: Option<u64>,
    cancel_flag: &AtomicBool,
    progress_cb: &mut F,
) -> Result<(u64, bool), AppError>
where
    P: mysql_async::prelude::Protocol,
    F: FnMut(TransferProgress),
{
    let col_specs: Vec<Column> = query_result.columns_ref().to_vec();
    let col_names: Vec<String> = col_specs.iter().map(|c| c.name_str().into_owned()).collect();
    if col_names.is_empty() {
        return Err(AppError::InvalidInput(
            "Query did not return a result set".into(),
        ));
    }

    let mut last_emit = Instant::now();
    let mut processed: u64 = 0;
    let mut cancelled = false;

    let mut maybe_emit = |rows: u64, force: bool, done: bool, cancelled_now: bool| {
        if force
            || rows.is_multiple_of(PROGRESS_ROW_STEP)
            || last_emit.elapsed() >= PROGRESS_INTERVAL
        {
            last_emit = Instant::now();
            progress_cb(TransferProgress {
                task_id: task_id.to_string(),
                direction: "export".into(),
                processed_rows: rows,
                total_rows,
                bytes_processed: file_size_or_zero(output_path),
                current_item: table_name_for_sql.map(ToOwned::to_owned),
                done,
                cancelled: cancelled_now,
                error: None,
            });
        }
    };

    match options.format {
        ExportFormat::Csv => {
            let file = File::create(output_path)?;
            let mut bw = BufWriter::new(file);
            if options.csv_bom {
                bw.write_all(&[0xEF, 0xBB, 0xBF])?;
            }
            let delim = parse_csv_delimiter(&options.csv_delimiter);
            let mut writer = csv::WriterBuilder::new()
                .delimiter(delim)
                .from_writer(bw);
            if options.include_header {
                writer
                    .write_record(&col_names)
                    .map_err(|e| AppError::Storage(format!("CSV write error: {e}")))?;
            }
            while let Some(row) = query_result
                .next()
                .await
                .map_err(|e| AppError::Driver(format!("Failed reading row: {e}")))?
            {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let raw = row.unwrap();
                let record: Vec<String> = raw
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let ev = mysql_value_to_export_val(v, &col_specs[i]);
                        export_val_to_csv_field(&ev, &options.null_string)
                    })
                    .collect();
                writer
                    .write_record(&record)
                    .map_err(|e| AppError::Storage(format!("CSV write error: {e}")))?;
                processed += 1;
                maybe_emit(processed, false, false, false);
            }
            writer
                .flush()
                .map_err(|e| AppError::Storage(format!("CSV flush error: {e}")))?;
        }
        ExportFormat::Json | ExportFormat::Ndjson => {
            let file = File::create(output_path)?;
            let mut bw = BufWriter::new(file);
            let is_ndjson = options.format == ExportFormat::Ndjson;
            let pretty = options.json_pretty && !is_ndjson;
            if !is_ndjson {
                bw.write_all(b"[")?;
                if pretty {
                    bw.write_all(b"\n")?;
                }
            }
            while let Some(row) = query_result
                .next()
                .await
                .map_err(|e| AppError::Driver(format!("Failed reading row: {e}")))?
            {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                if !is_ndjson && processed > 0 {
                    bw.write_all(if pretty { b",\n" } else { b"," })?;
                }
                let raw = row.unwrap();
                let mut map = serde_json::Map::with_capacity(col_specs.len());
                for (i, v) in raw.into_iter().enumerate() {
                    let ev = mysql_value_to_export_val(v, &col_specs[i]);
                    map.insert(col_names[i].clone(), export_val_to_json_value(&ev));
                }
                let obj = serde_json::Value::Object(map);
                if pretty {
                    let s = serde_json::to_string_pretty(&obj)
                        .map_err(|e| AppError::Storage(format!("JSON serialize error: {e}")))?;
                    bw.write_all(s.as_bytes())?;
                } else {
                    serde_json::to_writer(&mut bw, &obj)
                        .map_err(|e| AppError::Storage(format!("JSON serialize error: {e}")))?;
                    if is_ndjson {
                        bw.write_all(b"\n")?;
                    }
                }
                processed += 1;
                maybe_emit(processed, false, false, false);
            }
            if !is_ndjson {
                if pretty && processed > 0 {
                    bw.write_all(b"\n")?;
                }
                bw.write_all(b"]\n")?;
            }
            bw.flush()?;
        }
        ExportFormat::Xlsx => {
            let mut workbook = Workbook::new();
            let sheet = workbook.add_worksheet();
            let header_fmt = Format::new().set_bold();
            let mut row_idx: u32 = 0;
            if options.include_header {
                for (c_idx, name) in col_names.iter().enumerate() {
                    sheet
                        .write_string_with_format(row_idx, c_idx as u16, name, &header_fmt)
                        .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                }
                row_idx += 1;
            }
            while let Some(row) = query_result
                .next()
                .await
                .map_err(|e| AppError::Driver(format!("Failed reading row: {e}")))?
            {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                if row_idx >= 1_048_575 {
                    break;
                }
                let raw = row.unwrap();
                for (c_idx, v) in raw.into_iter().enumerate() {
                    let ev = mysql_value_to_export_val(v, &col_specs[c_idx]);
                    match ev {
                        ExportVal::Null => {}
                        ExportVal::Float(n) if n.is_finite() => {
                            sheet
                                .write_number(row_idx, c_idx as u16, n)
                                .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                        }
                        ExportVal::Int(s) => {
                            if let Ok(n) = s.parse::<i128>() {
                                if (-JS_MAX_SAFE_INT..=JS_MAX_SAFE_INT).contains(&n) {
                                    sheet
                                        .write_number(row_idx, c_idx as u16, n as f64)
                                        .map_err(|e| {
                                            AppError::Storage(format!("XLSX write error: {e}"))
                                        })?;
                                    continue;
                                }
                            }
                            sheet
                                .write_string(row_idx, c_idx as u16, &s)
                                .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                        }
                        ExportVal::Decimal(s) | ExportVal::Text(s) | ExportVal::DateTime(s) => {
                            sheet
                                .write_string(row_idx, c_idx as u16, &s)
                                .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                        }
                        ExportVal::Float(n) => {
                            sheet
                                .write_string(row_idx, c_idx as u16, n.to_string())
                                .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                        }
                        ExportVal::Binary(bytes) => {
                            sheet
                                .write_string(
                                    row_idx,
                                    c_idx as u16,
                                    format!("0x{}", hex::encode(bytes)),
                                )
                                .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                        }
                    }
                }
                row_idx += 1;
                processed += 1;
                maybe_emit(processed, false, false, false);
            }
            let out_buf = output_path.to_path_buf();
            tokio::task::spawn_blocking(move || {
                workbook
                    .save(&out_buf)
                    .map_err(|e| AppError::Storage(format!("XLSX save error: {e}")))
            })
            .await
            .map_err(|e| AppError::Storage(format!("XLSX save task failed: {e}")))??;
        }
        ExportFormat::Sql => {
            return Err(AppError::InvalidInput(
                "SQL format should use write_sql_table_dump".into(),
            ));
        }
    }

    let _ = query_result.drop_result().await;
    Ok((processed, cancelled))
}

#[allow(clippy::too_many_arguments)]
async fn write_sql_table_dump<W, F>(
    conn: &mut mysql_async::Conn,
    pool: &Pool,
    writer: &mut CountingWriter<W>,
    database: &str,
    table: &str,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
    options: &ExportOptions,
    task_id: &str,
    cancel_flag: &AtomicBool,
    progress_cb: &mut F,
) -> Result<(u64, bool), AppError>
where
    W: Write,
    F: FnMut(TransferProgress),
{
    let tbl_q = quote_mysql_ident(table)?;
    let qualified = format!("{}.{}", quote_mysql_ident(database)?, tbl_q);
    writeln!(writer, "\n-- ----------------------------")?;
    writeln!(writer, "-- Table: {tbl_q}")?;
    writeln!(writer, "-- ----------------------------")?;

    if options.include_ddl {
        if options.drop_table {
            writeln!(writer, "DROP TABLE IF EXISTS {tbl_q};")?;
        }
        let ddl = get_table_ddl(pool, database, table).await?;
        writeln!(writer, "{ddl}\n")?;
    }

    if !options.include_data {
        return Ok((0, false));
    }

    let (where_sql, where_params) = build_filter_clause(filters)?;
    let order_sql = build_order_clause(sort)?;
    let select_sql = format!("SELECT * FROM {qualified}{where_sql}{order_sql}");
    let batch_size = options.batch_size.clamp(1, 2000);

    if where_params.is_empty() {
        let qr = conn
            .query_iter(select_sql)
            .await
            .map_err(|e| AppError::Driver(format!("Export query failed: {e}")))?;
        drain_sql_dump_result(
            qr,
            writer,
            &tbl_q,
            table,
            batch_size,
            task_id,
            cancel_flag,
            progress_cb,
        )
        .await
    } else {
        let qr = conn
            .exec_iter(select_sql, Params::Positional(where_params))
            .await
            .map_err(|e| AppError::Driver(format!("Export query failed: {e}")))?;
        drain_sql_dump_result(
            qr,
            writer,
            &tbl_q,
            table,
            batch_size,
            task_id,
            cancel_flag,
            progress_cb,
        )
        .await
    }
}

#[allow(clippy::too_many_arguments)]
async fn drain_sql_dump_result<P, W, F>(
    mut query_result: mysql_async::QueryResult<'_, '_, P>,
    writer: &mut CountingWriter<W>,
    tbl_q: &str,
    table: &str,
    batch_size: usize,
    task_id: &str,
    cancel_flag: &AtomicBool,
    progress_cb: &mut F,
) -> Result<(u64, bool), AppError>
where
    P: mysql_async::prelude::Protocol,
    W: Write,
    F: FnMut(TransferProgress),
{
    let col_specs: Vec<Column> = query_result.columns_ref().to_vec();
    let quoted_cols: Vec<String> = col_specs
        .iter()
        .map(|c| quote_mysql_ident(&c.name_str()))
        .collect::<Result<Vec<_>, _>>()?;
    let col_list = quoted_cols.join(", ");

    let mut batch: Vec<String> = Vec::with_capacity(batch_size);
    let mut processed: u64 = 0;
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    while let Some(row) = query_result
        .next()
        .await
        .map_err(|e| AppError::Driver(format!("Failed reading row: {e}")))?
    {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let raw = row.unwrap();
        let literals: Vec<String> = raw
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let ev = mysql_value_to_export_val(v, &col_specs[i]);
                format_sql_literal(&ev)
            })
            .collect();
        batch.push(format!("({})", literals.join(", ")));
        processed += 1;

        if batch.len() >= batch_size {
            writeln!(
                writer,
                "INSERT INTO {tbl_q} ({col_list}) VALUES\n  {};",
                batch.join(",\n  ")
            )?;
            batch.clear();
        }

        if processed.is_multiple_of(PROGRESS_ROW_STEP) || last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            progress_cb(TransferProgress {
                task_id: task_id.to_string(),
                direction: "export".into(),
                processed_rows: processed,
                total_rows: None,
                bytes_processed: writer.bytes_written(),
                current_item: Some(table.to_string()),
                done: false,
                cancelled: false,
                error: None,
            });
        }
    }

    if !batch.is_empty() && !cancelled {
        writeln!(
            writer,
            "INSERT INTO {tbl_q} ({col_list}) VALUES\n  {};",
            batch.join(",\n  ")
        )?;
    }
    let _ = query_result.drop_result().await;
    Ok((processed, cancelled))
}

#[allow(clippy::too_many_arguments)]
pub async fn export_table<F>(
    pool: &Pool,
    read_only: bool,
    database: &str,
    table: &str,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
    options: &ExportOptions,
    output_path: &Path,
    task_id: &str,
    cancel_flag: &AtomicBool,
    mut progress_cb: F,
) -> Result<TransferResult, AppError>
where
    F: FnMut(TransferProgress),
{
    validate_output_path(output_path)?;
    let started = Instant::now();
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    if read_only {
        let _ = conn.query_drop("SET SESSION TRANSACTION READ ONLY").await;
    }

    let (processed_rows, cancelled) = if options.format == ExportFormat::Sql {
        let file = File::create(output_path)?;
        let mut bw = CountingWriter::new(BufWriter::new(file));
        writeln!(bw, "-- DbCat SQL Dump")?;
        writeln!(bw, "-- Database: {}", quote_mysql_ident(database)?)?;
        if options.disable_fk_checks {
            writeln!(bw, "SET FOREIGN_KEY_CHECKS = 0;")?;
        }
        let (rows, cxl) = write_sql_table_dump(
            &mut conn,
            pool,
            &mut bw,
            database,
            table,
            filters,
            sort,
            options,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?;
        if options.disable_fk_checks {
            writeln!(bw, "\nSET FOREIGN_KEY_CHECKS = 1;")?;
        }
        bw.flush()?;
        (rows, cxl)
    } else {
        let qualified = format!(
            "{}.{}",
            quote_mysql_ident(database)?,
            quote_mysql_ident(table)?
        );
        let (where_sql, where_params) = build_filter_clause(filters)?;
        let order_sql = build_order_clause(sort)?;
        let sql = format!("SELECT * FROM {qualified}{where_sql}{order_sql}");
        if where_params.is_empty() {
            let qr = conn
                .query_iter(sql)
                .await
                .map_err(|e| AppError::Driver(format!("Export query failed: {e}")))?;
            stream_result_to_file(
                qr,
                Some(table),
                options,
                output_path,
                task_id,
                None,
                cancel_flag,
                &mut progress_cb,
            )
            .await?
        } else {
            let qr = conn
                .exec_iter(sql, Params::Positional(where_params))
                .await
                .map_err(|e| AppError::Driver(format!("Export query failed: {e}")))?;
            stream_result_to_file(
                qr,
                Some(table),
                options,
                output_path,
                task_id,
                None,
                cancel_flag,
                &mut progress_cb,
            )
            .await?
        }
    };

    let bytes_written = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows,
        total_rows: Some(processed_rows),
        bytes_processed: bytes_written,
        current_item: Some(table.to_string()),
        done: true,
        cancelled,
        error: None,
    });

    Ok(TransferResult {
        processed_rows,
        bytes_written,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn export_query<F>(
    pool: &Pool,
    read_only: bool,
    database: Option<&str>,
    sql: &str,
    options: &ExportOptions,
    output_path: &Path,
    task_id: &str,
    cancel_flag: &AtomicBool,
    mut progress_cb: F,
) -> Result<TransferResult, AppError>
where
    F: FnMut(TransferProgress),
{
    if options.format == ExportFormat::Sql {
        return Err(AppError::InvalidInput(
            "SQL dump format is only supported for table/database exports".into(),
        ));
    }
    validate_output_path(output_path)?;
    let stmts = split_sql_statements(sql);
    if stmts.len() != 1 {
        return Err(AppError::InvalidInput(
            "Query export requires exactly one SQL statement".into(),
        ));
    }
    let stmt = &stmts[0];
    if read_only && !is_read_only_statement(stmt) {
        return Err(AppError::InvalidInput(
            "Read-only connection cannot export non-read statements".into(),
        ));
    }

    let started = Instant::now();
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    if read_only {
        let _ = conn.query_drop("SET SESSION TRANSACTION READ ONLY").await;
    }
    if let Some(db) = database.filter(|d| !d.trim().is_empty()) {
        let use_sql = format!("USE {}", quote_mysql_ident(db.trim())?);
        conn.query_drop(use_sql)
            .await
            .map_err(|e| AppError::Driver(format!("Failed selecting database: {e}")))?;
    }

    let qr = conn
        .query_iter(stmt)
        .await
        .map_err(|e| AppError::Driver(format!("Export query failed: {e}")))?;
    let (processed_rows, cancelled) = stream_result_to_file(
        qr,
        None,
        options,
        output_path,
        task_id,
        None,
        cancel_flag,
        &mut progress_cb,
    )
    .await?;

    let bytes_written = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows,
        total_rows: Some(processed_rows),
        bytes_processed: bytes_written,
        current_item: None,
        done: true,
        cancelled,
        error: None,
    });

    Ok(TransferResult {
        processed_rows,
        bytes_written,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn export_database_sql<F>(
    pool: &Pool,
    read_only: bool,
    database: &str,
    tables: &[String],
    options: &ExportOptions,
    output_path: &Path,
    task_id: &str,
    cancel_flag: &AtomicBool,
    mut progress_cb: F,
) -> Result<TransferResult, AppError>
where
    F: FnMut(TransferProgress),
{
    validate_output_path(output_path)?;
    let started = Instant::now();
    let target_tables: Vec<String> = if tables.is_empty() {
        let objs = crate::driver::mysql::list_database_objects(pool, database).await?;
        objs.tables.into_iter().map(|t| t.name).collect()
    } else {
        tables.to_vec()
    };

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    if read_only {
        let _ = conn.query_drop("SET SESSION TRANSACTION READ ONLY").await;
    }

    let file = File::create(output_path)?;
    let mut bw = CountingWriter::new(BufWriter::new(file));
    writeln!(bw, "-- DbCat Database SQL Dump")?;
    writeln!(bw, "-- Database: {}", quote_mysql_ident(database)?)?;
    if options.disable_fk_checks {
        writeln!(bw, "SET FOREIGN_KEY_CHECKS = 0;")?;
    }

    let mut total_processed: u64 = 0;
    let mut cancelled = false;
    for tbl in &target_tables {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let (rows, cxl) = write_sql_table_dump(
            &mut conn,
            pool,
            &mut bw,
            database,
            tbl,
            &[],
            None,
            options,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?;
        total_processed += rows;
        if cxl {
            cancelled = true;
            break;
        }
    }

    if options.disable_fk_checks {
        writeln!(bw, "\nSET FOREIGN_KEY_CHECKS = 1;")?;
    }
    bw.flush()?;

    let bytes_written = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows: total_processed,
        total_rows: Some(total_processed),
        bytes_processed: bytes_written,
        current_item: None,
        done: true,
        cancelled,
        error: None,
    });

    Ok(TransferResult {
        processed_rows: total_processed,
        bytes_written,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

fn calamine_cell_to_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{f:.0}")
            } else {
                f.to_string()
            }
        }
        Data::Bool(b) => if *b { "1" } else { "0" }.into(),
        Data::DateTime(dt) => dt.to_string(),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("{e:?}"),
    }
}

fn json_val_to_cell_str(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(b) => Some(if *b { "1" } else { "0" }.into()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

type ParsedJsonRows = (Vec<String>, Vec<Vec<Option<String>>>);

fn read_json_records(path: &Path, limit: Option<usize>) -> Result<ParsedJsonRows, AppError> {
    let mut file = File::open(path)?;
    let mut first_non_ws = None;
    let mut probe = [0u8; 256];
    let n = file.read(&mut probe)?;
    for &b in &probe[..n] {
        if !b.is_ascii_whitespace() {
            first_non_ws = Some(b);
            break;
        }
    }

    let mut columns: Vec<String> = Vec::new();
    let mut col_pos: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();

    let push_obj = |obj: &serde_json::Map<String, serde_json::Value>,
                    columns: &mut Vec<String>,
                    col_pos: &mut HashMap<String, usize>,
                    rows: &mut Vec<Vec<Option<String>>>| {
        for key in obj.keys() {
            if !col_pos.contains_key(key) {
                col_pos.insert(key.clone(), columns.len());
                columns.push(key.clone());
            }
        }
        let mut row = vec![None; columns.len()];
        for (k, v) in obj {
            if let Some(&idx) = col_pos.get(k) {
                row[idx] = json_val_to_cell_str(v);
            }
        }
        rows.push(row);
    };

    if first_non_ws == Some(b'[') {
        let reader = BufReader::new(File::open(path)?);
        let parsed: serde_json::Value = serde_json::from_reader(reader)
            .map_err(|e| AppError::InvalidInput(format!("Invalid JSON array: {e}")))?;
        let arr = parsed
            .as_array()
            .ok_or_else(|| AppError::InvalidInput("JSON root must be an array of objects".into()))?;
        for item in arr {
            if let Some(obj) = item.as_object() {
                push_obj(obj, &mut columns, &mut col_pos, &mut rows);
                if limit.map(|l| rows.len() >= l).unwrap_or(false) {
                    break;
                }
            }
        }
    } else {
        // NDJSON line-by-line
        let reader = BufReader::new(File::open(path)?);
        for line_res in reader.lines() {
            let line = line_res?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|e| AppError::InvalidInput(format!("Invalid NDJSON line: {e}")))?;
            if let Some(obj) = val.as_object() {
                push_obj(obj, &mut columns, &mut col_pos, &mut rows);
                if limit.map(|l| rows.len() >= l).unwrap_or(false) {
                    break;
                }
            }
        }
    }

    // Normalize row widths when later objects introduce extra keys
    let width = columns.len();
    for r in &mut rows {
        if r.len() < width {
            r.resize(width, None);
        }
    }

    Ok((columns, rows))
}

pub fn preview_import_file(
    path: &Path,
    format: ImportFormat,
    csv_delimiter: &str,
    has_header: bool,
    sheet_name: Option<&str>,
) -> Result<ImportPreview, AppError> {
    let file_size_bytes = fs::metadata(path)?.len();
    match format {
        ImportFormat::Csv => {
            let delim = parse_csv_delimiter(csv_delimiter);
            let mut rdr = csv::ReaderBuilder::new()
                .delimiter(delim)
                .has_headers(false)
                .from_path(path)
                .map_err(|e| AppError::InvalidInput(format!("Failed to open CSV: {e}")))?;
            let mut iter = rdr.records();
            let mut columns = Vec::new();
            let mut sample_rows = Vec::new();

            if let Some(first_res) = iter.next() {
                let rec = first_res
                    .map_err(|e| AppError::InvalidInput(format!("CSV parse error: {e}")))?;
                if has_header {
                    columns = rec
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            if i == 0 {
                                s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string()
                            } else {
                                s.to_string()
                            }
                        })
                        .collect();
                } else {
                    columns = (0..rec.len()).map(|i| format!("col_{}", i + 1)).collect();
                    sample_rows.push(
                        rec.iter()
                            .enumerate()
                            .map(|(i, s)| {
                                if i == 0 {
                                    s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string()
                                } else {
                                    s.to_string()
                                }
                            })
                            .collect(),
                    );
                }
            }

            for rec_res in iter {
                if sample_rows.len() >= PREVIEW_MAX_ROWS {
                    break;
                }
                let rec = rec_res
                    .map_err(|e| AppError::InvalidInput(format!("CSV parse error: {e}")))?;
                sample_rows.push(rec.iter().map(|s| s.to_string()).collect());
            }

            Ok(ImportPreview {
                columns,
                sample_rows,
                sheet_names: Vec::new(),
                file_size_bytes,
            })
        }
        ImportFormat::Json => {
            let (columns, rows) = read_json_records(path, Some(PREVIEW_MAX_ROWS))?;
            let sample_rows = rows
                .into_iter()
                .map(|r| r.into_iter().map(|c| c.unwrap_or_default()).collect())
                .collect();
            Ok(ImportPreview {
                columns,
                sample_rows,
                sheet_names: Vec::new(),
                file_size_bytes,
            })
        }
        ImportFormat::Xlsx => {
            let mut wb = open_workbook_auto(path)
                .map_err(|e| AppError::InvalidInput(format!("Failed to open workbook: {e}")))?;
            let sheet_names = wb.sheet_names();
            let chosen = sheet_name
                .filter(|s| !s.is_empty())
                .or_else(|| sheet_names.first().map(String::as_str))
                .ok_or_else(|| AppError::InvalidInput("Workbook has no sheets".into()))?
                .to_string();

            let range = wb
                .worksheet_range(&chosen)
                .map_err(|e| AppError::InvalidInput(format!("Failed to read sheet '{chosen}': {e}")))?;

            let mut iter = range.rows();
            let mut columns = Vec::new();
            let mut sample_rows = Vec::new();

            if let Some(first_row) = iter.next() {
                if has_header {
                    columns = first_row.iter().map(calamine_cell_to_string).collect();
                } else {
                    columns = (0..first_row.len())
                        .map(|i| format!("col_{}", i + 1))
                        .collect();
                    sample_rows.push(first_row.iter().map(calamine_cell_to_string).collect());
                }
            }

            for r in iter {
                if sample_rows.len() >= PREVIEW_MAX_ROWS {
                    break;
                }
                sample_rows.push(r.iter().map(calamine_cell_to_string).collect());
            }

            Ok(ImportPreview {
                columns,
                sample_rows,
                sheet_names,
                file_size_bytes,
            })
        }
    }
}

fn str_to_mysql_value(raw: Option<String>, empty_as_null: bool) -> Value {
    match raw {
        None => Value::NULL,
        Some(s) if empty_as_null && s.is_empty() => Value::NULL,
        Some(s) => Value::Bytes(s.into_bytes()),
    }
}

pub(crate) type ImportBatchMsg = Result<Vec<Vec<Option<String>>>, AppError>;

pub(crate) fn stream_import_batches(
    input: &ImportTableInput,
    batch_size: usize,
    cancel_flag: &AtomicBool,
    tx: &tokio::sync::mpsc::Sender<ImportBatchMsg>,
) -> Option<u64> {
    let path = Path::new(&input.file_path);
    let mut batch: Vec<Vec<Option<String>>> = Vec::with_capacity(batch_size);

    let flush = |b: &mut Vec<Vec<Option<String>>>| -> bool {
        if b.is_empty() {
            return true;
        }
        let chunk = std::mem::take(b);
        tx.blocking_send(Ok(chunk)).is_ok()
    };

    match input.format {
        ImportFormat::Csv => {
            let delim = parse_csv_delimiter(&input.csv_delimiter);
            let mut rdr = match csv::ReaderBuilder::new()
                .delimiter(delim)
                .has_headers(false)
                .from_path(path)
            {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.blocking_send(Err(AppError::InvalidInput(format!(
                        "Failed to open CSV: {e}"
                    ))));
                    return None;
                }
            };
            let mut iter = rdr.records();
            let mut is_first_row = true;
            if input.has_header {
                if let Some(Err(e)) = iter.next() {
                    let _ = tx.blocking_send(Err(AppError::InvalidInput(format!(
                        "CSV parse error: {e}"
                    ))));
                    return None;
                }
                is_first_row = false;
            }
            for rec_res in iter {
                if cancel_flag.load(Ordering::Relaxed) {
                    return None;
                }
                let rec = match rec_res {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx.blocking_send(Err(AppError::InvalidInput(format!(
                            "CSV parse error: {e}"
                        ))));
                        return None;
                    }
                };
                let row: Vec<Option<String>> = rec
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let val = if is_first_row && i == 0 {
                            s.strip_prefix('\u{FEFF}').unwrap_or(s)
                        } else {
                            s
                        };
                        Some(val.to_string())
                    })
                    .collect();
                is_first_row = false;
                batch.push(row);
                if batch.len() >= batch_size && !flush(&mut batch) {
                    return None;
                }
            }
            let _ = flush(&mut batch);
            None
        }
        ImportFormat::Json => {
            // Stream NDJSON line-by-line; JSON arrays chunk after parsing.
            let mut probe = [0u8; 256];
            let first_non_ws = File::open(path).ok().and_then(|mut f| {
                let n = f.read(&mut probe).ok()?;
                probe[..n]
                    .iter()
                    .copied()
                    .find(|b| !b.is_ascii_whitespace())
            });
            if first_non_ws == Some(b'[') {
                match read_json_records(path, None) {
                    Ok((_cols, rows)) => {
                        let total = rows.len() as u64;
                        for r in rows {
                            if cancel_flag.load(Ordering::Relaxed) {
                                return Some(total);
                            }
                            batch.push(r);
                            if batch.len() >= batch_size && !flush(&mut batch) {
                                return Some(total);
                            }
                        }
                        let _ = flush(&mut batch);
                        Some(total)
                    }
                    Err(e) => {
                        let _ = tx.blocking_send(Err(e));
                        None
                    }
                }
            } else {
                let file = match File::open(path) {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = tx.blocking_send(Err(e.into()));
                        return None;
                    }
                };
                let reader = BufReader::new(file);
                let mut col_pos: HashMap<String, usize> = HashMap::new();
                let mut width: usize = 0;
                for line_res in reader.lines() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return None;
                    }
                    let line = match line_res {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = tx.blocking_send(Err(e.into()));
                            return None;
                        }
                    };
                    let trimmed = line.trim().strip_prefix('\u{FEFF}').unwrap_or(line.trim());
                    if trimmed.is_empty() {
                        continue;
                    }
                    let val: serde_json::Value = match serde_json::from_str(trimmed) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = tx.blocking_send(Err(AppError::InvalidInput(format!(
                                "Invalid NDJSON line: {e}"
                            ))));
                            return None;
                        }
                    };
                    if let Some(obj) = val.as_object() {
                        for key in obj.keys() {
                            if !col_pos.contains_key(key) {
                                col_pos.insert(key.clone(), width);
                                width += 1;
                            }
                        }
                        let mut row = vec![None; width];
                        for (k, v) in obj {
                            if let Some(&idx) = col_pos.get(k) {
                                row[idx] = json_val_to_cell_str(v);
                            }
                        }
                        batch.push(row);
                        if batch.len() >= batch_size && !flush(&mut batch) {
                            return None;
                        }
                    }
                }
                let _ = flush(&mut batch);
                None
            }
        }
        ImportFormat::Xlsx => {
            let mut wb = match open_workbook_auto(path) {
                Ok(w) => w,
                Err(e) => {
                    let _ = tx.blocking_send(Err(AppError::InvalidInput(format!(
                        "Failed to open workbook: {e}"
                    ))));
                    return None;
                }
            };
            let sheets = wb.sheet_names();
            let chosen = match input
                .sheet_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| sheets.first().map(String::as_str))
            {
                Some(s) => s.to_string(),
                None => {
                    let _ = tx.blocking_send(Err(AppError::InvalidInput(
                        "Workbook has no sheets".into(),
                    )));
                    return None;
                }
            };
            let range = match wb.worksheet_range(&chosen) {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.blocking_send(Err(AppError::InvalidInput(format!(
                        "Failed to read sheet '{chosen}': {e}"
                    ))));
                    return None;
                }
            };
            let total_height = range.height() as u64;
            let total = if input.has_header {
                total_height.saturating_sub(1)
            } else {
                total_height
            };
            let mut iter = range.rows();
            if input.has_header {
                let _ = iter.next();
            }
            for r in iter {
                if cancel_flag.load(Ordering::Relaxed) {
                    return Some(total);
                }
                let row: Vec<Option<String>> = r
                    .iter()
                    .map(|c| {
                        if matches!(c, Data::Empty) {
                            None
                        } else {
                            Some(calamine_cell_to_string(c))
                        }
                    })
                    .collect();
                batch.push(row);
                if batch.len() >= batch_size && !flush(&mut batch) {
                    return Some(total);
                }
            }
            let _ = flush(&mut batch);
            Some(total)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn import_table_data<F>(
    pool: &Pool,
    read_only: bool,
    database: &str,
    table: &str,
    input: &ImportTableInput,
    task_id: &str,
    cancel_flag: &Arc<AtomicBool>,
    mut progress_cb: F,
) -> Result<ImportResult, AppError>
where
    F: FnMut(TransferProgress),
{
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot import into a read-only connection".into(),
        ));
    }
    if input.column_mappings.is_empty() {
        return Err(AppError::InvalidInput(
            "At least one column mapping is required".into(),
        ));
    }

    let started = Instant::now();
    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database)?,
        quote_mysql_ident(table)?
    );
    let target_cols: Vec<String> = input
        .column_mappings
        .iter()
        .map(|m| quote_mysql_ident(m.target_column.trim()))
        .collect::<Result<Vec<_>, _>>()?;
    let col_list = target_cols.join(", ");
    let verb = match input.mode {
        ImportMode::Insert => "INSERT",
        ImportMode::InsertIgnore => "INSERT IGNORE",
        ImportMode::Replace => "REPLACE",
    };

    let col_count = input.column_mappings.len();
    // Stay safely below MySQL's 65,535 prepared-statement parameter cap.
    let batch_size = input
        .batch_size
        .clamp(1, 2000)
        .min((60_000 / col_count.max(1)).max(1));

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    if input.truncate_before_import {
        conn.query_drop(format!("TRUNCATE TABLE {qualified}"))
            .await
            .map_err(|e| AppError::Driver(format!("TRUNCATE failed: {e}")))?;
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<ImportBatchMsg>(4);
    let input_clone = input.clone();
    let flag_clone = cancel_flag.clone();
    let producer = tokio::task::spawn_blocking(move || {
        stream_import_batches(&input_clone, batch_size, &flag_clone, &tx)
    });

    let row_ph = format!("({})", vec!["?"; col_count].join(", "));
    let mut inserted_rows: u64 = 0;
    let mut failed_rows: u64 = 0;
    let mut row_cursor: u64 = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    while let Some(batch_msg) = rx.recv().await {
        let chunk = match batch_msg {
            Ok(c) => c,
            Err(e) => {
                drop(rx);
                let _ = producer.await;
                return Err(e);
            }
        };
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let chunk_len = chunk.len();
        let placeholders = vec![row_ph.as_str(); chunk_len].join(", ");
        let sql = format!("{verb} INTO {qualified} ({col_list}) VALUES {placeholders}");
        let mut params = Vec::with_capacity(chunk_len * col_count);
        for row in &chunk {
            for m in &input.column_mappings {
                let raw = row.get(m.source_index).cloned().flatten();
                params.push(str_to_mysql_value(raw, input.empty_as_null));
            }
        }

        let mut db_tx = conn
            .start_transaction(TxOpts::default())
            .await
            .map_err(|e| AppError::Driver(format!("Transaction start failed: {e}")))?;
        let batch_res = db_tx.exec_drop(&sql, Params::Positional(params)).await;

        match batch_res {
            Ok(()) => {
                db_tx
                    .commit()
                    .await
                    .map_err(|e| AppError::Driver(format!("Transaction commit failed: {e}")))?;
                inserted_rows += chunk_len as u64;
            }
            Err(batch_err) => {
                let _ = db_tx.rollback().await;
                if !input.continue_on_error {
                    drop(rx);
                    let _ = producer.await;
                    return Err(AppError::Driver(format!("Import batch failed: {batch_err}")));
                }
                let single_sql = format!("{verb} INTO {qualified} ({col_list}) VALUES {row_ph}");
                for (r_offset, row) in chunk.iter().enumerate() {
                    let row_num = row_cursor + r_offset as u64 + 1;
                    let mut row_params = Vec::with_capacity(col_count);
                    for m in &input.column_mappings {
                        let raw = row.get(m.source_index).cloned().flatten();
                        row_params.push(str_to_mysql_value(raw, input.empty_as_null));
                    }
                    match conn
                        .exec_drop(&single_sql, Params::Positional(row_params))
                        .await
                    {
                        Ok(()) => inserted_rows += 1,
                        Err(row_err) => {
                            failed_rows += 1;
                            if errors.len() < MAX_COLLECTED_ERRORS {
                                errors.push(format!("Row {row_num}: {row_err}"));
                            }
                        }
                    }
                }
            }
        }
        row_cursor += chunk_len as u64;

        let processed = inserted_rows + failed_rows;
        if processed.is_multiple_of(PROGRESS_ROW_STEP) || last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            progress_cb(TransferProgress {
                task_id: task_id.to_string(),
                direction: "import".into(),
                processed_rows: processed,
                total_rows: None,
                bytes_processed: 0,
                current_item: Some(table.to_string()),
                done: false,
                cancelled: false,
                error: None,
            });
        }
    }

    drop(rx);
    let known_total = producer.await.ok().flatten();
    if cancel_flag.load(Ordering::Relaxed) {
        cancelled = true;
    }

    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "import".into(),
        processed_rows: inserted_rows + failed_rows,
        total_rows: known_total.or(Some(inserted_rows + failed_rows)),
        bytes_processed: 0,
        current_item: Some(table.to_string()),
        done: true,
        cancelled,
        error: None,
    });

    Ok(ImportResult {
        inserted_rows,
        failed_rows,
        cancelled,
        errors,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Streaming SQL script splitter supporting quotes, backticks, comments, and `DELIMITER`.
pub struct StreamingSqlSplitter {
    delimiter: String,
    hash_comments: bool,
    backslash_escapes: bool,
    buf: String,
    has_code: bool,
    in_single: bool,
    in_double: bool,
    in_backtick: bool,
    in_block_comment: bool,
    prev_escape: bool,
    dollar_tag: Option<Vec<u8>>,
}

impl Default for StreamingSqlSplitter {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingSqlSplitter {
    pub fn new() -> Self {
        Self::with_hash_comments(true)
    }

    pub fn with_hash_comments(hash_comments: bool) -> Self {
        Self {
            delimiter: ";".into(),
            hash_comments,
            backslash_escapes: hash_comments,
            buf: String::new(),
            has_code: false,
            in_single: false,
            in_double: false,
            in_backtick: false,
            in_block_comment: false,
            prev_escape: false,
            dollar_tag: None,
        }
    }

    fn match_dollar_tag(bytes: &[u8], pos: usize) -> Option<Vec<u8>> {
        if bytes.get(pos).copied() != Some(b'$') {
            return None;
        }
        let mut j = pos + 1;
        if bytes.get(j).copied() == Some(b'$') {
            return Some(b"$$".to_vec());
        }
        if bytes
            .get(j)
            .map(|b| b.is_ascii_alphabetic() || *b == b'_')
            .unwrap_or(false)
        {
            j += 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if bytes.get(j).copied() == Some(b'$') {
                return Some(bytes[pos..=j].to_vec());
            }
        }
        None
    }

    pub fn push_line(&mut self, line: &str) -> Result<Vec<String>, AppError> {
        let mut stmts = Vec::new();
        let in_normal = !self.in_single
            && !self.in_double
            && !self.in_backtick
            && !self.in_block_comment
            && self.dollar_tag.is_none();

        if in_normal && !self.has_code {
            let trimmed = line.trim();
            if trimmed.len() > 9 && trimmed[..9].eq_ignore_ascii_case("DELIMITER") {
                let rest = trimmed[9..].trim();
                if !rest.is_empty() && trimmed.as_bytes()[9].is_ascii_whitespace() {
                    self.delimiter = rest.to_string();
                    return Ok(stmts);
                }
            }
        }

        let bytes = line.as_bytes();
        let delim_bytes = self.delimiter.as_bytes().to_vec();
        let mut i = 0;

        while i < bytes.len() {
            let b = bytes[i];
            let next = bytes.get(i + 1).copied();

            if let Some(ref tag) = self.dollar_tag {
                if bytes[i..].starts_with(tag) {
                    let tag_str = std::str::from_utf8(tag).unwrap_or("$$");
                    self.buf.push_str(tag_str);
                    i += tag.len();
                    self.dollar_tag = None;
                } else {
                    self.push_utf8_char(line, &mut i);
                }
                continue;
            }

            if self.in_block_comment {
                if b == b'*' && next == Some(b'/') {
                    self.buf.push_str("*/");
                    self.in_block_comment = false;
                    i += 2;
                } else {
                    self.push_utf8_char(line, &mut i);
                }
                continue;
            }

            if self.in_single || self.in_double {
                let quote = if self.in_single { b'\'' } else { b'"' };
                self.push_utf8_char(line, &mut i);
                if self.backslash_escapes {
                    if self.prev_escape {
                        self.prev_escape = false;
                        continue;
                    }
                    if b == b'\\' {
                        self.prev_escape = true;
                        continue;
                    }
                }
                if b == quote {
                    if bytes.get(i).copied() == Some(quote) {
                        self.push_utf8_char(line, &mut i);
                    } else if self.in_single {
                        self.in_single = false;
                    } else {
                        self.in_double = false;
                    }
                }
                continue;
            }

            if self.in_backtick {
                self.push_utf8_char(line, &mut i);
                if b == b'`' {
                    if bytes.get(i).copied() == Some(b'`') {
                        self.push_utf8_char(line, &mut i);
                    } else {
                        self.in_backtick = false;
                    }
                }
                continue;
            }

            // Line comments
            if (b == b'-' && next == Some(b'-')) || (self.hash_comments && b == b'#') {
                self.buf.push_str(&line[i..]);
                break;
            }
            // Block comment start
            if b == b'/' && next == Some(b'*') {
                self.buf.push_str("/*");
                self.in_block_comment = true;
                i += 2;
                continue;
            }

            // Delimiter match
            if !delim_bytes.is_empty() && bytes[i..].starts_with(&delim_bytes) {
                if self.has_code {
                    let s = self.buf.trim().to_string();
                    if !s.is_empty() {
                        stmts.push(s);
                    }
                }
                self.buf.clear();
                self.has_code = false;
                i += delim_bytes.len();
                continue;
            }

            if b == b'\'' {
                self.in_single = true;
                self.has_code = true;
            } else if b == b'"' {
                self.in_double = true;
                self.has_code = true;
            } else if b == b'`' {
                self.in_backtick = true;
                self.has_code = true;
            } else if b == b'$' {
                if let Some(tag) = Self::match_dollar_tag(bytes, i) {
                    let tag_str = std::str::from_utf8(&tag).unwrap_or("$$");
                    self.buf.push_str(tag_str);
                    i += tag.len();
                    self.dollar_tag = Some(tag);
                    self.has_code = true;
                    continue;
                }
                self.has_code = true;
            } else if !b.is_ascii_whitespace() {
                self.has_code = true;
            }

            self.push_utf8_char(line, &mut i);
        }

        if self.buf.len() > MAX_SQL_STMT_BYTES {
            return Err(AppError::InvalidInput(
                "Single SQL statement exceeds 32 MB limit".into(),
            ));
        }

        Ok(stmts)
    }

    fn push_utf8_char(&mut self, line: &str, i: &mut usize) {
        if let Some(ch) = line[*i..].chars().next() {
            self.buf.push(ch);
            *i += ch.len_utf8();
        } else {
            *i += 1;
        }
    }

    pub fn finish(&mut self) -> Option<String> {
        if self.has_code {
            let s = self.buf.trim().to_string();
            self.buf.clear();
            self.has_code = false;
            if !s.is_empty() {
                return Some(s);
            }
        }
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn import_sql_file<F>(
    pool: &Pool,
    read_only: bool,
    database: Option<&str>,
    file_path: &Path,
    continue_on_error: bool,
    task_id: &str,
    cancel_flag: &AtomicBool,
    mut progress_cb: F,
) -> Result<SqlImportResult, AppError>
where
    F: FnMut(TransferProgress),
{
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot import SQL into a read-only connection".into(),
        ));
    }

    let started = Instant::now();
    let total_bytes = fs::metadata(file_path)?.len();
    let mut reader = BufReader::new(File::open(file_path)?);
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    if let Some(db) = database.filter(|d| !d.trim().is_empty()) {
        conn.query_drop(format!("USE {}", quote_mysql_ident(db.trim())?))
            .await
            .map_err(|e| AppError::Driver(format!("Failed selecting database: {e}")))?;
    }

    let mut splitter = StreamingSqlSplitter::new();
    let mut line = String::new();
    let mut bytes_processed: u64 = 0;
    let mut executed_statements: u64 = 0;
    let mut failed_statements: u64 = 0;
    let mut errors = Vec::new();
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    let mut is_first_line = true;

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        bytes_processed += n as u64;
        let slice = if is_first_line {
            is_first_line = false;
            line.strip_prefix('\u{FEFF}').unwrap_or(&line)
        } else {
            &line
        };
        let stmts = splitter.push_line(slice)?;
        for stmt in stmts {
            match conn.query_drop(&stmt).await {
                Ok(()) => executed_statements += 1,
                Err(e) => {
                    failed_statements += 1;
                    if errors.len() < MAX_COLLECTED_ERRORS {
                        let preview: String = stmt.chars().take(120).collect();
                        errors.push(format!("{preview} -> {e}"));
                    }
                    if !continue_on_error {
                        return Err(AppError::Driver(format!("SQL import failed: {e}")));
                    }
                }
            }
        }
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            progress_cb(TransferProgress {
                task_id: task_id.to_string(),
                direction: "import".into(),
                processed_rows: executed_statements,
                total_rows: Some(total_bytes),
                bytes_processed,
                current_item: None,
                done: false,
                cancelled: false,
                error: None,
            });
        }
    }

    if !cancelled {
        if let Some(last) = splitter.finish() {
            match conn.query_drop(&last).await {
                Ok(()) => executed_statements += 1,
                Err(e) => {
                    failed_statements += 1;
                    if errors.len() < MAX_COLLECTED_ERRORS {
                        errors.push(format!("{e}"));
                    }
                    if !continue_on_error {
                        return Err(AppError::Driver(format!("SQL import failed: {e}")));
                    }
                }
            }
        }
    }

    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "import".into(),
        processed_rows: executed_statements,
        total_rows: Some(total_bytes),
        bytes_processed,
        current_item: None,
        done: true,
        cancelled,
        error: None,
    });

    Ok(SqlImportResult {
        executed_statements,
        failed_statements,
        bytes_processed,
        cancelled,
        errors,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn formats_sql_literals_safely() {
        assert_eq!(format_sql_literal(&ExportVal::Null), "NULL");
        assert_eq!(
            format_sql_literal(&ExportVal::Int("9007199254740993".into())),
            "9007199254740993"
        );
        assert_eq!(
            format_sql_literal(&ExportVal::Decimal("123.4500".into())),
            "123.4500"
        );
        assert_eq!(
            format_sql_literal(&ExportVal::Binary(vec![0xde, 0xad, 0xbe, 0xef])),
            "X'DEADBEEF'"
        );
        assert_eq!(
            format_sql_literal(&ExportVal::Text("it's \\ line\nbreak\0".into())),
            "'it\\'s \\\\ line\\nbreak\\0'"
        );
    }

    #[test]
    fn streaming_sql_splitter_handles_delimiter_and_comments() {
        let script = "\
-- comment; ignored
CREATE TABLE t (id INT);
DELIMITER //
CREATE TRIGGER tr AFTER INSERT ON t
BEGIN
  INSERT INTO log VALUES ('a//b');
END//
DELIMITER ;
SELECT 1;
";
        let mut splitter = StreamingSqlSplitter::new();
        let mut out = Vec::new();
        for line in script.split_inclusive('\n') {
            out.extend(splitter.push_line(line).unwrap());
        }
        if let Some(last) = splitter.finish() {
            out.push(last);
        }
        assert_eq!(out.len(), 3);
        assert!(out[0].contains("CREATE TABLE t"));
        assert!(out[1].contains("CREATE TRIGGER tr"));
        assert_eq!(out[2], "SELECT 1");
    }

    #[test]
    fn streaming_sql_splitter_preserves_utf8_in_block_comments() {
        let mut splitter = StreamingSqlSplitter::new();
        let stmts = splitter
            .push_line("/* 中文注释 */ SELECT '你好';\n")
            .unwrap();
        assert_eq!(stmts.len(), 1);
        assert!(stmts[0].contains("/* 中文注释 */"));
        assert!(stmts[0].contains("你好"));
    }

    #[test]
    fn streaming_sql_splitter_preserves_pg_hash_operators() {
        let mut splitter = StreamingSqlSplitter::with_hash_comments(false);
        let stmts = splitter
            .push_line("SELECT data #>> '{a,b}' FROM t; SELECT 2;\n")
            .unwrap();
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0], "SELECT data #>> '{a,b}' FROM t");
        assert_eq!(stmts[1], "SELECT 2");
    }

    #[test]
    fn streaming_sql_splitter_handles_dollar_quotes() {
        let script = "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;\nSELECT 2;\n";
        let mut splitter = StreamingSqlSplitter::new();
        let mut out = Vec::new();
        for line in script.split_inclusive('\n') {
            out.extend(splitter.push_line(line).unwrap());
        }
        if let Some(last) = splitter.finish() {
            out.push(last);
        }
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("RETURN 1;"));
        assert_eq!(out[1], "SELECT 2");
    }

    #[test]
    fn preview_csv_strips_utf8_bom_header() {
        let dir = std::env::temp_dir().join(format!("dbcat-bom-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let csv_path = dir.join("bom.csv");
        fs::write(&csv_path, "\u{FEFF}id,name\n1,alice\n").unwrap();
        let preview = preview_import_file(&csv_path, ImportFormat::Csv, ",", true, None).unwrap();
        assert_eq!(preview.columns, vec!["id", "name"]);
        assert_eq!(preview.sample_rows[0], vec!["1", "alice"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_csv_and_json_round_trip() {
        let dir = std::env::temp_dir().join(format!("dbcat-transfer-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        let csv_path = dir.join("sample.csv");
        fs::write(&csv_path, "id,name,note\n1,alice,\"a,b\"\n2,bob,hello\n").unwrap();
        let p_csv = preview_import_file(&csv_path, ImportFormat::Csv, ",", true, None).unwrap();
        assert_eq!(p_csv.columns, vec!["id", "name", "note"]);
        assert_eq!(p_csv.sample_rows.len(), 2);
        assert_eq!(p_csv.sample_rows[0][2], "a,b");

        let json_path = dir.join("sample.json");
        fs::write(
            &json_path,
            r#"[{"id":1,"name":"alice"},{"id":2,"name":"bob","extra":"x"}]"#,
        )
        .unwrap();
        let p_json = preview_import_file(&json_path, ImportFormat::Json, ",", true, None).unwrap();
        assert_eq!(p_json.columns, vec!["id", "name", "extra"]);
        assert_eq!(p_json.sample_rows.len(), 2);
        assert_eq!(p_json.sample_rows[1][2], "x");

        let xlsx_path = dir.join("sample.xlsx");
        let mut wb = Workbook::new();
        let sh = wb.add_worksheet();
        sh.write_string(0, 0, "id").unwrap();
        sh.write_string(0, 1, "label").unwrap();
        sh.write_string(1, 0, "9007199254740993").unwrap();
        sh.write_string(1, 1, "你好").unwrap();
        wb.save(&xlsx_path).unwrap();
        let p_xlsx = preview_import_file(&xlsx_path, ImportFormat::Xlsx, ",", true, None).unwrap();
        assert_eq!(p_xlsx.columns, vec!["id", "label"]);
        assert_eq!(p_xlsx.sample_rows[0], vec!["9007199254740993", "你好"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_splitter_preserves_trailing_backslash_without_hash_comments() {
        let mut pg_splitter = StreamingSqlSplitter::with_hash_comments(false);
        let mut out = pg_splitter
            .push_line("INSERT INTO paths(p) VALUES ('C:\\');\n")
            .unwrap();
        out.extend(pg_splitter.push_line("SELECT 2;\n").unwrap());
        out.extend(pg_splitter.finish());
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], "INSERT INTO paths(p) VALUES ('C:\\')");
        assert_eq!(out[1], "SELECT 2");
    }
}
