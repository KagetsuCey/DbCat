use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use rusqlite::types::Value as SqliteValue;
use rust_xlsxwriter::{Format, Workbook};

use crate::driver::clickhouse::{self, ClickHouseHandle};
use crate::driver::mssql::{self, MssqlHandle};
use crate::driver::postgres::{self, PgExportValue, PostgresHandle};
use crate::driver::sql_split::{
    is_read_only_statement, quote_double_ident, quote_mysql_ident,
    split_sql_statements_with_options,
};
use crate::driver::sqlite::{self, SqliteHandle};
use crate::driver::transfer::{
    export_val_to_csv_field, export_val_to_json_value, file_size_or_zero, parse_csv_delimiter,
    stream_import_batches, validate_output_path, CountingWriter, ExportFormat, ExportOptions,
    ExportVal, ImportBatchMsg, ImportMode, ImportResult, ImportTableInput, SqlImportResult,
    StreamingSqlSplitter, TransferProgress, TransferResult, MAX_COLLECTED_ERRORS,
    PROGRESS_INTERVAL, PROGRESS_ROW_STEP,
};
use crate::driver::{CellValue, TableFilter, TableSort};
use crate::error::AppError;

const JS_MAX_SAFE_INT: i128 = 9_007_199_254_740_991;

fn format_pg_sql_literal(val: &ExportVal) -> String {
    match val {
        ExportVal::Null => "NULL".into(),
        ExportVal::Int(s) | ExportVal::Decimal(s) => {
            if !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
            {
                s.clone()
            } else {
                format!("'{}'", s.replace('\'', "''"))
            }
        }
        ExportVal::Float(n) => {
            if n.is_finite() {
                n.to_string()
            } else {
                "NULL".into()
            }
        }
        ExportVal::Binary(bytes) => format!("'\\x{}'::bytea", hex::encode(bytes)),
        ExportVal::Text(s) | ExportVal::DateTime(s) => {
            let escaped = s
                .replace('\\', "\\\\")
                .replace('\'', "''")
                .replace('\n', "\\n")
                .replace('\r', "\\r");
            if s.contains('\\') || s.contains('\n') || s.contains('\r') {
                format!("E'{escaped}'")
            } else {
                format!("'{}'", s.replace('\'', "''"))
            }
        }
    }
}

fn format_sqlite_sql_literal(val: &ExportVal) -> String {
    match val {
        ExportVal::Null => "NULL".into(),
        ExportVal::Int(s) | ExportVal::Decimal(s) => {
            if !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
            {
                s.clone()
            } else {
                format!("'{}'", s.replace('\'', "''"))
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
        ExportVal::Text(s) | ExportVal::DateTime(s) => format!("'{}'", s.replace('\'', "''")),
    }
}

#[allow(clippy::too_many_arguments)]
async fn write_export_rows_async<F>(
    col_names: &[String],
    rows: Vec<Vec<ExportVal>>,
    options: &ExportOptions,
    output_path: &Path,
    task_id: &str,
    current_item: Option<&str>,
    cancel_flag: &AtomicBool,
    progress_cb: &mut F,
) -> Result<(u64, bool), AppError>
where
    F: FnMut(TransferProgress),
{
    let mut processed = 0u64;
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    let mut maybe_emit = |count: u64| {
        if count.is_multiple_of(PROGRESS_ROW_STEP) || last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            progress_cb(TransferProgress {
                task_id: task_id.to_string(),
                direction: "export".into(),
                processed_rows: count,
                total_rows: None,
                bytes_processed: file_size_or_zero(output_path),
                current_item: current_item.map(ToOwned::to_owned),
                done: false,
                cancelled: false,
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
                    .write_record(col_names)
                    .map_err(|e| AppError::Storage(format!("CSV write error: {e}")))?;
            }
            for row in rows {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let rec: Vec<String> = row
                    .iter()
                    .map(|v| export_val_to_csv_field(v, &options.null_string))
                    .collect();
                writer
                    .write_record(&rec)
                    .map_err(|e| AppError::Storage(format!("CSV write error: {e}")))?;
                processed += 1;
                maybe_emit(processed);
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
            for row in rows {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                if !is_ndjson && processed > 0 {
                    bw.write_all(if pretty { b",\n" } else { b"," })?;
                }
                let mut map = serde_json::Map::with_capacity(col_names.len());
                for (i, val) in row.iter().enumerate() {
                    if let Some(name) = col_names.get(i) {
                        map.insert(name.clone(), export_val_to_json_value(val));
                    }
                }
                let obj = serde_json::Value::Object(map);
                if pretty {
                    let s = serde_json::to_string_pretty(&obj)
                        .map_err(|e| AppError::Storage(format!("JSON error: {e}")))?;
                    bw.write_all(s.as_bytes())?;
                } else {
                    serde_json::to_writer(&mut bw, &obj)
                        .map_err(|e| AppError::Storage(format!("JSON error: {e}")))?;
                    if is_ndjson {
                        bw.write_all(b"\n")?;
                    }
                }
                processed += 1;
                maybe_emit(processed);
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
            let mut wb = Workbook::new();
            let sheet = wb.add_worksheet();
            let header_fmt = Format::new().set_bold();
            let mut r_idx: u32 = 0;
            if options.include_header {
                for (c_idx, name) in col_names.iter().enumerate() {
                    sheet
                        .write_string_with_format(r_idx, c_idx as u16, name, &header_fmt)
                        .map_err(|e| AppError::Storage(format!("XLSX write error: {e}")))?;
                }
                r_idx += 1;
            }
            for row in rows {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                if r_idx >= 1_048_575 {
                    break;
                }
                for (c_idx, val) in row.iter().enumerate() {
                    match val {
                        ExportVal::Null => {}
                        ExportVal::Float(n) if n.is_finite() => {
                            sheet
                                .write_number(r_idx, c_idx as u16, *n)
                                .map_err(|e| AppError::Storage(format!("XLSX error: {e}")))?;
                        }
                        ExportVal::Int(s) => {
                            if let Ok(n) = s.parse::<i128>() {
                                if (-JS_MAX_SAFE_INT..=JS_MAX_SAFE_INT).contains(&n) {
                                    sheet
                                        .write_number(r_idx, c_idx as u16, n as f64)
                                        .map_err(|e| {
                                            AppError::Storage(format!("XLSX error: {e}"))
                                        })?;
                                    continue;
                                }
                            }
                            sheet
                                .write_string(r_idx, c_idx as u16, s)
                                .map_err(|e| AppError::Storage(format!("XLSX error: {e}")))?;
                        }
                        ExportVal::Decimal(s) | ExportVal::Text(s) | ExportVal::DateTime(s) => {
                            sheet
                                .write_string(r_idx, c_idx as u16, s)
                                .map_err(|e| AppError::Storage(format!("XLSX error: {e}")))?;
                        }
                        ExportVal::Float(n) => {
                            sheet
                                .write_string(r_idx, c_idx as u16, n.to_string())
                                .map_err(|e| AppError::Storage(format!("XLSX error: {e}")))?;
                        }
                        ExportVal::Binary(bytes) => {
                            sheet
                                .write_string(
                                    r_idx,
                                    c_idx as u16,
                                    format!("0x{}", hex::encode(bytes)),
                                )
                                .map_err(|e| AppError::Storage(format!("XLSX error: {e}")))?;
                        }
                    }
                }
                r_idx += 1;
                processed += 1;
                maybe_emit(processed);
            }
            let out_buf = output_path.to_path_buf();
            tokio::task::spawn_blocking(move || {
                wb.save(&out_buf)
                    .map_err(|e| AppError::Storage(format!("XLSX save error: {e}")))
            })
            .await
            .map_err(|e| AppError::Storage(format!("XLSX save task failed: {e}")))??;
        }
        ExportFormat::Sql => {
            return Err(AppError::InvalidInput(
                "SQL dump format is handled separately".into(),
            ));
        }
    }

    Ok((processed, cancelled))
}

#[allow(clippy::too_many_arguments)]
async fn write_pg_table_sql_dump<W, F>(
    client: &tokio_postgres::Client,
    writer: &mut CountingWriter<W>,
    schema: Option<&str>,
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
    let sch = postgres::normalize_schema(schema);
    let tbl_q = postgres::quote_pg_table(Some(sch), table)?;
    writeln!(writer, "\n-- ----------------------------")?;
    writeln!(writer, "-- Table: {tbl_q}")?;
    writeln!(writer, "-- ----------------------------")?;

    if options.include_ddl {
        if options.drop_table {
            writeln!(writer, "DROP TABLE IF EXISTS {tbl_q} CASCADE;")?;
        }
        let ddl = postgres::get_table_ddl_on_client(client, Some(sch), table).await?;
        writeln!(writer, "{ddl}\n")?;
    }

    if !options.include_data {
        return Ok((0, false));
    }

    let col_infos = postgres::list_table_columns_on_client(client, Some(sch), table).await?;
    let col_types: HashMap<String, String> = col_infos
        .iter()
        .map(|c| (c.name.clone(), c.column_type.clone()))
        .collect();
    let (where_sql, filter_params) = postgres::build_pg_filter_clause(filters, &col_types)?;
    let order_sql = postgres::build_pg_order_clause(sort)?;
    let select_sql = format!("SELECT * FROM {tbl_q}{where_sql}{order_sql}");
    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = filter_params
        .iter()
        .map(|s| s as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect();
    let rows = client
        .query(&select_sql, &refs)
        .await
        .map_err(|e| AppError::Driver(format!("PostgreSQL export query failed: {e}")))?;

    let quoted_cols: Vec<String> = if let Some(first) = rows.first() {
        first
            .columns()
            .iter()
            .map(|c| quote_double_ident(c.name()))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        return Ok((0, false));
    };
    let col_list = quoted_cols.join(", ");
    let batch_size = options.batch_size.clamp(1, 2000);
    let mut batch = Vec::with_capacity(batch_size);
    let mut processed = 0u64;
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    for r in rows {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let mut lits = Vec::with_capacity(r.len());
        for i in 0..r.len() {
            let v: PgExportValue = r
                .try_get(i)
                .map_err(|e| AppError::Driver(format!("PG decode error: {e}")))?;
            lits.push(format_pg_sql_literal(&v.0));
        }
        batch.push(format!("({})", lits.join(", ")));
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
    Ok((processed, cancelled))
}

#[allow(clippy::too_many_arguments)]
pub async fn export_table_pg<F>(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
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
    let client = handle.get_client(Some(database)).await?;
    let sch = postgres::normalize_schema(schema);

    let (processed_rows, cancelled) = if options.format == ExportFormat::Sql {
        let file = File::create(output_path)?;
        let mut bw = CountingWriter::new(BufWriter::new(file));
        writeln!(bw, "-- DbCat PostgreSQL Dump")?;
        writeln!(bw, "-- Schema: {}", quote_double_ident(sch)?)?;
        let res = write_pg_table_sql_dump(
            &client,
            &mut bw,
            Some(sch),
            table,
            filters,
            sort,
            options,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?;
        bw.flush()?;
        res
    } else {
        let tbl_q = postgres::quote_pg_table(Some(sch), table)?;
        let col_infos = postgres::list_table_columns_on_client(&client, Some(sch), table).await?;
        let col_types: HashMap<String, String> = col_infos
            .iter()
            .map(|c| (c.name.clone(), c.column_type.clone()))
            .collect();
        let (where_sql, filter_params) = postgres::build_pg_filter_clause(filters, &col_types)?;
        let order_sql = postgres::build_pg_order_clause(sort)?;
        let sql = format!("SELECT * FROM {tbl_q}{where_sql}{order_sql}");
        let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = filter_params
            .iter()
            .map(|s| s as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        let rows = client
            .query(&sql, &refs)
            .await
            .map_err(|e| AppError::Driver(format!("PG export query failed: {e}")))?;

        let col_names: Vec<String> = if let Some(first) = rows.first() {
            first.columns().iter().map(|c| c.name().to_string()).collect()
        } else {
            col_infos.into_iter().map(|c| c.name).collect()
        };
        let mut export_rows = Vec::with_capacity(rows.len());
        for r in rows {
            let mut vals = Vec::with_capacity(r.len());
            for i in 0..r.len() {
                let v: PgExportValue = r
                    .try_get(i)
                    .map_err(|e| AppError::Driver(format!("PG decode error: {e}")))?;
                vals.push(v.0);
            }
            export_rows.push(vals);
        }
        write_export_rows_async(
            &col_names,
            export_rows,
            options,
            output_path,
            task_id,
            Some(table),
            cancel_flag,
            &mut progress_cb,
        )
        .await?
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
pub async fn export_query_pg<F>(
    handle: &PostgresHandle,
    read_only: bool,
    database: Option<&str>,
    schema: Option<&str>,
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
    let stmts = split_sql_statements_with_options(sql, false);
    if stmts.len() != 1 {
        return Err(AppError::InvalidInput(
            "Query export requires exactly one SQL statement".into(),
        ));
    }
    if read_only && !is_read_only_statement(&stmts[0]) {
        return Err(AppError::InvalidInput(
            "Read-only connection cannot export non-read statements".into(),
        ));
    }

    let started = Instant::now();
    let client = handle.connect_dedicated(database).await?;
    if let Some(sch) = schema.map(str::trim).filter(|s| !s.is_empty()) {
        client
            .batch_execute(&format!("SET search_path TO {}, public", quote_double_ident(sch)?))
            .await
            .map_err(|e| AppError::Driver(e.to_string()))?;
    }
    if read_only {
        client
            .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
            .await
            .map_err(|e| AppError::Driver(e.to_string()))?;
    }

    let rows = client
        .query(&stmts[0], &[])
        .await
        .map_err(|e| AppError::Driver(format!("PG export query failed: {e}")))?;

    let col_names: Vec<String> = rows
        .first()
        .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
        .unwrap_or_default();
    if col_names.is_empty() {
        return Err(AppError::InvalidInput(
            "Query returned no rows or columns to export".into(),
        ));
    }
    let mut export_rows = Vec::with_capacity(rows.len());
    for r in rows {
        let mut vals = Vec::with_capacity(r.len());
        for i in 0..r.len() {
            let v: PgExportValue = r
                .try_get(i)
                .map_err(|e| AppError::Driver(format!("PG decode error: {e}")))?;
            vals.push(v.0);
        }
        export_rows.push(vals);
    }
    let (processed_rows, cancelled) = write_export_rows_async(
        &col_names,
        export_rows,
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
pub async fn export_database_sql_pg<F>(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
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
    let sch = postgres::normalize_schema(schema);
    let target_tables = if tables.is_empty() {
        postgres::list_database_objects(handle, database, Some(sch))
            .await?
            .tables
            .into_iter()
            .map(|t| t.name)
            .collect()
    } else {
        tables.to_vec()
    };

    let client = handle.get_client(Some(database)).await?;
    let file = File::create(output_path)?;
    let mut bw = CountingWriter::new(BufWriter::new(file));
    writeln!(bw, "-- DbCat PostgreSQL Schema Dump")?;
    writeln!(bw, "-- Database: {}, Schema: {}", quote_double_ident(database)?, quote_double_ident(sch)?)?;

    let mut total_processed = 0u64;
    let mut cancelled = false;
    for tbl in &target_tables {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let (rows, cxl) = write_pg_table_sql_dump(
            &client,
            &mut bw,
            Some(sch),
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

#[allow(clippy::too_many_arguments)]
pub async fn import_table_data_pg<F>(
    handle: &PostgresHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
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
    let sch = postgres::normalize_schema(schema);
    let tbl_q = postgres::quote_pg_table(Some(sch), table)?;
    let target_cols: Vec<String> = input
        .column_mappings
        .iter()
        .map(|m| quote_double_ident(m.target_column.trim()))
        .collect::<Result<Vec<_>, _>>()?;
    let col_list = target_cols.join(", ");
    let col_count = input.column_mappings.len();
    let batch_size = input
        .batch_size
        .clamp(1, 2000)
        .min((60_000 / col_count.max(1)).max(1));

    let suffix = match input.mode {
        ImportMode::InsertIgnore => " ON CONFLICT DO NOTHING",
        ImportMode::Insert => "",
        ImportMode::Replace => {
            return Err(AppError::InvalidInput(
                "REPLACE mode is not supported for PostgreSQL; use Insert or Insert Ignore".into(),
            ));
        }
    };

    let mut client = handle.connect_dedicated(Some(database)).await?;
    let col_infos = postgres::list_table_columns_on_client(&client, Some(sch), table).await?;
    let col_types: HashMap<String, String> = col_infos
        .into_iter()
        .map(|c| (c.name, c.column_type))
        .collect();

    if input.truncate_before_import {
        client
            .batch_execute(&format!("TRUNCATE TABLE {tbl_q}"))
            .await
            .map_err(|e| AppError::Driver(format!("TRUNCATE failed: {e}")))?;
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<ImportBatchMsg>(4);
    let input_clone = input.clone();
    let flag_clone = cancel_flag.clone();
    let producer = tokio::task::spawn_blocking(move || {
        stream_import_batches(&input_clone, batch_size, &flag_clone, &tx)
    });

    let mut inserted_rows: u64 = 0;
    let mut failed_rows: u64 = 0;
    let mut row_cursor: u64 = 0;
    let mut errors = Vec::new();
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    let cast_for = |idx: usize, col_name: &str| -> String {
        match col_types.get(col_name) {
            Some(t) if crate::driver::ddl::validate_column_type(t).is_ok() => {
                format!("CAST(${idx}::text AS {t})")
            }
            _ => format!("${idx}::text"),
        }
    };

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
        let mut owned: Vec<Option<String>> = Vec::with_capacity(chunk_len * col_count);
        let mut value_groups = Vec::with_capacity(chunk_len);
        for row in &chunk {
            let mut phs = Vec::with_capacity(col_count);
            for m in &input.column_mappings {
                let raw = row.get(m.source_index).cloned().flatten();
                let val = match raw {
                    None => None,
                    Some(s) if input.empty_as_null && s.is_empty() => None,
                    Some(s) => Some(s),
                };
                owned.push(val);
                phs.push(cast_for(owned.len(), m.target_column.trim()));
            }
            value_groups.push(format!("({})", phs.join(", ")));
        }

        let sql = format!(
            "INSERT INTO {tbl_q} ({col_list}) VALUES {}{suffix}",
            value_groups.join(", ")
        );
        let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = owned
            .iter()
            .map(|o| o as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();

        let db_tx = client
            .transaction()
            .await
            .map_err(|e| AppError::Driver(format!("PG transaction start failed: {e}")))?;
        let batch_res = db_tx.execute(&sql, &params).await;
        match batch_res {
            Ok(n) => {
                db_tx
                    .commit()
                    .await
                    .map_err(|e| AppError::Driver(format!("PG transaction commit failed: {e}")))?;
                inserted_rows += n;
            }
            Err(batch_err) => {
                let _ = db_tx.rollback().await;
                if !input.continue_on_error {
                    drop(rx);
                    let _ = producer.await;
                    return Err(AppError::Driver(format!("Import batch failed: {batch_err}")));
                }
                for (offset, row) in chunk.iter().enumerate() {
                    let row_num = row_cursor + offset as u64 + 1;
                    let mut row_owned = Vec::with_capacity(col_count);
                    let mut phs = Vec::with_capacity(col_count);
                    for m in &input.column_mappings {
                        let raw = row.get(m.source_index).cloned().flatten();
                        let val = match raw {
                            None => None,
                            Some(s) if input.empty_as_null && s.is_empty() => None,
                            Some(s) => Some(s),
                        };
                        row_owned.push(val);
                        phs.push(cast_for(row_owned.len(), m.target_column.trim()));
                    }
                    let single_sql = format!(
                        "INSERT INTO {tbl_q} ({col_list}) VALUES ({}){suffix}",
                        phs.join(", ")
                    );
                    let rparams: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = row_owned
                        .iter()
                        .map(|o| o as &(dyn tokio_postgres::types::ToSql + Sync))
                        .collect();
                    match client.execute(&single_sql, &rparams).await {
                        Ok(n) => inserted_rows += n,
                        Err(e) => {
                            failed_rows += 1;
                            if errors.len() < MAX_COLLECTED_ERRORS {
                                errors.push(format!("Row {row_num}: {e}"));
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

#[allow(clippy::too_many_arguments)]
pub async fn import_sql_file_pg<F>(
    handle: &PostgresHandle,
    read_only: bool,
    database: Option<&str>,
    schema: Option<&str>,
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
    let client = handle.connect_dedicated(database).await?;
    if let Some(sch) = schema.map(str::trim).filter(|s| !s.is_empty()) {
        client
            .batch_execute(&format!("SET search_path TO {}, public", quote_double_ident(sch)?))
            .await
            .map_err(|e| AppError::Driver(e.to_string()))?;
    }

    let mut splitter = StreamingSqlSplitter::with_hash_comments(false);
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
        for stmt in splitter.push_line(slice)? {
            match client.batch_execute(&stmt).await {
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
            match client.batch_execute(&last).await {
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

// ---------- SQLite Import / Export ----------

#[allow(clippy::too_many_arguments)]
pub async fn export_table_sqlite<F>(
    handle: &SqliteHandle,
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
    let db = database.to_string();
    let tbl = table.to_string();
    let filters_owned = filters.to_vec();
    let sort_owned = sort.cloned();

    let (col_names, rows, ddl_opt) = handle
        .run(move |conn| {
            let db_q = quote_double_ident(if db.trim().is_empty() { "main" } else { db.trim() })?;
            let tbl_q = quote_double_ident(&tbl)?;
            let ddl = sqlite::read_table_ddl_sync(conn, &db, &tbl).ok();
            let (where_sql, params) = sqlite::build_sqlite_filter_clause(&filters_owned)?;
            let order_sql = sqlite::build_sqlite_order_clause(sort_owned.as_ref())?;
            let sql = format!("SELECT * FROM {db_q}.{tbl_q}{where_sql}{order_sql}");
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| AppError::Driver(format!("SQLite export failed: {e}")))?;
            let col_count = stmt.column_count();
            let names: Vec<String> = stmt.column_names().map(String::from).collect();
            let mut qrows = stmt
                .query(rusqlite::params_from_iter(params.iter()))
                .map_err(|e| AppError::Driver(e.to_string()))?;
            let mut out = Vec::new();
            while let Some(r) = qrows.next().map_err(|e| AppError::Driver(e.to_string()))? {
                let mut vals = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    vals.push(sqlite::value_ref_to_export_val(
                        r.get_ref(i).map_err(|e| AppError::Driver(e.to_string()))?,
                    ));
                }
                out.push(vals);
            }
            Ok((names, out, ddl))
        })
        .await?;

    let (processed_rows, cancelled) = if options.format == ExportFormat::Sql {
        let file = File::create(output_path)?;
        let mut bw = CountingWriter::new(BufWriter::new(file));
        let tbl_q = quote_double_ident(table)?;
        writeln!(bw, "-- DbCat SQLite Dump")?;
        if options.disable_fk_checks {
            writeln!(bw, "PRAGMA foreign_keys = OFF;")?;
        }
        if options.include_ddl {
            if options.drop_table {
                writeln!(bw, "DROP TABLE IF EXISTS {tbl_q};")?;
            }
            if let Some(ddl) = ddl_opt {
                writeln!(bw, "{ddl}\n")?;
            }
        }
        let mut processed = 0u64;
        if options.include_data && !col_names.is_empty() {
            let quoted_cols = col_names
                .iter()
                .map(|c| quote_double_ident(c))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let batch_size = options.batch_size.clamp(1, 2000);
            let mut batch = Vec::with_capacity(batch_size);
            for row in rows {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }
                let lits: Vec<String> = row.iter().map(format_sqlite_sql_literal).collect();
                batch.push(format!("({})", lits.join(", ")));
                processed += 1;
                if batch.len() >= batch_size {
                    writeln!(
                        bw,
                        "INSERT INTO {tbl_q} ({quoted_cols}) VALUES\n  {};",
                        batch.join(",\n  ")
                    )?;
                    batch.clear();
                }
            }
            if !batch.is_empty() {
                writeln!(
                    bw,
                    "INSERT INTO {tbl_q} ({quoted_cols}) VALUES\n  {};",
                    batch.join(",\n  ")
                )?;
            }
        }
        if options.disable_fk_checks {
            writeln!(bw, "\nPRAGMA foreign_keys = ON;")?;
        }
        bw.flush()?;
        (processed, cancel_flag.load(Ordering::Relaxed))
    } else {
        write_export_rows_async(
            &col_names,
            rows,
            options,
            output_path,
            task_id,
            Some(table),
            cancel_flag,
            &mut progress_cb,
        )
        .await?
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
pub async fn export_query_sqlite<F>(
    handle: &SqliteHandle,
    read_only: bool,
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
    let stmts = split_sql_statements_with_options(sql, false);
    if stmts.len() != 1 {
        return Err(AppError::InvalidInput(
            "Query export requires exactly one SQL statement".into(),
        ));
    }
    let stmt_sql = stmts[0].clone();
    if (read_only || handle.read_only) && !is_read_only_statement(&stmt_sql) {
        return Err(AppError::InvalidInput(
            "Read-only connection cannot export non-read statements".into(),
        ));
    }

    let started = Instant::now();
    let (col_names, rows) = handle
        .run(move |conn| {
            let mut stmt = conn
                .prepare(&stmt_sql)
                .map_err(|e| AppError::Driver(format!("SQLite export failed: {e}")))?;
            let col_count = stmt.column_count();
            if col_count == 0 {
                return Err(AppError::InvalidInput(
                    "Query did not return a result set".into(),
                ));
            }
            let names: Vec<String> = stmt.column_names().map(String::from).collect();
            let mut qrows = stmt
                .query([])
                .map_err(|e| AppError::Driver(e.to_string()))?;
            let mut out = Vec::new();
            while let Some(r) = qrows.next().map_err(|e| AppError::Driver(e.to_string()))? {
                let mut vals = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    vals.push(sqlite::value_ref_to_export_val(
                        r.get_ref(i).map_err(|e| AppError::Driver(e.to_string()))?,
                    ));
                }
                out.push(vals);
            }
            Ok((names, out))
        })
        .await?;

    let (processed_rows, cancelled) = write_export_rows_async(
        &col_names,
        rows,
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
pub async fn export_database_sql_sqlite<F>(
    handle: &SqliteHandle,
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
    let target_tables = if tables.is_empty() {
        sqlite::list_database_objects(handle, database)
            .await?
            .tables
            .into_iter()
            .map(|t| t.name)
            .collect()
    } else {
        tables.to_vec()
    };

    let file = File::create(output_path)?;
    let mut bw = CountingWriter::new(BufWriter::new(file));
    writeln!(bw, "-- DbCat SQLite Database Dump")?;
    if options.disable_fk_checks {
        writeln!(bw, "PRAGMA foreign_keys = OFF;")?;
    }

    let mut total_processed = 0u64;
    let mut cancelled = false;
    for tbl in &target_tables {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let db = database.to_string();
        let tbl_owned = tbl.clone();
        let (col_names, rows, ddl_opt) = handle
            .run(move |conn| {
                let db_q =
                    quote_double_ident(if db.trim().is_empty() { "main" } else { db.trim() })?;
                let tbl_q = quote_double_ident(&tbl_owned)?;
                let ddl = sqlite::read_table_ddl_sync(conn, &db, &tbl_owned).ok();
                let mut stmt = conn
                    .prepare(&format!("SELECT * FROM {db_q}.{tbl_q}"))
                    .map_err(|e| AppError::Driver(e.to_string()))?;
                let col_count = stmt.column_count();
                let names: Vec<String> =
                    stmt.column_names().map(String::from).collect();
                let mut qrows = stmt
                    .query([])
                    .map_err(|e| AppError::Driver(e.to_string()))?;
                let mut out = Vec::new();
                while let Some(r) = qrows.next().map_err(|e| AppError::Driver(e.to_string()))? {
                    let mut vals = Vec::with_capacity(col_count);
                    for i in 0..col_count {
                        vals.push(sqlite::value_ref_to_export_val(
                            r.get_ref(i).map_err(|e| AppError::Driver(e.to_string()))?,
                        ));
                    }
                    out.push(vals);
                }
                Ok((names, out, ddl))
            })
            .await?;

        let tbl_q = quote_double_ident(tbl)?;
        writeln!(bw, "\n-- Table: {tbl_q}")?;
        if options.include_ddl {
            if options.drop_table {
                writeln!(bw, "DROP TABLE IF EXISTS {tbl_q};")?;
            }
            if let Some(ddl) = ddl_opt {
                writeln!(bw, "{ddl}\n")?;
            }
        }
        if options.include_data && !col_names.is_empty() {
            let quoted_cols = col_names
                .iter()
                .map(|c| quote_double_ident(c))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let batch_size = options.batch_size.clamp(1, 2000);
            let mut batch = Vec::with_capacity(batch_size);
            for row in rows {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let lits: Vec<String> = row.iter().map(format_sqlite_sql_literal).collect();
                batch.push(format!("({})", lits.join(", ")));
                total_processed += 1;
                if batch.len() >= batch_size {
                    writeln!(
                        bw,
                        "INSERT INTO {tbl_q} ({quoted_cols}) VALUES\n  {};",
                        batch.join(",\n  ")
                    )?;
                    batch.clear();
                }
            }
            if !batch.is_empty() && !cancelled {
                writeln!(
                    bw,
                    "INSERT INTO {tbl_q} ({quoted_cols}) VALUES\n  {};",
                    batch.join(",\n  ")
                )?;
            }
        }
    }

    if options.disable_fk_checks {
        writeln!(bw, "\nPRAGMA foreign_keys = ON;")?;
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

#[allow(clippy::too_many_arguments)]
pub async fn import_table_data_sqlite<F>(
    handle: &SqliteHandle,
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
    if read_only || handle.read_only {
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
    let db_q = quote_double_ident(if database.trim().is_empty() {
        "main"
    } else {
        database.trim()
    })?;
    let tbl_q = quote_double_ident(table)?;
    let col_list = input
        .column_mappings
        .iter()
        .map(|m| quote_double_ident(m.target_column.trim()))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    let verb = match input.mode {
        ImportMode::Insert => "INSERT",
        ImportMode::InsertIgnore => "INSERT OR IGNORE",
        ImportMode::Replace => "INSERT OR REPLACE",
    };
    let col_count = input.column_mappings.len();
    let batch_size = input
        .batch_size
        .clamp(1, 2000)
        .min((30_000 / col_count.max(1)).max(1));

    if input.truncate_before_import {
        let trunc_sql = format!("DELETE FROM {db_q}.{tbl_q}");
        handle
            .run(move |conn| {
                conn.execute(&trunc_sql, [])
                    .map_err(|e| AppError::Driver(format!("Clear table failed: {e}")))?;
                Ok(())
            })
            .await?;
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<ImportBatchMsg>(4);
    let input_clone = input.clone();
    let flag_clone = cancel_flag.clone();
    let producer = tokio::task::spawn_blocking(move || {
        stream_import_batches(&input_clone, batch_size, &flag_clone, &tx)
    });

    let mut inserted_rows = 0u64;
    let mut failed_rows = 0u64;
    let mut row_cursor = 0u64;
    let mut errors = Vec::new();
    let mut cancelled = false;
    let mut last_emit = Instant::now();
    let empty_as_null = input.empty_as_null;
    let continue_on_error = input.continue_on_error;
    let mappings = input.column_mappings.clone();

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
        let db_q_c = db_q.clone();
        let tbl_q_c = tbl_q.clone();
        let col_list_c = col_list.clone();
        let maps_c = mappings.clone();
        let verb_s = verb.to_string();

        let (ins, fail, batch_errs) = handle
            .run(move |conn| {
                let row_ph = format!("({})", vec!["?"; col_count].join(", "));
                let placeholders = vec![row_ph.as_str(); chunk.len()].join(", ");
                let sql = format!("{verb_s} INTO {db_q_c}.{tbl_q_c} ({col_list_c}) VALUES {placeholders}");
                let mut params = Vec::with_capacity(chunk.len() * col_count);
                for row in &chunk {
                    for m in &maps_c {
                        let raw = row.get(m.source_index).cloned().flatten();
                        params.push(match raw {
                            None => SqliteValue::Null,
                            Some(s) if empty_as_null && s.is_empty() => SqliteValue::Null,
                            Some(s) => SqliteValue::Text(s),
                        });
                    }
                }
                let db_tx = conn
                    .transaction()
                    .map_err(|e| AppError::Driver(format!("Transaction start failed: {e}")))?;
                match db_tx.execute(&sql, rusqlite::params_from_iter(params.iter())) {
                    Ok(n) => {
                        db_tx
                            .commit()
                            .map_err(|e| AppError::Driver(format!("Commit failed: {e}")))?;
                        Ok((n as u64, 0u64, Vec::new()))
                    }
                    Err(batch_err) => {
                        let _ = db_tx.rollback();
                        if !continue_on_error {
                            return Err(AppError::Driver(format!("Import batch failed: {batch_err}")));
                        }
                        let single_sql = format!("{verb_s} INTO {db_q_c}.{tbl_q_c} ({col_list_c}) VALUES {row_ph}");
                        let mut ok_n = 0u64;
                        let mut err_n = 0u64;
                        let mut errs = Vec::new();
                        for (offset, row) in chunk.iter().enumerate() {
                            let mut rp = Vec::with_capacity(col_count);
                            for m in &maps_c {
                                let raw = row.get(m.source_index).cloned().flatten();
                                rp.push(match raw {
                                    None => SqliteValue::Null,
                                    Some(s) if empty_as_null && s.is_empty() => SqliteValue::Null,
                                    Some(s) => SqliteValue::Text(s),
                                });
                            }
                            match conn.execute(&single_sql, rusqlite::params_from_iter(rp.iter())) {
                                Ok(n) => ok_n += n as u64,
                                Err(e) => {
                                    err_n += 1;
                                    if errs.len() < MAX_COLLECTED_ERRORS {
                                        errs.push(format!("Row {}: {e}", row_cursor + offset as u64 + 1));
                                    }
                                }
                            }
                        }
                        Ok((ok_n, err_n, errs))
                    }
                }
            })
            .await?;

        inserted_rows += ins;
        failed_rows += fail;
        for e in batch_errs {
            if errors.len() < MAX_COLLECTED_ERRORS {
                errors.push(e);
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

#[allow(clippy::too_many_arguments)]
pub async fn import_sql_file_sqlite<F>(
    handle: &SqliteHandle,
    read_only: bool,
    file_path: &Path,
    continue_on_error: bool,
    task_id: &str,
    cancel_flag: &AtomicBool,
    mut progress_cb: F,
) -> Result<SqlImportResult, AppError>
where
    F: FnMut(TransferProgress),
{
    if read_only || handle.read_only {
        return Err(AppError::InvalidInput(
            "Cannot import SQL into a read-only connection".into(),
        ));
    }

    let started = Instant::now();
    let total_bytes = fs::metadata(file_path)?.len();
    let mut reader = BufReader::new(File::open(file_path)?);
    let mut splitter = StreamingSqlSplitter::with_hash_comments(false);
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
        if !stmts.is_empty() {
            let (ok_n, fail_n, batch_errs) = handle
                .run(move |conn| {
                    let mut ok_c = 0u64;
                    let mut fail_c = 0u64;
                    let mut errs = Vec::new();
                    for stmt in stmts {
                        match conn.execute_batch(&stmt) {
                            Ok(()) => ok_c += 1,
                            Err(e) => {
                                fail_c += 1;
                                if errs.len() < MAX_COLLECTED_ERRORS {
                                    let preview: String = stmt.chars().take(120).collect();
                                    errs.push(format!("{preview} -> {e}"));
                                }
                                if !continue_on_error {
                                    return Err(AppError::Driver(format!("SQL import failed: {e}")));
                                }
                            }
                        }
                    }
                    Ok((ok_c, fail_c, errs))
                })
                .await?;
            executed_statements += ok_n;
            failed_statements += fail_n;
            for e in batch_errs {
                if errors.len() < MAX_COLLECTED_ERRORS {
                    errors.push(e);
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
            let res = handle
                .run(move |conn| {
                    conn.execute_batch(&last)
                        .map_err(|e| AppError::Driver(format!("SQL import failed: {e}")))
                })
                .await;
            match res {
                Ok(()) => executed_statements += 1,
                Err(e) => {
                    failed_statements += 1;
                    if errors.len() < MAX_COLLECTED_ERRORS {
                        errors.push(e.to_string());
                    }
                    if !continue_on_error {
                        return Err(e);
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

fn cell_to_export_val(cell: CellValue) -> ExportVal {
    match cell {
        CellValue::Null => ExportVal::Null,
        CellValue::Bool(b) => ExportVal::Int(if b { "1" } else { "0" }.into()),
        CellValue::Int(s) => ExportVal::Int(s),
        CellValue::Decimal(s) => ExportVal::Decimal(s),
        CellValue::Float(f) => ExportVal::Float(f),
        CellValue::DateTime(s) => ExportVal::DateTime(s),
        CellValue::Bytes(hex_s) => ExportVal::Binary(hex::decode(&hex_s).unwrap_or_default()),
        CellValue::Text(s) | CellValue::Json(s) => ExportVal::Text(s),
    }
}

enum GenericSqlDialect {
    Mssql,
    ClickHouse,
}

fn format_clickhouse_sql_literal(val: &ExportVal) -> String {
    match val {
        ExportVal::Null => "NULL".into(),
        ExportVal::Int(s) | ExportVal::Decimal(s) => {
            if !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
            {
                s.clone()
            } else {
                escape_clickhouse_string(s)
            }
        }
        ExportVal::Float(n) => {
            if n.is_finite() {
                n.to_string()
            } else {
                "NULL".into()
            }
        }
        ExportVal::Binary(bytes) => format!("unhex('{}')", hex::encode_upper(bytes)),
        ExportVal::Text(s) | ExportVal::DateTime(s) => escape_clickhouse_string(s),
    }
}

fn escape_clickhouse_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            _ => out.push(ch),
        }
    }
    out.push('\'');
    out
}

fn format_mssql_sql_literal(val: &ExportVal) -> String {
    match val {
        ExportVal::Null => "NULL".into(),
        ExportVal::Int(s) | ExportVal::Decimal(s) => {
            if !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
            {
                s.clone()
            } else {
                format!("N'{}'", s.replace('\'', "''"))
            }
        }
        ExportVal::Float(n) => {
            if n.is_finite() {
                n.to_string()
            } else {
                "NULL".into()
            }
        }
        ExportVal::Binary(bytes) => format!("0x{}", hex::encode_upper(bytes)),
        ExportVal::Text(s) | ExportVal::DateTime(s) => format!("N'{}'", s.replace('\'', "''")),
    }
}

#[allow(clippy::too_many_arguments)]
async fn write_generic_sql_inserts<F>(
    target_table: &str,
    quoted_cols: &[String],
    rows: Vec<Vec<ExportVal>>,
    ddl: Option<&str>,
    dialect: GenericSqlDialect,
    options: &ExportOptions,
    output_path: &Path,
    task_id: &str,
    cancel_flag: &AtomicBool,
    progress_cb: &mut F,
) -> Result<(u64, bool), AppError>
where
    F: FnMut(TransferProgress),
{
    let file = File::create(output_path)?;
    let mut writer = CountingWriter::new(BufWriter::new(file));
    if let Some(d) = ddl {
        if options.include_ddl {
            if options.drop_table {
                writeln!(writer, "DROP TABLE IF EXISTS {target_table};")?;
            }
            writeln!(writer, "{d}\n")?;
        }
    }
    let col_list = quoted_cols.join(", ");
    let mut processed = 0u64;
    let mut cancelled = false;
    if options.include_data {
        for row in rows {
            if cancel_flag.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let lits: Vec<String> = row
                .iter()
                .map(|v| match dialect {
                    GenericSqlDialect::Mssql => format_mssql_sql_literal(v),
                    GenericSqlDialect::ClickHouse => format_clickhouse_sql_literal(v),
                })
                .collect();
            writeln!(
                writer,
                "INSERT INTO {target_table} ({col_list}) VALUES ({});",
                lits.join(", ")
            )?;
            processed += 1;
            if processed.is_multiple_of(PROGRESS_ROW_STEP) {
                progress_cb(TransferProgress {
                    task_id: task_id.to_string(),
                    direction: "export".into(),
                    processed_rows: processed,
                    total_rows: None,
                    bytes_processed: file_size_or_zero(output_path),
                    current_item: Some(target_table.to_string()),
                    done: false,
                    cancelled: false,
                    error: None,
                });
            }
        }
    }
    writer.flush()?;
    Ok((processed, cancelled))
}

#[allow(clippy::too_many_arguments)]
pub async fn export_table_mssql<F>(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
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
    let ddl_only_sql = options.format == ExportFormat::Sql && !options.include_data;
    let (col_names, rows) = if ddl_only_sql {
        (Vec::new(), Vec::new())
    } else {
        let (names, raw_rows) =
            mssql::fetch_export_table_rows(handle, database, schema, table, filters, sort).await?;
        let converted = raw_rows
            .into_iter()
            .map(|r| r.into_iter().map(cell_to_export_val).collect())
            .collect();
        (names, converted)
    };

    let (processed, cancelled) = if options.format == ExportFormat::Sql {
        let sch = schema.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("dbo");
        let tbl_q = format!(
            "{}.{}",
            mssql::quote_mssql_ident(sch)?,
            mssql::quote_mssql_ident(table)?
        );
        let qcols = col_names
            .iter()
            .map(|c| mssql::quote_mssql_ident(c))
            .collect::<Result<Vec<_>, _>>()?;
        let ddl = if options.include_ddl {
            mssql::get_table_ddl(handle, database, Some(sch), table)
                .await
                .ok()
        } else {
            None
        };
        write_generic_sql_inserts(
            &tbl_q,
            &qcols,
            rows,
            ddl.as_deref(),
            GenericSqlDialect::Mssql,
            options,
            output_path,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    } else {
        write_export_rows_async(
            &col_names,
            rows,
            options,
            output_path,
            task_id,
            Some(table),
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    };

    let bytes = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows: processed,
        total_rows: Some(processed),
        bytes_processed: bytes,
        current_item: Some(table.to_string()),
        done: true,
        cancelled,
        error: None,
    });
    Ok(TransferResult {
        processed_rows: processed,
        bytes_written: bytes,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn export_query_mssql<F>(
    handle: &MssqlHandle,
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
    validate_output_path(output_path)?;
    let started = Instant::now();
    let (col_names, raw_rows) =
        mssql::fetch_export_query_rows(handle, read_only, database, sql).await?;
    let rows: Vec<Vec<ExportVal>> = raw_rows
        .into_iter()
        .map(|r| r.into_iter().map(cell_to_export_val).collect())
        .collect();
    let (processed, cancelled) = if options.format == ExportFormat::Sql {
        let qcols = col_names
            .iter()
            .map(|c| mssql::quote_mssql_ident(c))
            .collect::<Result<Vec<_>, _>>()?;
        write_generic_sql_inserts(
            "[query_result]",
            &qcols,
            rows,
            None,
            GenericSqlDialect::Mssql,
            options,
            output_path,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    } else {
        write_export_rows_async(
            &col_names,
            rows,
            options,
            output_path,
            task_id,
            None,
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    };
    let bytes = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows: processed,
        total_rows: Some(processed),
        bytes_processed: bytes,
        current_item: None,
        done: true,
        cancelled,
        error: None,
    });
    Ok(TransferResult {
        processed_rows: processed,
        bytes_written: bytes,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn export_table_clickhouse<F>(
    handle: &ClickHouseHandle,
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
    let ddl_only_sql = options.format == ExportFormat::Sql && !options.include_data;
    let (col_names, rows) = if ddl_only_sql {
        (Vec::new(), Vec::new())
    } else {
        let (names, raw_rows) =
            clickhouse::fetch_export_table_rows(handle, database, table, filters, sort).await?;
        let converted = raw_rows
            .into_iter()
            .map(|r| r.into_iter().map(cell_to_export_val).collect())
            .collect();
        (names, converted)
    };

    let (processed, cancelled) = if options.format == ExportFormat::Sql {
        let tbl_q = format!("{}.{}", quote_mysql_ident(database)?, quote_mysql_ident(table)?);
        let qcols = col_names
            .iter()
            .map(|c| quote_mysql_ident(c))
            .collect::<Result<Vec<_>, _>>()?;
        let ddl = if options.include_ddl {
            clickhouse::get_table_ddl(handle, database, table)
                .await
                .ok()
        } else {
            None
        };
        write_generic_sql_inserts(
            &tbl_q,
            &qcols,
            rows,
            ddl.as_deref(),
            GenericSqlDialect::ClickHouse,
            options,
            output_path,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    } else {
        write_export_rows_async(
            &col_names,
            rows,
            options,
            output_path,
            task_id,
            Some(table),
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    };

    let bytes = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows: processed,
        total_rows: Some(processed),
        bytes_processed: bytes,
        current_item: Some(table.to_string()),
        done: true,
        cancelled,
        error: None,
    });
    Ok(TransferResult {
        processed_rows: processed,
        bytes_written: bytes,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn export_query_clickhouse<F>(
    handle: &ClickHouseHandle,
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
    validate_output_path(output_path)?;
    let started = Instant::now();
    let (col_names, raw_rows) =
        clickhouse::fetch_export_query_rows(handle, read_only, database, sql).await?;
    let rows: Vec<Vec<ExportVal>> = raw_rows
        .into_iter()
        .map(|r| r.into_iter().map(cell_to_export_val).collect())
        .collect();
    let (processed, cancelled) = if options.format == ExportFormat::Sql {
        let qcols = col_names
            .iter()
            .map(|c| quote_mysql_ident(c))
            .collect::<Result<Vec<_>, _>>()?;
        write_generic_sql_inserts(
            "`query_result`",
            &qcols,
            rows,
            None,
            GenericSqlDialect::ClickHouse,
            options,
            output_path,
            task_id,
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    } else {
        write_export_rows_async(
            &col_names,
            rows,
            options,
            output_path,
            task_id,
            None,
            cancel_flag,
            &mut progress_cb,
        )
        .await?
    };
    let bytes = file_size_or_zero(output_path);
    progress_cb(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows: processed,
        total_rows: Some(processed),
        bytes_processed: bytes,
        current_item: None,
        done: true,
        cancelled,
        error: None,
    });
    Ok(TransferResult {
        processed_rows: processed,
        bytes_written: bytes,
        cancelled,
        output_path: output_path.to_string_lossy().into_owned(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ConnectionConfig, ConnectionOptions, DbType};
    use uuid::Uuid;

    #[tokio::test]
    async fn sqlite_export_and_import_round_trip() {
        let dir = std::env::temp_dir().join(format!("dbcat_sqlite_xfer_{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.sqlite");
        let cfg = ConnectionConfig {
            id: "sqlite-xfer".into(),
            db_type: DbType::Sqlite,
            host: db_path.to_string_lossy().into_owned(),
            port: 0,
            username: String::new(),
            password: None,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: ConnectionOptions::default(),
        };
        let (handle, _) = sqlite::open_connection(&cfg).await.unwrap();
        handle
            .run(|conn| {
                conn.execute_batch(
                    "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);
                     INSERT INTO notes (id, body) VALUES (1, 'hello'), (2, 'world');",
                )
                .map_err(|e| AppError::Driver(e.to_string()))
            })
            .await
            .unwrap();

        let flag = Arc::new(AtomicBool::new(false));
        let base_opts = ExportOptions {
            format: ExportFormat::Csv,
            csv_delimiter: ",".into(),
            include_header: true,
            csv_bom: false,
            null_string: String::new(),
            include_ddl: true,
            include_data: true,
            drop_table: true,
            disable_fk_checks: true,
            batch_size: 100,
            json_pretty: true,
        };

        let csv_path = dir.join("notes.csv");
        let json_path = dir.join("notes.json");
        let sql_path = dir.join("notes.sql");

        let r_csv = export_table_sqlite(
            &handle,
            "main",
            "notes",
            &[],
            None,
            &base_opts,
            &csv_path,
            "t1",
            &flag,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(r_csv.processed_rows, 2);

        let r_json = export_table_sqlite(
            &handle,
            "main",
            "notes",
            &[],
            None,
            &ExportOptions {
                format: ExportFormat::Json,
                ..base_opts.clone()
            },
            &json_path,
            "t2",
            &flag,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(r_json.processed_rows, 2);

        let r_sql = export_table_sqlite(
            &handle,
            "main",
            "notes",
            &[],
            None,
            &ExportOptions {
                format: ExportFormat::Sql,
                ..base_opts
            },
            &sql_path,
            "t3",
            &flag,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(r_sql.processed_rows, 2);
        let dump = fs::read_to_string(&sql_path).unwrap();
        assert!(dump.contains("CREATE TABLE"));
        assert!(dump.contains("INSERT INTO"));

        let imp = import_table_data_sqlite(
            &handle,
            false,
            "main",
            "notes",
            &ImportTableInput {
                file_path: csv_path.to_string_lossy().into_owned(),
                format: crate::driver::transfer::ImportFormat::Csv,
                csv_delimiter: ",".into(),
                has_header: true,
                sheet_name: None,
                column_mappings: vec![
                    crate::driver::transfer::ColumnMapping {
                        source_index: 0,
                        source_name: "id".into(),
                        target_column: "id".into(),
                    },
                    crate::driver::transfer::ColumnMapping {
                        source_index: 1,
                        source_name: "body".into(),
                        target_column: "body".into(),
                    },
                ],
                mode: ImportMode::Insert,
                batch_size: 50,
                empty_as_null: true,
                truncate_before_import: true,
                continue_on_error: false,
            },
            "t4",
            &flag,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(imp.inserted_rows, 2);
        assert_eq!(imp.failed_rows, 0);

        let count: i64 = handle
            .run(|conn| {
                conn.query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
                    .map_err(|e| AppError::Driver(e.to_string()))
            })
            .await
            .unwrap();
        assert_eq!(count, 2);

        drop(handle);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_clickhouse_and_mssql_sql_literals_safely() {
        assert_eq!(
            format_clickhouse_sql_literal(&ExportVal::Null),
            "NULL"
        );
        assert_eq!(
            format_clickhouse_sql_literal(&ExportVal::Text("a\\b'c\nd\re\0f".into())),
            "'a\\\\b\\'c\\nd\\re\\0f'"
        );
        assert_eq!(
            format_clickhouse_sql_literal(&ExportVal::Binary(vec![0x0A, 0xFF])),
            "unhex('0AFF')"
        );
        assert_eq!(
            format_clickhouse_sql_literal(&ExportVal::Float(f64::NAN)),
            "NULL"
        );
        assert_eq!(
            format_mssql_sql_literal(&ExportVal::Text("O'Brien".into())),
            "N'O''Brien'"
        );
        assert_eq!(
            format_mssql_sql_literal(&ExportVal::Binary(vec![0xDE, 0xAD])),
            "0xDEAD"
        );
        assert_eq!(
            format_mssql_sql_literal(&ExportVal::Decimal("123.45".into())),
            "123.45"
        );
    }
}
