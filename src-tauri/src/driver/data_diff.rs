use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mysql_async::prelude::Queryable;
use mysql_async::Column;
use serde::{Deserialize, Serialize};

use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::mutate;
use crate::driver::mysql;
use crate::driver::postgres::{self, PgAnyValue};
use crate::driver::sql_split::{quote_double_ident, quote_mysql_ident};
use crate::driver::sqlite;
use crate::driver::transfer::TransferProgress;
use crate::driver::{
    CellValue, ColumnValueInput, DbType, TableDesignDraft, TableMutation,
};
use crate::error::AppError;

const DEFAULT_MAX_ROWS_PER_SIDE: usize = 10_000;
const HARD_MAX_ROWS_PER_SIDE: usize = 50_000;
const DEFAULT_MAX_DIFF_ROWS: usize = 2_000;
const HARD_MAX_DIFF_ROWS: usize = 5_000;
const MAX_SYNC_MUTATIONS: usize = 10_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataEndpoint {
    pub connection_id: String,
    pub database: String,
    #[serde(default)]
    pub schema: Option<String>,
    pub table: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataDiffOptions {
    #[serde(default)]
    pub key_columns: Vec<String>,
    #[serde(default)]
    pub ignore_columns: Vec<String>,
    #[serde(default = "default_true")]
    pub include_inserts: bool,
    #[serde(default = "default_true")]
    pub include_updates: bool,
    #[serde(default = "default_true")]
    pub include_deletes: bool,
    #[serde(default)]
    pub ignore_whitespace: bool,
    #[serde(default = "default_max_rows_per_side")]
    pub max_rows_per_side: usize,
    #[serde(default = "default_max_diff_rows")]
    pub max_diff_rows: usize,
}

fn default_true() -> bool {
    true
}

fn default_max_rows_per_side() -> usize {
    DEFAULT_MAX_ROWS_PER_SIDE
}

fn default_max_diff_rows() -> usize {
    DEFAULT_MAX_DIFF_ROWS
}

impl Default for DataDiffOptions {
    fn default() -> Self {
        Self {
            key_columns: Vec::new(),
            ignore_columns: Vec::new(),
            include_inserts: true,
            include_updates: true,
            include_deletes: true,
            ignore_whitespace: false,
            max_rows_per_side: DEFAULT_MAX_ROWS_PER_SIDE,
            max_diff_rows: DEFAULT_MAX_DIFF_ROWS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataRowDiffKind {
    Insert,
    Update,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataDiffRow {
    pub id: String,
    pub kind: DataRowDiffKind,
    pub key_display: String,
    pub key_values: Vec<ColumnValueInput>,
    pub source_values: Option<Vec<CellValue>>,
    pub target_values: Option<Vec<CellValue>>,
    pub changed_indices: Vec<usize>,
    pub mutation: TableMutation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataDiffResult {
    pub source_engine: String,
    pub target_engine: String,
    pub key_columns: Vec<String>,
    pub compare_columns: Vec<String>,
    pub source_only_columns: Vec<String>,
    pub target_only_columns: Vec<String>,
    pub source_row_count: usize,
    pub target_row_count: usize,
    pub source_truncated: bool,
    pub target_truncated: bool,
    pub diff_rows_truncated: bool,
    pub insert_count: usize,
    pub update_count: usize,
    pub delete_count: usize,
    pub identical_count: usize,
    pub rows: Vec<DataDiffRow>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataSyncApplyResult {
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableKeySuggestion {
    pub columns: Vec<String>,
    pub primary_key: Vec<String>,
    pub unique_keys: Vec<Vec<String>>,
}

fn ensure_sql_engine(db_type: DbType) -> Result<(), AppError> {
    if matches!(
        db_type,
        DbType::Redis | DbType::Clickhouse | DbType::Mssql | DbType::Mongo
    ) {
        return Err(AppError::InvalidInput(
            "Data diff & sync is only supported for MySQL, MariaDB, PostgreSQL, and SQLite"
                .into(),
        ));
    }
    Ok(())
}

async fn load_table_design(
    conn: &ActiveConnection,
    endpoint: &DataEndpoint,
) -> Result<TableDesignDraft, AppError> {
    ensure_sql_engine(conn.db_type)?;
    if endpoint.table.trim().is_empty() {
        return Err(AppError::InvalidInput("Table name cannot be empty".into()));
    }
    match &conn.backend {
        DriverBackend::Mysql(pool) => {
            mysql::get_table_design(pool, &endpoint.database, endpoint.table.trim()).await
        }
        DriverBackend::Postgres(handle) => {
            postgres::get_table_design(
                handle,
                &endpoint.database,
                endpoint.schema.as_deref(),
                endpoint.table.trim(),
            )
            .await
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::get_table_design(handle, &endpoint.database, endpoint.table.trim()).await
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => unreachable!(),
    }
}

pub async fn inspect_table_keys(
    conn: &ActiveConnection,
    endpoint: &DataEndpoint,
) -> Result<TableKeySuggestion, AppError> {
    let draft = load_table_design(conn, endpoint).await?;
    let columns = draft.columns.iter().map(|c| c.name.trim().to_string()).collect();
    let primary_key = draft
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.trim().to_string())
        .collect();
    let unique_keys = draft
        .indexes
        .iter()
        .filter(|idx| idx.unique && !idx.columns.is_empty())
        .map(|idx| idx.columns.iter().map(|c| c.trim().to_string()).collect())
        .collect();

    Ok(TableKeySuggestion {
        columns,
        primary_key,
        unique_keys,
    })
}

struct AlignedSchema {
    source_cols: Vec<String>,
    target_cols: Vec<String>,
    key_indices: Vec<usize>,
    source_only_columns: Vec<String>,
    target_only_columns: Vec<String>,
}

fn align_columns(
    source_draft: &TableDesignDraft,
    target_draft: &TableDesignDraft,
    options: &DataDiffOptions,
) -> Result<AlignedSchema, AppError> {
    let src_names: Vec<String> = source_draft
        .columns
        .iter()
        .map(|c| c.name.trim().to_string())
        .collect();
    let tgt_names: Vec<String> = target_draft
        .columns
        .iter()
        .map(|c| c.name.trim().to_string())
        .collect();

    // Match exact names first, then case-insensitive fallback.
    let mut tgt_exact: HashMap<&str, usize> = HashMap::new();
    let mut tgt_lower: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, name) in tgt_names.iter().enumerate() {
        tgt_exact.insert(name.as_str(), idx);
        tgt_lower.entry(name.to_ascii_lowercase()).or_default().push(idx);
    }

    let mut matched_tgt: HashSet<usize> = HashSet::new();
    let mut common_pairs: Vec<(String, String)> = Vec::new();
    let mut source_only_columns: Vec<String> = Vec::new();

    for src in &src_names {
        let matched = tgt_exact
            .get(src.as_str())
            .copied()
            .filter(|i| !matched_tgt.contains(i))
            .or_else(|| {
                tgt_lower
                    .get(&src.to_ascii_lowercase())
                    .and_then(|list| list.iter().copied().find(|i| !matched_tgt.contains(i)))
            });
        if let Some(ti) = matched {
            matched_tgt.insert(ti);
            common_pairs.push((src.clone(), tgt_names[ti].clone()));
        } else {
            source_only_columns.push(src.clone());
        }
    }

    let target_only_columns: Vec<String> = tgt_names
        .iter()
        .enumerate()
        .filter(|(i, _)| !matched_tgt.contains(i))
        .map(|(_, n)| n.clone())
        .collect();

    if common_pairs.is_empty() {
        return Err(AppError::InvalidInput(
            "Source and target tables share no matching columns".into(),
        ));
    }

    let find_common_idx = |col: &str| -> Option<usize> {
        let trimmed = col.trim();
        common_pairs
            .iter()
            .position(|(_, t)| t == trimmed)
            .or_else(|| {
                common_pairs
                    .iter()
                    .position(|(s, _)| s == trimmed)
            })
            .or_else(|| {
                let lower = trimmed.to_ascii_lowercase();
                common_pairs
                    .iter()
                    .position(|(s, t)| t.to_ascii_lowercase() == lower || s.to_ascii_lowercase() == lower)
            })
    };

    // Resolve key columns: explicit user selection -> target PK -> source PK -> target unique index.
    let key_indices: Vec<usize> = if !options.key_columns.is_empty() {
        let mut idxs = Vec::new();
        let mut seen = HashSet::new();
        for kc in &options.key_columns {
            let trimmed = kc.trim();
            if trimmed.is_empty() {
                continue;
            }
            let pos = find_common_idx(trimmed).ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "Key column '{trimmed}' does not exist in both source and target tables"
                ))
            })?;
            if seen.insert(pos) {
                idxs.push(pos);
            }
        }
        if idxs.is_empty() {
            return Err(AppError::InvalidInput(
                "Please select at least one valid key column".into(),
            ));
        }
        idxs
    } else {
        let tgt_pk: Vec<String> = target_draft
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| c.name.trim().to_string())
            .collect();
        let src_pk: Vec<String> = source_draft
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| c.name.trim().to_string())
            .collect();

        let map_all = |cols: &[String]| -> Option<Vec<usize>> {
            if cols.is_empty() {
                return None;
            }
            let mut idxs = Vec::with_capacity(cols.len());
            for c in cols {
                idxs.push(find_common_idx(c)?);
            }
            Some(idxs)
        };

        map_all(&tgt_pk)
            .or_else(|| map_all(&src_pk))
            .or_else(|| {
                target_draft
                    .indexes
                    .iter()
                    .filter(|idx| idx.unique && !idx.columns.is_empty())
                    .find_map(|idx| map_all(&idx.columns))
            })
            .ok_or_else(|| {
                AppError::InvalidInput(
                    "No primary key or unique index found in common columns; please choose key columns manually in Keys & Columns"
                        .into(),
                )
            })?
    };

    let key_set: HashSet<usize> = key_indices.iter().copied().collect();
    let ignore_lower: HashSet<String> = options
        .ignore_columns
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut source_cols = Vec::new();
    let mut target_cols = Vec::new();
    let mut final_key_indices = Vec::with_capacity(key_indices.len());
    let mut old_to_new: HashMap<usize, usize> = HashMap::new();

    for (old_idx, (src, tgt)) in common_pairs.into_iter().enumerate() {
        let is_key = key_set.contains(&old_idx);
        let ignored = !is_key
            && (ignore_lower.contains(&tgt.to_ascii_lowercase())
                || ignore_lower.contains(&src.to_ascii_lowercase()));
        if ignored {
            continue;
        }
        let new_idx = target_cols.len();
        old_to_new.insert(old_idx, new_idx);
        source_cols.push(src);
        target_cols.push(tgt);
    }

    for k in key_indices {
        if let Some(&mapped) = old_to_new.get(&k) {
            final_key_indices.push(mapped);
        }
    }

    Ok(AlignedSchema {
        source_cols,
        target_cols,
        key_indices: final_key_indices,
        source_only_columns,
        target_only_columns,
    })
}

/// Normalizes a decimal/integer string to a canonical numeric representation so
/// `"10.50"` == `"10.5"`, `"-0.00"` == `"0"`, and `"+42"` == `"42"`.
fn normalize_numeric_str(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let negative = if let Some(rest) = s.strip_prefix('-') {
        s = rest;
        true
    } else if let Some(rest) = s.strip_prefix('+') {
        s = rest;
        false
    } else {
        false
    };

    // Only normalize plain fixed-point decimal strings; fall back to f64 for scientific notation.
    if s.contains('e') || s.contains('E') {
        let f = raw.trim().parse::<f64>().ok()?;
        if !f.is_finite() {
            return None;
        }
        let v = if f == 0.0 { 0.0 } else { f };
        return Some(format!("{v}"));
    }

    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, f),
        None => (s, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }

    let trimmed_int = int_part.trim_start_matches('0');
    let norm_int = if trimmed_int.is_empty() {
        "0"
    } else {
        trimmed_int
    };
    let norm_frac = frac_part.trim_end_matches('0');
    let is_zero = norm_int == "0" && norm_frac.is_empty();
    let sign = if negative && !is_zero { "-" } else { "" };

    if norm_frac.is_empty() {
        Some(format!("{sign}{norm_int}"))
    } else {
        Some(format!("{sign}{norm_int}.{norm_frac}"))
    }
}

fn normalize_datetime_str(raw: &str) -> String {
    let trimmed = raw.trim();
    // Normalize ISO 'T' separator to space for cross-engine comparison (`2026-01-01T12:00:00` == `2026-01-01 12:00:00`).
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 19
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b'T' || bytes[10] == b' ')
        && bytes[13] == b':'
        && bytes[16] == b':'
    {
        let mut out = trimmed.to_string();
        if bytes[10] == b'T' {
            out.replace_range(10..11, " ");
        }
        return out;
    }
    trimmed.to_string()
}

fn bool_as_int_str(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

pub fn cells_equal(a: &CellValue, b: &CellValue, ignore_whitespace: bool) -> bool {
    match (a, b) {
        (CellValue::Null, CellValue::Null) => true,
        (CellValue::Null, _) | (_, CellValue::Null) => false,
        (CellValue::Bool(x), CellValue::Bool(y)) => x == y,
        (CellValue::Bool(x), CellValue::Int(y)) | (CellValue::Int(y), CellValue::Bool(x)) => {
            normalize_numeric_str(y).as_deref() == Some(bool_as_int_str(*x))
        }
        (CellValue::Int(x), CellValue::Int(y))
        | (CellValue::Decimal(x), CellValue::Decimal(y))
        | (CellValue::Int(x), CellValue::Decimal(y))
        | (CellValue::Decimal(x), CellValue::Int(y)) => {
            match (normalize_numeric_str(x), normalize_numeric_str(y)) {
                (Some(nx), Some(ny)) => nx == ny,
                _ => x.trim() == y.trim(),
            }
        }
        (CellValue::Float(x), CellValue::Float(y)) => {
            if x == y {
                true
            } else {
                x.to_bits() == y.to_bits()
            }
        }
        (CellValue::Float(x), CellValue::Int(y))
        | (CellValue::Int(y), CellValue::Float(x))
        | (CellValue::Float(x), CellValue::Decimal(y))
        | (CellValue::Decimal(y), CellValue::Float(x)) => {
            if let Ok(fy) = y.trim().parse::<f64>() {
                (*x == 0.0 && fy == 0.0) || *x == fy
            } else {
                false
            }
        }
        (CellValue::Json(x), CellValue::Json(y))
        | (CellValue::Json(x), CellValue::Text(y))
        | (CellValue::Text(y), CellValue::Json(x)) => {
            match (
                serde_json::from_str::<serde_json::Value>(x),
                serde_json::from_str::<serde_json::Value>(y),
            ) {
                (Ok(vx), Ok(vy)) => vx == vy,
                _ => {
                    if ignore_whitespace {
                        x.trim() == y.trim()
                    } else {
                        x == y
                    }
                }
            }
        }
        (CellValue::DateTime(x), CellValue::DateTime(y))
        | (CellValue::DateTime(x), CellValue::Text(y))
        | (CellValue::Text(y), CellValue::DateTime(x)) => {
            normalize_datetime_str(x) == normalize_datetime_str(y)
        }
        (CellValue::Bytes(x), CellValue::Bytes(y)) => x.eq_ignore_ascii_case(y),
        (CellValue::Text(x), CellValue::Text(y)) => {
            if ignore_whitespace {
                x.trim() == y.trim()
            } else {
                x == y
            }
        }
        // Fallback string comparison for uncommon cross-engine pairs (e.g., Int vs Text).
        (CellValue::Text(t), other) | (other, CellValue::Text(t)) => {
            let other_str = cell_to_display_str(other);
            if ignore_whitespace {
                t.trim() == other_str.trim()
            } else {
                t == &other_str
            }
        }
        _ => false,
    }
}

fn cell_to_display_str(cell: &CellValue) -> String {
    match cell {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => b.to_string(),
        CellValue::Int(s) | CellValue::Decimal(s) | CellValue::Text(s) | CellValue::Json(s) => {
            s.clone()
        }
        CellValue::DateTime(s) => normalize_datetime_str(s),
        CellValue::Float(f) => {
            if *f == 0.0 {
                "0".into()
            } else {
                f.to_string()
            }
        }
        CellValue::Bytes(h) => h.to_ascii_lowercase(),
    }
}

fn canonical_key_tuple(row: &[CellValue], key_indices: &[usize]) -> Vec<Option<String>> {
    key_indices
        .iter()
        .map(|&idx| match row.get(idx).unwrap_or(&CellValue::Null) {
            CellValue::Null => None,
            CellValue::Bool(b) => Some(bool_as_int_str(*b).to_string()),
            CellValue::Int(s) | CellValue::Decimal(s) => {
                Some(normalize_numeric_str(s).unwrap_or_else(|| s.trim().to_string()))
            }
            CellValue::Float(f) => Some(if *f == 0.0 {
                "0".to_string()
            } else {
                f.to_string()
            }),
            CellValue::DateTime(s) => Some(normalize_datetime_str(s)),
            CellValue::Bytes(h) => Some(h.to_ascii_lowercase()),
            CellValue::Text(s) | CellValue::Json(s) => Some(s.clone()),
        })
        .collect()
}

fn format_key_display(key_cols: &[String], key_indices: &[usize], row: &[CellValue]) -> String {
    key_cols
        .iter()
        .zip(key_indices.iter())
        .map(|(col, &idx)| {
            let val = cell_to_display_str(row.get(idx).unwrap_or(&CellValue::Null));
            format!("{col}={val}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn cell_to_column_value(
    col: &str,
    cell: &CellValue,
    target_engine: DbType,
) -> Result<ColumnValueInput, AppError> {
    let val = match cell {
        CellValue::Null => {
            return Ok(ColumnValueInput {
                column: col.to_string(),
                value: None,
                is_null: true,
            });
        }
        CellValue::Bool(b) => {
            if target_engine == DbType::Postgres {
                if *b {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            } else {
                bool_as_int_str(*b).to_string()
            }
        }
        CellValue::Int(s)
        | CellValue::Decimal(s)
        | CellValue::Text(s)
        | CellValue::Json(s)
        | CellValue::DateTime(s) => s.clone(),
        CellValue::Float(f) => f.to_string(),
        CellValue::Bytes(_) => {
            return Err(AppError::InvalidInput(format!(
                "Binary/BLOB column '{col}' cannot be synced directly; add it to Ignore Columns to sync other columns"
            )));
        }
    };
    Ok(ColumnValueInput {
        column: col.to_string(),
        value: Some(val),
        is_null: false,
    })
}

fn build_key_inputs(
    compare_cols: &[String],
    key_indices: &[usize],
    row: &[CellValue],
    target_engine: DbType,
) -> Result<Vec<ColumnValueInput>, AppError> {
    key_indices
        .iter()
        .map(|&idx| {
            let col = &compare_cols[idx];
            cell_to_column_value(col, row.get(idx).unwrap_or(&CellValue::Null), target_engine)
        })
        .collect()
}

/// Pure row-level diff summary returned by `diff_table_rows`.
pub struct RowDiffSummary {
    pub rows: Vec<DataDiffRow>,
    pub insert_count: usize,
    pub update_count: usize,
    pub delete_count: usize,
    pub identical_count: usize,
    pub diff_rows_truncated: bool,
}

/// Pure row-level diff engine comparing aligned source and target rows by key columns.
#[allow(clippy::too_many_arguments)]
pub fn diff_table_rows(
    target_engine: DbType,
    compare_cols: &[String],
    key_indices: &[usize],
    source_rows: Vec<Vec<CellValue>>,
    target_rows: Vec<Vec<CellValue>>,
    options: &DataDiffOptions,
) -> Result<RowDiffSummary, AppError> {
    if key_indices.is_empty() {
        return Err(AppError::InvalidInput(
            "At least one key column is required".into(),
        ));
    }
    let key_names: Vec<String> = key_indices
        .iter()
        .map(|&i| compare_cols[i].clone())
        .collect();
    let key_label = key_names.join(", ");
    let key_set: HashSet<usize> = key_indices.iter().copied().collect();
    let max_diff = options.max_diff_rows.clamp(100, HARD_MAX_DIFF_ROWS);

    let mut src_map: BTreeMap<Vec<Option<String>>, Vec<CellValue>> = BTreeMap::new();
    for row in source_rows {
        let key = canonical_key_tuple(&row, key_indices);
        if src_map.contains_key(&key) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate key detected in source table for key ({key_label}) — select a unique key column set"
            )));
        }
        src_map.insert(key, row);
    }

    let mut tgt_map: BTreeMap<Vec<Option<String>>, Vec<CellValue>> = BTreeMap::new();
    for row in target_rows {
        let key = canonical_key_tuple(&row, key_indices);
        if tgt_map.contains_key(&key) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate key detected in target table for key ({key_label}) — select a unique key column set"
            )));
        }
        tgt_map.insert(key, row);
    }

    let mut diff_rows = Vec::new();
    let mut insert_count = 0usize;
    let mut update_count = 0usize;
    let mut delete_count = 0usize;
    let mut identical_count = 0usize;
    let mut diff_rows_truncated = false;

    for (key, src_row) in &src_map {
        match tgt_map.get(key) {
            None => {
                insert_count += 1;
                if options.include_inserts {
                    if diff_rows.len() < max_diff {
                        let key_values =
                            build_key_inputs(compare_cols, key_indices, src_row, target_engine)?;
                        let values = compare_cols
                            .iter()
                            .enumerate()
                            .map(|(idx, col)| {
                                cell_to_column_value(
                                    col,
                                    src_row.get(idx).unwrap_or(&CellValue::Null),
                                    target_engine,
                                )
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        let key_display = format_key_display(&key_names, key_indices, src_row);
                        diff_rows.push(DataDiffRow {
                            id: format!("ins:{}", diff_rows.len()),
                            kind: DataRowDiffKind::Insert,
                            key_display,
                            key_values,
                            source_values: Some(src_row.clone()),
                            target_values: None,
                            changed_indices: (0..compare_cols.len()).collect(),
                            mutation: TableMutation::Insert { values },
                        });
                    } else {
                        diff_rows_truncated = true;
                    }
                }
            }
            Some(tgt_row) => {
                let mut changed_indices = Vec::new();
                for idx in 0..compare_cols.len() {
                    if key_set.contains(&idx) {
                        continue;
                    }
                    let sc = src_row.get(idx).unwrap_or(&CellValue::Null);
                    let tc = tgt_row.get(idx).unwrap_or(&CellValue::Null);
                    if !cells_equal(sc, tc, options.ignore_whitespace) {
                        changed_indices.push(idx);
                    }
                }
                if changed_indices.is_empty() {
                    identical_count += 1;
                } else {
                    update_count += 1;
                    if options.include_updates {
                        if diff_rows.len() < max_diff {
                            let key_values = build_key_inputs(
                                compare_cols,
                                key_indices,
                                tgt_row,
                                target_engine,
                            )?;
                            let changes = changed_indices
                                .iter()
                                .map(|&idx| {
                                    cell_to_column_value(
                                        &compare_cols[idx],
                                        src_row.get(idx).unwrap_or(&CellValue::Null),
                                        target_engine,
                                    )
                                })
                                .collect::<Result<Vec<_>, _>>()?;
                            let key_display =
                                format_key_display(&key_names, key_indices, tgt_row);
                            diff_rows.push(DataDiffRow {
                                id: format!("upd:{}", diff_rows.len()),
                                kind: DataRowDiffKind::Update,
                                key_display,
                                key_values: key_values.clone(),
                                source_values: Some(src_row.clone()),
                                target_values: Some(tgt_row.clone()),
                                changed_indices,
                                mutation: TableMutation::Update {
                                    pk: key_values,
                                    changes,
                                },
                            });
                        } else {
                            diff_rows_truncated = true;
                        }
                    }
                }
            }
        }
    }

    for (key, tgt_row) in &tgt_map {
        if !src_map.contains_key(key) {
            delete_count += 1;
            if options.include_deletes {
                if diff_rows.len() < max_diff {
                    let key_values =
                        build_key_inputs(compare_cols, key_indices, tgt_row, target_engine)?;
                    let key_display = format_key_display(&key_names, key_indices, tgt_row);
                    diff_rows.push(DataDiffRow {
                        id: format!("del:{}", diff_rows.len()),
                        kind: DataRowDiffKind::Delete,
                        key_display,
                        key_values: key_values.clone(),
                        source_values: None,
                        target_values: Some(tgt_row.clone()),
                        changed_indices: Vec::new(),
                        mutation: TableMutation::Delete { pk: key_values },
                    });
                } else {
                    diff_rows_truncated = true;
                }
            }
        }
    }

    Ok(RowDiffSummary {
        rows: diff_rows,
        insert_count,
        update_count,
        delete_count,
        identical_count,
        diff_rows_truncated,
    })
}

fn check_cancelled(cancel_flag: &AtomicBool) -> Result<(), AppError> {
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(AppError::InvalidInput("Data comparison cancelled".into()));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn fetch_endpoint_rows<F>(
    conn: &ActiveConnection,
    endpoint: &DataEndpoint,
    columns: &[String],
    key_indices: &[usize],
    max_rows: usize,
    task_id: &str,
    cancel_flag: &Arc<AtomicBool>,
    label: &str,
    on_progress: &F,
) -> Result<(Vec<Vec<CellValue>>, bool), AppError>
where
    F: Fn(TransferProgress) + Send + Sync + 'static,
{
    check_cancelled(cancel_flag)?;
    let limit_plus_one = max_rows + 1;
    let mut last_emit = Instant::now();

    match &conn.backend {
        DriverBackend::Mysql(pool) => {
            let db_q = quote_mysql_ident(&endpoint.database)?;
            let tbl_q = quote_mysql_ident(endpoint.table.trim())?;
            let col_list = columns
                .iter()
                .map(|c| quote_mysql_ident(c))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let order_list = key_indices
                .iter()
                .map(|&i| quote_mysql_ident(&columns[i]))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let sql = format!(
                "SELECT {col_list} FROM {db_q}.{tbl_q} ORDER BY {order_list} LIMIT {limit_plus_one}"
            );

            let mut db_conn = pool
                .get_conn()
                .await
                .map_err(|e| AppError::Driver(format!("MySQL connection error: {e}")))?;
            let mut result = db_conn
                .query_iter(sql)
                .await
                .map_err(|e| AppError::Driver(format!("MySQL data diff query failed: {e}")))?;
            let col_specs: Vec<Column> = result.columns_ref().to_vec();
            let mut rows = Vec::new();
            let mut truncated = false;

            while let Some(row) = result
                .next()
                .await
                .map_err(|e| AppError::Driver(format!("Failed reading MySQL row: {e}")))?
            {
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                if rows.len() % 100 == 0 {
                    if cancel_flag.load(Ordering::Relaxed) {
                        drop(result);
                        drop(db_conn);
                        return Err(AppError::InvalidInput("Data comparison cancelled".into()));
                    }
                    if last_emit.elapsed() >= PROGRESS_INTERVAL {
                        on_progress(TransferProgress {
                            task_id: task_id.to_string(),
                            direction: "export".into(),
                            processed_rows: rows.len() as u64,
                            total_rows: Some(max_rows as u64),
                            bytes_processed: 0,
                            current_item: Some(label.to_string()),
                            done: false,
                            cancelled: false,
                            error: None,
                        });
                        last_emit = Instant::now();
                    }
                }
                let raw = row.unwrap();
                let mut cells = Vec::with_capacity(col_specs.len());
                for (idx, val) in raw.into_iter().enumerate() {
                    cells.push(mysql::value_to_cell(val, &col_specs[idx]));
                }
                rows.push(cells);
            }
            let _ = result.drop_result().await;
            Ok((rows, truncated))
        }
        DriverBackend::Postgres(handle) => {
            let tbl_q = postgres::quote_pg_table(endpoint.schema.as_deref(), endpoint.table.trim())?;
            let col_list = columns
                .iter()
                .map(|c| quote_double_ident(c))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let order_list = key_indices
                .iter()
                .map(|&i| quote_double_ident(&columns[i]))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let sql = format!(
                "SELECT {col_list} FROM {tbl_q} ORDER BY {order_list} LIMIT {limit_plus_one}"
            );

            let client = handle.get_client(Some(&endpoint.database)).await?;
            let raw_rows = client
                .query(&sql, &[])
                .await
                .map_err(|e| AppError::Driver(format!("PostgreSQL data diff query failed: {e}")))?;

            let truncated = raw_rows.len() > max_rows;
            let mut rows = Vec::with_capacity(raw_rows.len().min(max_rows));
            for (r_idx, r) in raw_rows.into_iter().take(max_rows).enumerate() {
                if r_idx % 100 == 0 {
                    check_cancelled(cancel_flag)?;
                    if last_emit.elapsed() >= PROGRESS_INTERVAL {
                        on_progress(TransferProgress {
                            task_id: task_id.to_string(),
                            direction: "export".into(),
                            processed_rows: r_idx as u64,
                            total_rows: Some(max_rows as u64),
                            bytes_processed: 0,
                            current_item: Some(label.to_string()),
                            done: false,
                            cancelled: false,
                            error: None,
                        });
                        last_emit = Instant::now();
                    }
                }
                let mut cells = Vec::with_capacity(r.len());
                for idx in 0..r.len() {
                    let v: PgAnyValue = r.try_get(idx).map_err(|e| {
                        AppError::Driver(format!("Failed decoding PG column {idx}: {e}"))
                    })?;
                    cells.push(v.0);
                }
                rows.push(cells);
            }
            Ok((rows, truncated))
        }
        DriverBackend::Sqlite(handle) => {
            let db_raw = endpoint.database.trim().to_string();
            let tbl_raw = endpoint.table.trim().to_string();
            let cols = columns.to_vec();
            let keys = key_indices.to_vec();
            let flag = cancel_flag.clone();

            handle
                .run(move |conn| {
                    let db_q = quote_double_ident(if db_raw.is_empty() { "main" } else { &db_raw })?;
                    let tbl_q = quote_double_ident(&tbl_raw)?;
                    let col_list = cols
                        .iter()
                        .map(|c| quote_double_ident(c))
                        .collect::<Result<Vec<_>, _>>()?
                        .join(", ");
                    let order_list = keys
                        .iter()
                        .map(|&i| quote_double_ident(&cols[i]))
                        .collect::<Result<Vec<_>, _>>()?
                        .join(", ");
                    let sql = format!(
                        "SELECT {col_list} FROM {db_q}.{tbl_q} ORDER BY {order_list} LIMIT {limit_plus_one}"
                    );

                    let mut stmt = conn
                        .prepare(&sql)
                        .map_err(|e| AppError::Driver(format!("SQLite data diff query failed: {e}")))?;
                    let col_count = cols.len();
                    let mut iter = stmt
                        .query([])
                        .map_err(|e| AppError::Driver(format!("SQLite query failed: {e}")))?;
                    let mut rows = Vec::new();
                    let mut truncated = false;
                    while let Some(r) = iter
                        .next()
                        .map_err(|e| AppError::Driver(format!("SQLite row read failed: {e}")))?
                    {
                        if rows.len() >= max_rows {
                            truncated = true;
                            break;
                        }
                        if rows.len() % 100 == 0 {
                            check_cancelled(&flag)?;
                        }
                        let mut cells = Vec::with_capacity(col_count);
                        for idx in 0..col_count {
                            let vr = r.get_ref(idx).map_err(|e| {
                                AppError::Driver(format!("SQLite cell read failed: {e}"))
                            })?;
                            cells.push(sqlite::value_ref_to_cell(vr));
                        }
                        rows.push(cells);
                    }
                    Ok((rows, truncated))
                })
                .await
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn compare_table_data<F>(
    source_conn: &ActiveConnection,
    source: &DataEndpoint,
    target_conn: &ActiveConnection,
    target: &DataEndpoint,
    options: &DataDiffOptions,
    task_id: &str,
    cancel_flag: &Arc<AtomicBool>,
    on_progress: F,
) -> Result<DataDiffResult, AppError>
where
    F: Fn(TransferProgress) + Send + Sync + 'static,
{
    ensure_sql_engine(source_conn.db_type)?;
    ensure_sql_engine(target_conn.db_type)?;
    let started = Instant::now();
    let max_rows = options
        .max_rows_per_side
        .clamp(100, HARD_MAX_ROWS_PER_SIDE);

    let (src_draft, tgt_draft) = tokio::try_join!(
        load_table_design(source_conn, source),
        load_table_design(target_conn, target),
    )?;
    check_cancelled(cancel_flag)?;

    let aligned = align_columns(&src_draft, &tgt_draft, options)?;
    let key_columns: Vec<String> = aligned
        .key_indices
        .iter()
        .map(|&i| aligned.target_cols[i].clone())
        .collect();

    let src_label = format!("source: {}", source.table);
    let tgt_label = format!("target: {}", target.table);

    let (src_rows, src_truncated) = fetch_endpoint_rows(
        source_conn,
        source,
        &aligned.source_cols,
        &aligned.key_indices,
        max_rows,
        task_id,
        cancel_flag,
        &src_label,
        &on_progress,
    )
    .await?;
    check_cancelled(cancel_flag)?;

    let (tgt_rows, tgt_truncated) = fetch_endpoint_rows(
        target_conn,
        target,
        &aligned.target_cols,
        &aligned.key_indices,
        max_rows,
        task_id,
        cancel_flag,
        &tgt_label,
        &on_progress,
    )
    .await?;
    check_cancelled(cancel_flag)?;

    let source_row_count = src_rows.len();
    let target_row_count = tgt_rows.len();

    let summary = diff_table_rows(
        target_conn.db_type,
        &aligned.target_cols,
        &aligned.key_indices,
        src_rows,
        tgt_rows,
        options,
    )?;

    // Suppress false DELETEs when source rows were truncated: a row missing from the
    // truncated source snapshot may still exist in the source table.
    let (mut rows, mut delete_count) = (summary.rows, summary.delete_count);
    if src_truncated {
        rows.retain(|r| r.kind != DataRowDiffKind::Delete);
        delete_count = 0;
    }

    on_progress(TransferProgress {
        task_id: task_id.to_string(),
        direction: "export".into(),
        processed_rows: (source_row_count + target_row_count) as u64,
        total_rows: None,
        bytes_processed: 0,
        current_item: None,
        done: true,
        cancelled: false,
        error: None,
    });

    Ok(DataDiffResult {
        source_engine: source_conn.db_type.as_str().to_string(),
        target_engine: target_conn.db_type.as_str().to_string(),
        key_columns,
        compare_columns: aligned.target_cols,
        source_only_columns: aligned.source_only_columns,
        target_only_columns: aligned.target_only_columns,
        source_row_count,
        target_row_count,
        source_truncated: src_truncated,
        target_truncated: tgt_truncated,
        diff_rows_truncated: summary.diff_rows_truncated,
        insert_count: summary.insert_count,
        update_count: summary.update_count,
        delete_count,
        identical_count: summary.identical_count,
        rows,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Orders mutations as Delete → Update → Insert (preserving relative order within
/// each group) so secondary UNIQUE constraints freed by deleted rows do not conflict
/// with subsequently inserted rows inside the same transaction.
fn order_mutations_for_sync(mutations: &[TableMutation]) -> Vec<TableMutation> {
    let mut deletes = Vec::new();
    let mut updates = Vec::new();
    let mut inserts = Vec::new();
    for m in mutations {
        match m {
            TableMutation::Delete { .. } => deletes.push(m.clone()),
            TableMutation::Update { .. } => updates.push(m.clone()),
            TableMutation::Insert { .. } => inserts.push(m.clone()),
        }
    }
    let mut ordered = Vec::with_capacity(mutations.len());
    ordered.extend(deletes);
    ordered.extend(updates);
    ordered.extend(inserts);
    ordered
}

pub fn preview_sync_sql(
    target_engine: DbType,
    target: &DataEndpoint,
    mutations: &[TableMutation],
) -> Result<Vec<String>, AppError> {
    ensure_sql_engine(target_engine)?;
    if mutations.is_empty() {
        return Ok(Vec::new());
    }
    if mutations.len() > MAX_SYNC_MUTATIONS {
        return Err(AppError::InvalidInput(format!(
            "Too many mutations ({}); maximum allowed is {MAX_SYNC_MUTATIONS}",
            mutations.len()
        )));
    }
    let ordered = order_mutations_for_sync(mutations);
    match target_engine {
        DbType::Mysql | DbType::Mariadb => {
            mutate::preview_mutations_sql(&target.database, target.table.trim(), &ordered)
        }
        DbType::Postgres => {
            postgres::preview_mutations_sql(target.schema.as_deref(), target.table.trim(), &ordered)
        }
        DbType::Sqlite => {
            sqlite::preview_mutations_sql(&target.database, target.table.trim(), &ordered)
        }
        DbType::Redis | DbType::Clickhouse | DbType::Mssql | DbType::Mongo => unreachable!(),
    }
}

pub async fn apply_sync_mutations(
    target_conn: &ActiveConnection,
    target: &DataEndpoint,
    mutations: &[TableMutation],
    confirm_destructive: bool,
) -> Result<DataSyncApplyResult, AppError> {
    ensure_sql_engine(target_conn.db_type)?;
    if target_conn.read_only {
        return Err(AppError::InvalidInput(
            "Target connection is read-only; data sync blocked".into(),
        ));
    }
    if mutations.is_empty() {
        return Err(AppError::InvalidInput("No sync rows selected".into()));
    }
    if mutations.len() > MAX_SYNC_MUTATIONS {
        return Err(AppError::InvalidInput(format!(
            "Too many mutations ({}); maximum allowed is {MAX_SYNC_MUTATIONS}",
            mutations.len()
        )));
    }

    let ordered = order_mutations_for_sync(mutations);
    let delete_count = ordered
        .iter()
        .filter(|m| matches!(m, TableMutation::Delete { .. }))
        .count();
    if delete_count > 0 && !confirm_destructive {
        return Err(AppError::InvalidInput(format!(
            "DESTRUCTIVE_DATA_SYNC:{delete_count}"
        )));
    }

    let res = match &target_conn.backend {
        DriverBackend::Mysql(pool) => {
            mutate::apply_mutations(pool, false, &target.database, target.table.trim(), &ordered)
                .await?
        }
        DriverBackend::Postgres(handle) => {
            postgres::apply_mutations(
                handle,
                false,
                &target.database,
                target.schema.as_deref(),
                target.table.trim(),
                &ordered,
            )
            .await?
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::apply_mutations(
                handle,
                false,
                &target.database,
                target.table.trim(),
                &ordered,
            )
            .await?
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => unreachable!(),
    };

    Ok(DataSyncApplyResult {
        inserted: res.inserted,
        updated: res.updated,
        deleted: res.deleted,
        duration_ms: res.duration_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::ConnectionConfig;

    #[test]
    fn cells_equal_handles_cross_engine_normalizations() {
        assert!(cells_equal(&CellValue::Null, &CellValue::Null, false));
        assert!(!cells_equal(&CellValue::Null, &CellValue::Text("".into()), false));
        assert!(cells_equal(
            &CellValue::Bool(true),
            &CellValue::Int("1".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Bool(false),
            &CellValue::Int("0".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Decimal("10.50".into()),
            &CellValue::Decimal("10.5".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Int("10".into()),
            &CellValue::Decimal("10.00".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Decimal("-0.00".into()),
            &CellValue::Int("0".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Json(r#"{"a":1,"b":2}"#.into()),
            &CellValue::Text(r#"{"b": 2, "a": 1}"#.into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::DateTime("2027-01-01T12:30:00".into()),
            &CellValue::Text("2027-01-01 12:30:00".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Bytes("0xDEADBEEF".into()),
            &CellValue::Bytes("0xdeadbeef".into()),
            false
        ));
        assert!(!cells_equal(
            &CellValue::Text("hello ".into()),
            &CellValue::Text("hello".into()),
            false
        ));
        assert!(cells_equal(
            &CellValue::Text("hello ".into()),
            &CellValue::Text("hello".into()),
            true
        ));
    }

    #[test]
    fn diff_table_rows_detects_insert_update_delete_and_guards() {
        let cols = vec!["id".into(), "name".into(), "amount".into(), "active".into()];
        let src = vec![
            vec![
                CellValue::Int("1".into()),
                CellValue::Text("Alice".into()),
                CellValue::Decimal("10.50".into()),
                CellValue::Bool(true),
            ],
            vec![
                CellValue::Int("2".into()),
                CellValue::Text("Bob Updated".into()),
                CellValue::Decimal("20.00".into()),
                CellValue::Bool(false),
            ],
            vec![
                CellValue::Int("3".into()),
                CellValue::Text("Charlie".into()),
                CellValue::Decimal("30.00".into()),
                CellValue::Bool(true),
            ],
        ];
        let tgt = vec![
            vec![
                CellValue::Int("1".into()),
                CellValue::Text("Alice".into()),
                CellValue::Decimal("10.5".into()),
                CellValue::Int("1".into()),
            ],
            vec![
                CellValue::Int("2".into()),
                CellValue::Text("Bob".into()),
                CellValue::Decimal("20.0".into()),
                CellValue::Int("0".into()),
            ],
            vec![
                CellValue::Int("4".into()),
                CellValue::Text("Old".into()),
                CellValue::Decimal("0".into()),
                CellValue::Int("0".into()),
            ],
        ];

        let summary = diff_table_rows(
            DbType::Postgres,
            &cols,
            &[0],
            src,
            tgt,
            &DataDiffOptions::default(),
        )
        .unwrap();
        assert_eq!(
            (
                summary.insert_count,
                summary.update_count,
                summary.delete_count,
                summary.identical_count,
                summary.diff_rows_truncated
            ),
            (1, 1, 1, 1, false)
        );
        let rows = summary.rows;
        assert_eq!(rows.len(), 3);

        let upd_row = rows.iter().find(|r| r.kind == DataRowDiffKind::Update).unwrap();
        assert_eq!(upd_row.changed_indices, vec![1]);
        match &upd_row.mutation {
            TableMutation::Update { changes, .. } => {
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].column, "name");
                assert_eq!(changes[0].value.as_deref(), Some("Bob Updated"));
            }
            _ => panic!("expected update mutation"),
        }

        let ins_row = rows.iter().find(|r| r.kind == DataRowDiffKind::Insert).unwrap();
        match &ins_row.mutation {
            TableMutation::Insert { values } => {
                assert_eq!(values[3].value.as_deref(), Some("true"));
            }
            _ => panic!("expected insert mutation"),
        }

        // Duplicate key rejected
        let dup_src = vec![
            vec![CellValue::Int("1".into()), CellValue::Text("A".into())],
            vec![CellValue::Int("1".into()), CellValue::Text("B".into())],
        ];
        assert!(diff_table_rows(
            DbType::Mysql,
            &["id".into(), "name".into()],
            &[0],
            dup_src,
            vec![],
            &DataDiffOptions::default(),
        )
        .is_err());

        // Bytes column rejected for sync
        let bin_src = vec![vec![
            CellValue::Int("1".into()),
            CellValue::Bytes("0x0102".into()),
        ]];
        assert!(diff_table_rows(
            DbType::Mysql,
            &["id".into(), "blob_col".into()],
            &[0],
            bin_src,
            vec![],
            &DataDiffOptions::default(),
        )
        .is_err());

        // Toggles and max_diff_rows truncation
        let many_src: Vec<Vec<CellValue>> = (0..120)
            .map(|i| vec![CellValue::Int(i.to_string()), CellValue::Text("x".into())])
            .collect();
        let t_summary = diff_table_rows(
            DbType::Sqlite,
            &["id".into(), "val".into()],
            &[0],
            many_src,
            vec![],
            &DataDiffOptions {
                max_diff_rows: 100,
                include_deletes: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(t_summary.insert_count, 120);
        assert_eq!(t_summary.rows.len(), 100);
        assert!(t_summary.diff_rows_truncated);

        // Collision-free IDs for NULL vs literal "NULL" keys
        let null_vs_str = diff_table_rows(
            DbType::Sqlite,
            &["k".into(), "v".into()],
            &[0],
            vec![
                vec![CellValue::Null, CellValue::Text("a".into())],
                vec![CellValue::Text("NULL".into()), CellValue::Text("b".into())],
            ],
            vec![],
            &DataDiffOptions::default(),
        )
        .unwrap();
        assert_eq!(null_vs_str.rows.len(), 2);
        assert_ne!(null_vs_str.rows[0].id, null_vs_str.rows[1].id);

        // order_mutations_for_sync places Delete -> Update -> Insert
        let ordered = order_mutations_for_sync(&[
            TableMutation::Insert {
                values: vec![ColumnValueInput {
                    column: "id".into(),
                    value: Some("3".into()),
                    is_null: false,
                }],
            },
            TableMutation::Update {
                pk: vec![ColumnValueInput {
                    column: "id".into(),
                    value: Some("2".into()),
                    is_null: false,
                }],
                changes: vec![ColumnValueInput {
                    column: "v".into(),
                    value: Some("new".into()),
                    is_null: false,
                }],
            },
            TableMutation::Delete {
                pk: vec![ColumnValueInput {
                    column: "id".into(),
                    value: Some("4".into()),
                    is_null: false,
                }],
            },
        ]);
        assert!(matches!(ordered[0], TableMutation::Delete { .. }));
        assert!(matches!(ordered[1], TableMutation::Update { .. }));
        assert!(matches!(ordered[2], TableMutation::Insert { .. }));
    }

    #[tokio::test]
    async fn sqlite_data_diff_and_sync_end_to_end() {
        let dir = std::env::temp_dir().join(format!("dbcat-data-diff-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("src.db");
        let tgt_path = dir.join("tgt.db");

        let mk_cfg = |id: &str, path: &std::path::Path, ro: bool| ConnectionConfig {
            id: id.into(),
            db_type: DbType::Sqlite,
            host: path.to_string_lossy().into_owned(),
            port: 0,
            username: String::new(),
            password: None,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: ro,
            options: crate::driver::ConnectionOptions::default(),
        };

        let src_cfg = mk_cfg("s", &src_path, false);
        let tgt_cfg = mk_cfg("t", &tgt_path, false);
        let (src_handle, _) = sqlite::open_connection(&src_cfg).await.unwrap();
        let (tgt_handle, _) = sqlite::open_connection(&tgt_cfg).await.unwrap();

        sqlite::execute_statements(
            &src_handle,
            false,
            &[
                "CREATE TABLE \"users\" (\"id\" INTEGER PRIMARY KEY, \"name\" TEXT, \"email\" TEXT UNIQUE, \"score\" REAL)"
                    .into(),
                "INSERT INTO \"users\" VALUES (1, 'Alice', 'alice@example.com', 10.5), (2, 'Bob New', 'bob@example.com', 20.0), (3, 'Charlie', 'reused@example.com', 30.0)"
                    .into(),
            ],
            None,
        )
        .await
        .unwrap();

        sqlite::execute_statements(
            &tgt_handle,
            false,
            &[
                "CREATE TABLE \"users\" (\"id\" INTEGER PRIMARY KEY, \"name\" TEXT, \"email\" TEXT UNIQUE, \"score\" REAL)"
                    .into(),
                "INSERT INTO \"users\" VALUES (1, 'Alice', 'alice@example.com', 10.5), (2, 'Bob Old', 'bob@example.com', 20.0), (4, 'Stale', 'reused@example.com', 0.0)"
                    .into(),
            ],
            None,
        )
        .await
        .unwrap();

        let src_conn = ActiveConnection {
            backend: DriverBackend::Sqlite(src_handle.clone()),
            read_only: false,
            db_type: DbType::Sqlite,
            config: Arc::new(src_cfg),
            local_port: None,
            tunnel: None,
        };
        let tgt_conn = ActiveConnection {
            backend: DriverBackend::Sqlite(tgt_handle.clone()),
            read_only: false,
            db_type: DbType::Sqlite,
            config: Arc::new(tgt_cfg),
            local_port: None,
            tunnel: None,
        };
        let src_ep = DataEndpoint {
            connection_id: "s".into(),
            database: "main".into(),
            schema: None,
            table: "users".into(),
        };
        let tgt_ep = DataEndpoint {
            connection_id: "t".into(),
            database: "main".into(),
            schema: None,
            table: "users".into(),
        };

        let keys = inspect_table_keys(&tgt_conn, &tgt_ep).await.unwrap();
        assert_eq!(keys.primary_key, vec!["id"]);

        let cancel = Arc::new(AtomicBool::new(false));
        let diff = compare_table_data(
            &src_conn,
            &src_ep,
            &tgt_conn,
            &tgt_ep,
            &DataDiffOptions::default(),
            "task-1",
            &cancel,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(
            (
                diff.insert_count,
                diff.update_count,
                diff.delete_count,
                diff.identical_count
            ),
            (1, 1, 1, 1)
        );

        let mutations: Vec<TableMutation> = diff.rows.iter().map(|r| r.mutation.clone()).collect();
        let sql_preview = preview_sync_sql(DbType::Sqlite, &tgt_ep, &mutations).unwrap();
        assert_eq!(sql_preview.len(), 3);

        // Read-only guard
        let tgt_ro = ActiveConnection {
            read_only: true,
            ..tgt_conn.clone()
        };
        assert!(apply_sync_mutations(&tgt_ro, &tgt_ep, &mutations, true)
            .await
            .is_err());

        // Destructive DELETE guard
        let err = apply_sync_mutations(&tgt_conn, &tgt_ep, &mutations, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("DESTRUCTIVE_DATA_SYNC:1"));

        // Confirmed atomic sync
        let applied = apply_sync_mutations(&tgt_conn, &tgt_ep, &mutations, true)
            .await
            .unwrap();
        assert_eq!((applied.inserted, applied.updated, applied.deleted), (1, 1, 1));

        // Re-compare must show 0 diffs and 3 identical rows
        let after = compare_table_data(
            &src_conn,
            &src_ep,
            &tgt_conn,
            &tgt_ep,
            &DataDiffOptions::default(),
            "task-2",
            &cancel,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(
            (
                after.insert_count,
                after.update_count,
                after.delete_count,
                after.identical_count
            ),
            (0, 0, 0, 3)
        );

        drop(src_conn);
        drop(tgt_conn);
        drop(src_handle);
        drop(tgt_handle);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
