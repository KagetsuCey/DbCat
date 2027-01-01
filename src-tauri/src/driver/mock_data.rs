use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use chrono::{Duration as ChronoDuration, NaiveDate, NaiveDateTime};
use mysql_async::prelude::Queryable;
use mysql_async::Value as MysqlValue;
use rusqlite::types::{Value as SqliteValue, ValueRef as SqliteValueRef};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::driver::ddl::validate_column_type;
use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::sql_split::{quote_double_ident, quote_mysql_ident};
use crate::driver::transfer::TransferProgress;
use crate::driver::{mysql, postgres, sqlite, DbType, TableDesignDraft};
use crate::error::AppError;

const MAX_MOCK_ROWS: u32 = 100_000;
const MAX_PREVIEW_ROWS: usize = 50;
const MAX_FK_SAMPLES: usize = 1000;

/// Zero-dependency deterministic SplitMix64 PRNG for mock data generation.
#[derive(Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn from_opt_seed(seed: Option<u64>) -> Self {
        let s = seed.unwrap_or_else(|| {
            let bytes = Uuid::new_v4().into_bytes();
            u64::from_le_bytes(bytes[0..8].try_into().unwrap_or([0x9e; 8]))
        });
        Self::new(s)
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    fn range_i64(&mut self, min: i64, max: i64) -> i64 {
        let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
        let span = (hi as i128 - lo as i128) as u128 + 1;
        if span == 0 {
            return self.next_u64() as i64;
        }
        let offset = (self.next_u64() as u128) % span;
        (lo as i128 + offset as i128) as i64
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        let idx = (self.next_u64() as usize) % items.len();
        &items[idx]
    }
}

const FIRST_NAMES: &[&str] = &[
    "Alice", "Bob", "Carol", "David", "Emma", "Frank", "Grace", "Henry", "Iris", "Jack",
    "Karen", "Liam", "Mia", "Noah", "Olivia", "Paul", "Quinn", "Ryan", "Sofia", "Tom",
];
const LAST_NAMES: &[&str] = &[
    "Smith", "Johnson", "Williams", "Brown", "Jones", "Miller", "Davis", "Garcia", "Wilson",
    "Moore", "Taylor", "Anderson", "Thomas", "Jackson", "White", "Harris", "Martin", "Lee",
];
const DOMAINS: &[&str] = &[
    "example.com", "demo.local", "mail.test", "corp.example", "dev.local",
];
const WORDS: &[&str] = &[
    "alpha", "beacon", "cloud", "delta", "ember", "forest", "harbor", "index", "kernel",
    "lantern", "matrix", "nebula", "orbit", "prism", "quartz", "relay", "signal", "timber",
    "vector", "zenith",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MockRuleKind {
    Skip,
    Sequence { start: i64, step: i64 },
    Uuid,
    IntRange { min: i64, max: i64 },
    FloatRange { min: f64, max: f64, decimals: u8 },
    Bool,
    Name,
    Email,
    Phone,
    Word,
    Sentence,
    TextTemplate { template: String },
    DateRange { start: String, end: String },
    DateTimeRange { start: String, end: String },
    EnumValues { values: Vec<String> },
    ForeignKeySample { ref_table: String, ref_column: String },
    Static { value: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MockColumnConfig {
    pub column: String,
    pub column_type: String,
    pub nullable: bool,
    pub rule: MockRuleKind,
    #[serde(default)]
    pub null_ratio: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MockGenerateInput {
    pub columns: Vec<MockColumnConfig>,
    pub row_count: u32,
    #[serde(default)]
    pub batch_size: Option<u32>,
    #[serde(default)]
    pub seed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MockPreviewResponse {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MockGenerateResult {
    pub inserted_rows: u64,
    pub cancelled: bool,
    pub duration_ms: u64,
}

pub fn parse_enum_values(col_type: &str) -> Option<Vec<String>> {
    let lower = col_type.trim().to_ascii_lowercase();
    let start_idx = if lower.starts_with("enum(") {
        5
    } else if lower.starts_with("set(") {
        4
    } else {
        return None;
    };
    let rest = &col_type.trim()[start_idx..];
    let end = rest.rfind(')')?;
    let inner = &rest[..end];

    let mut values = Vec::new();
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ',') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '\'' {
            i += 1;
            let mut val = String::new();
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    val.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        val.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                val.push(chars[i]);
                i += 1;
            }
            values.push(val);
        } else {
            let start = i;
            while i < chars.len() && chars[i] != ',' {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            let t = s.trim();
            if !t.is_empty() {
                values.push(t.to_string());
            }
        }
    }
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

pub fn parse_max_char_len(col_type: &str) -> Option<usize> {
    let lower = col_type.trim().to_ascii_lowercase();
    if !(lower.starts_with("varchar(")
        || lower.starts_with("char(")
        || lower.starts_with("character varying(")
        || lower.starts_with("character(")
        || lower.starts_with("nvarchar("))
    {
        return None;
    }
    let open = lower.find('(')?;
    let close = lower[open + 1..].find(')')?;
    let num = lower[open + 1..open + 1 + close].trim().parse::<usize>().ok()?;
    if num == 0 {
        None
    } else {
        Some(num)
    }
}

fn truncate_chars(val: String, max_len: Option<usize>) -> String {
    match max_len {
        Some(n) if val.chars().count() > n => val.chars().take(n).collect(),
        _ => val,
    }
}

pub fn infer_mock_configs(draft: &TableDesignDraft) -> Vec<MockColumnConfig> {
    let mut fk_map: HashMap<String, (String, String)> = HashMap::new();
    for fk in &draft.foreign_keys {
        if fk.columns.len() == 1 && fk.ref_columns.len() == 1 {
            fk_map.insert(
                fk.columns[0].trim().to_ascii_lowercase(),
                (fk.ref_table.trim().to_string(), fk.ref_columns[0].trim().to_string()),
            );
        }
    }

    draft
        .columns
        .iter()
        .map(|col| {
            let col_lower = col.name.trim().to_ascii_lowercase();
            let ty_lower = col.column_type.trim().to_ascii_lowercase();

            let rule = if col.auto_increment {
                MockRuleKind::Skip
            } else if let Some((rt, rc)) = fk_map.get(&col_lower) {
                MockRuleKind::ForeignKeySample {
                    ref_table: rt.clone(),
                    ref_column: rc.clone(),
                }
            } else if let Some(vals) = parse_enum_values(&col.column_type) {
                MockRuleKind::EnumValues { values: vals }
            } else if ty_lower.contains("uuid") {
                MockRuleKind::Uuid
            } else if ty_lower == "bool" || ty_lower == "boolean" || ty_lower == "bit(1)" {
                MockRuleKind::Bool
            } else if ty_lower.contains("json") {
                MockRuleKind::Static {
                    value: r#"{"sample":true}"#.into(),
                }
            } else if ty_lower.contains("datetime") || ty_lower.contains("timestamp") {
                MockRuleKind::DateTimeRange {
                    start: "2024-01-01 00:00:00".into(),
                    end: "2026-12-31 23:59:59".into(),
                }
            } else if ty_lower == "date" {
                MockRuleKind::DateRange {
                    start: "2024-01-01".into(),
                    end: "2026-12-31".into(),
                }
            } else if col.primary_key
                && (ty_lower.contains("int") || ty_lower.contains("serial"))
            {
                MockRuleKind::Sequence { start: 1, step: 1 }
            } else if ty_lower.contains("tinyint") {
                MockRuleKind::IntRange { min: 0, max: 100 }
            } else if ty_lower.contains("int") || ty_lower.contains("serial") {
                MockRuleKind::IntRange { min: 1, max: 100_000 }
            } else if ty_lower.contains("decimal")
                || ty_lower.contains("numeric")
                || ty_lower.contains("float")
                || ty_lower.contains("double")
                || ty_lower.contains("real")
            {
                MockRuleKind::FloatRange {
                    min: 1.0,
                    max: 1000.0,
                    decimals: 2,
                }
            } else if col_lower.contains("email") || col_lower.contains("mail") {
                MockRuleKind::Email
            } else if col_lower.contains("phone")
                || col_lower.contains("mobile")
                || col_lower.contains("tel")
            {
                MockRuleKind::Phone
            } else if col_lower.contains("uuid") || col_lower.contains("guid") {
                MockRuleKind::Uuid
            } else if col_lower.contains("username") || col_lower.contains("user_name") {
                MockRuleKind::TextTemplate {
                    template: "user_{seq}".into(),
                }
            } else if col_lower.contains("name") {
                MockRuleKind::Name
            } else if col_lower.contains("title")
                || col_lower.contains("desc")
                || col_lower.contains("note")
                || col_lower.contains("bio")
                || col_lower.contains("comment")
                || ty_lower.contains("text")
            {
                MockRuleKind::Sentence
            } else {
                MockRuleKind::Word
            };

            MockColumnConfig {
                column: col.name.trim().to_string(),
                column_type: col.column_type.trim().to_string(),
                nullable: col.nullable && !col.primary_key,
                rule,
                null_ratio: 0.0,
            }
        })
        .collect()
}

fn generate_cell(
    rng: &mut SplitMix64,
    cfg: &MockColumnConfig,
    row_index: u64,
    fk_samples: &HashMap<String, Vec<String>>,
) -> Option<String> {
    if cfg.nullable && cfg.null_ratio > 0.0 {
        let ratio = cfg.null_ratio.clamp(0.0, 1.0);
        if rng.next_f64() < ratio {
            return None;
        }
    }
    let max_len = parse_max_char_len(&cfg.column_type);
    let val = match &cfg.rule {
        MockRuleKind::Skip => return None,
        MockRuleKind::Sequence { start, step } => {
            start.saturating_add(step.saturating_mul(row_index as i64)).to_string()
        }
        MockRuleKind::Uuid => {
            let mut bytes = [0u8; 16];
            bytes[0..8].copy_from_slice(&rng.next_u64().to_le_bytes());
            bytes[8..16].copy_from_slice(&rng.next_u64().to_le_bytes());
            bytes[6] = (bytes[6] & 0x0f) | 0x40;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            Uuid::from_bytes(bytes).to_string()
        }
        MockRuleKind::IntRange { min, max } => rng.range_i64(*min, *max).to_string(),
        MockRuleKind::FloatRange { min, max, decimals } => {
            let prec = (*decimals).min(8) as usize;
            if !min.is_finite() || !max.is_finite() {
                format!("{:.prec$}", 0.0)
            } else {
                let (lo, hi) = if *min <= *max { (*min, *max) } else { (*max, *min) };
                let raw = lo + rng.next_f64() * (hi - lo);
                format!("{raw:.prec$}")
            }
        }
        MockRuleKind::Bool => {
            let ty_lower = cfg.column_type.to_ascii_lowercase();
            let b = rng.next_u64() & 1 == 1;
            if ty_lower.contains("bool") {
                if b { "true" } else { "false" }.to_string()
            } else {
                if b { "1" } else { "0" }.to_string()
            }
        }
        MockRuleKind::Name => {
            format!("{} {}", rng.pick(FIRST_NAMES), rng.pick(LAST_NAMES))
        }
        MockRuleKind::Email => {
            let first = rng.pick(FIRST_NAMES).to_ascii_lowercase();
            let last = rng.pick(LAST_NAMES).to_ascii_lowercase();
            let num = rng.next_u64() % 10000;
            format!("{first}.{last}{num}@{}", rng.pick(DOMAINS))
        }
        MockRuleKind::Phone => {
            let a = 100 + (rng.next_u64() % 900);
            let b = 1000 + (rng.next_u64() % 9000);
            let c = 1000 + (rng.next_u64() % 9000);
            format!("+1-{a}-{b}-{c}")
        }
        MockRuleKind::Word => rng.pick(WORDS).to_string(),
        MockRuleKind::Sentence => {
            let len = 4 + (rng.next_u64() as usize % 5);
            let mut parts = Vec::with_capacity(len);
            for _ in 0..len {
                parts.push(*rng.pick(WORDS));
            }
            let mut s = parts.join(" ");
            if let Some(first) = s.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            s.push('.');
            s
        }
        MockRuleKind::TextTemplate { template } => {
            let rand_num = (rng.next_u64() % 1_000_000).to_string();
            template
                .replace("{seq}", &(row_index + 1).to_string())
                .replace("{rand}", &rand_num)
                .replace("{name}", rng.pick(FIRST_NAMES))
                .replace("{word}", rng.pick(WORDS))
        }
        MockRuleKind::DateRange { start, end } => {
            let d0 = NaiveDate::parse_from_str(start.trim(), "%Y-%m-%d")
                .unwrap_or_else(|_| NaiveDate::from_ymd_opt(2024, 1, 1).unwrap());
            let d1 = NaiveDate::parse_from_str(end.trim(), "%Y-%m-%d")
                .unwrap_or_else(|_| NaiveDate::from_ymd_opt(2026, 12, 31).unwrap());
            let (lo, hi) = if d0 <= d1 { (d0, d1) } else { (d1, d0) };
            let days = (hi - lo).num_days().max(0);
            let offset = if days > 0 { rng.range_i64(0, days) } else { 0 };
            (lo + ChronoDuration::days(offset)).format("%Y-%m-%d").to_string()
        }
        MockRuleKind::DateTimeRange { start, end } => {
            let dt0 = NaiveDateTime::parse_from_str(start.trim(), "%Y-%m-%d %H:%M:%S")
                .unwrap_or_else(|_| {
                    NaiveDate::from_ymd_opt(2024, 1, 1)
                        .unwrap()
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                });
            let dt1 = NaiveDateTime::parse_from_str(end.trim(), "%Y-%m-%d %H:%M:%S")
                .unwrap_or_else(|_| {
                    NaiveDate::from_ymd_opt(2026, 12, 31)
                        .unwrap()
                        .and_hms_opt(23, 59, 59)
                        .unwrap()
                });
            let (lo, hi) = if dt0 <= dt1 { (dt0, dt1) } else { (dt1, dt0) };
            let secs = (hi - lo).num_seconds().max(0);
            let offset = if secs > 0 { rng.range_i64(0, secs) } else { 0 };
            (lo + ChronoDuration::seconds(offset))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        }
        MockRuleKind::EnumValues { values } => {
            if values.is_empty() {
                String::new()
            } else {
                rng.pick(values).clone()
            }
        }
        MockRuleKind::ForeignKeySample { .. } => {
            let pool = fk_samples.get(&cfg.column)?;
            if pool.is_empty() {
                return None;
            }
            rng.pick(pool).clone()
        }
        MockRuleKind::Static { value } => value.clone(),
    };
    Some(truncate_chars(val, max_len))
}

pub fn preview_mock_rows(
    configs: &[MockColumnConfig],
    row_count: usize,
    seed: Option<u64>,
    fk_samples: &HashMap<String, Vec<String>>,
) -> MockPreviewResponse {
    let active: Vec<&MockColumnConfig> = configs
        .iter()
        .filter(|c| !matches!(c.rule, MockRuleKind::Skip))
        .collect();
    let count = row_count.clamp(1, MAX_PREVIEW_ROWS);
    let mut rng = SplitMix64::from_opt_seed(seed);

    let columns = active.iter().map(|c| c.column.clone()).collect();
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let row = active
            .iter()
            .map(|c| generate_cell(&mut rng, c, i as u64, fk_samples))
            .collect();
        rows.push(row);
    }
    MockPreviewResponse { columns, rows }
}

fn mysql_val_to_string(v: MysqlValue) -> Option<String> {
    match v {
        MysqlValue::NULL => None,
        MysqlValue::Bytes(b) => Some(String::from_utf8_lossy(&b).to_string()),
        MysqlValue::Int(i) => Some(i.to_string()),
        MysqlValue::UInt(u) => Some(u.to_string()),
        MysqlValue::Float(f) => Some(f.to_string()),
        MysqlValue::Double(d) => Some(d.to_string()),
        MysqlValue::Date(y, m, d, h, min, s, _) => {
            Some(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"))
        }
        MysqlValue::Time(neg, d, h, m, s, _) => {
            let sign = if neg { "-" } else { "" };
            Some(format!("{sign}{}:{m:02}:{s:02}", d * 24 + h as u32))
        }
    }
}

pub async fn sample_fk_values(
    conn: &ActiveConnection,
    database: &str,
    schema: Option<&str>,
    configs: &[MockColumnConfig],
) -> Result<HashMap<String, Vec<String>>, AppError> {
    let mut out = HashMap::new();
    for cfg in configs {
        let MockRuleKind::ForeignKeySample {
            ref_table,
            ref_column,
        } = &cfg.rule
        else {
            continue;
        };
        let vals: Vec<String> = match &conn.backend {
            DriverBackend::Mysql(pool) => {
                let sql = format!(
                    "SELECT DISTINCT {} FROM {}.{} WHERE {} IS NOT NULL LIMIT {MAX_FK_SAMPLES}",
                    quote_mysql_ident(ref_column.trim())?,
                    quote_mysql_ident(database)?,
                    quote_mysql_ident(ref_table.trim())?,
                    quote_mysql_ident(ref_column.trim())?
                );
                let mut c = pool
                    .get_conn()
                    .await
                    .map_err(|e| AppError::Driver(format!("MySQL FK sample failed: {e}")))?;
                let raw: Vec<MysqlValue> = c
                    .query(sql)
                    .await
                    .map_err(|e| AppError::Driver(format!("MySQL FK sample query failed: {e}")))?;
                raw.into_iter().filter_map(mysql_val_to_string).collect()
            }
            DriverBackend::Postgres(handle) => {
                let tbl_q = postgres::quote_pg_table(schema, ref_table.trim())?;
                let col_q = quote_double_ident(ref_column.trim())?;
                let sql = format!(
                    "SELECT DISTINCT {col_q}::text FROM {tbl_q} WHERE {col_q} IS NOT NULL LIMIT {MAX_FK_SAMPLES}"
                );
                let client = handle.get_client(Some(database)).await?;
                let rows = client
                    .query(&sql, &[])
                    .await
                    .map_err(|e| AppError::Driver(format!("PG FK sample query failed: {e}")))?;
                rows.into_iter()
                    .filter_map(|r| r.get::<usize, Option<String>>(0))
                    .collect()
            }
            DriverBackend::Sqlite(handle) => {
                let db = if database.trim().is_empty() {
                    "main"
                } else {
                    database.trim()
                };
                let sql = format!(
                    "SELECT DISTINCT {} FROM {}.{} WHERE {} IS NOT NULL LIMIT {MAX_FK_SAMPLES}",
                    quote_double_ident(ref_column.trim())?,
                    quote_double_ident(db)?,
                    quote_double_ident(ref_table.trim())?,
                    quote_double_ident(ref_column.trim())?
                );
                handle
                    .run(move |c| {
                        let mut stmt = c
                            .prepare(&sql)
                            .map_err(|e| AppError::Driver(format!("SQLite FK sample failed: {e}")))?;
                        let mut rows = stmt
                            .query([])
                            .map_err(|e| AppError::Driver(format!("SQLite FK sample failed: {e}")))?;
                        let mut collected = Vec::new();
                        while let Some(row) = rows
                            .next()
                            .map_err(|e| AppError::Driver(format!("SQLite FK sample failed: {e}")))?
                        {
                            let s = match row
                                .get_ref(0)
                                .map_err(|e| AppError::Driver(e.to_string()))?
                            {
                                SqliteValueRef::Null => continue,
                                SqliteValueRef::Integer(i) => i.to_string(),
                                SqliteValueRef::Real(f) => f.to_string(),
                                SqliteValueRef::Text(t) => String::from_utf8_lossy(t).to_string(),
                                SqliteValueRef::Blob(b) => hex::encode(b),
                            };
                            collected.push(s);
                        }
                        Ok(collected)
                    })
                    .await?
            }
            DriverBackend::Redis(_)
            | DriverBackend::ClickHouse(_)
            | DriverBackend::Mssql(_)
            | DriverBackend::Mongo(_) => {
                return Err(AppError::InvalidInput(
                    "Mock data generator is not yet supported for Redis or ClickHouse".into(),
                ));
            }
        };
        if vals.is_empty() {
            return Err(AppError::InvalidInput(format!(
                "Referenced table '{ref_table}.{ref_column}' has no non-null values to sample for column '{}'",
                cfg.column
            )));
        }
        out.insert(cfg.column.clone(), vals);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub async fn generate_mock_data<F>(
    conn: &ActiveConnection,
    database: &str,
    schema: Option<&str>,
    table: &str,
    input: &MockGenerateInput,
    task_id: &str,
    cancel_flag: &Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<MockGenerateResult, AppError>
where
    F: FnMut(TransferProgress),
{
    if conn.read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; mock data generation blocked".into(),
        ));
    }
    if matches!(
        conn.db_type,
        DbType::Redis | DbType::Clickhouse | DbType::Mssql | DbType::Mongo
    ) {
        return Err(AppError::InvalidInput(format!(
            "Mock data generator is not yet supported for {} connections",
            conn.db_type.display_name()
        )));
    }

    let active_cols: Vec<MockColumnConfig> = input
        .columns
        .iter()
        .filter(|c| !matches!(c.rule, MockRuleKind::Skip))
        .cloned()
        .collect();
    if active_cols.is_empty() {
        return Err(AppError::InvalidInput(
            "At least one non-skipped column is required".into(),
        ));
    }
    for col in &active_cols {
        if col.column.trim().is_empty() {
            return Err(AppError::InvalidInput("Column name cannot be empty".into()));
        }
        validate_column_type(&col.column_type)?;
    }

    let total_rows = input.row_count.clamp(1, MAX_MOCK_ROWS);
    let col_count = active_cols.len();
    let max_batch = match conn.db_type {
        DbType::Sqlite => (900 / col_count).clamp(1, 500),
        _ => (65_000 / col_count).clamp(1, 5000),
    };
    let batch_size = input
        .batch_size
        .map(|b| (b as usize).clamp(1, max_batch))
        .unwrap_or_else(|| 200usize.min(max_batch));

    let fk_samples = sample_fk_values(conn, database, schema, &active_cols).await?;
    let mut rng = SplitMix64::from_opt_seed(input.seed);
    let started = Instant::now();
    let mut inserted: u64 = 0;
    let mut cancelled = false;
    let mut last_emit = Instant::now();

    match &conn.backend {
        DriverBackend::Mysql(pool) => {
            let tbl_q = format!(
                "{}.{}",
                quote_mysql_ident(database)?,
                quote_mysql_ident(table.trim())?
            );
            let cols_sql = active_cols
                .iter()
                .map(|c| quote_mysql_ident(c.column.trim()))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let row_ph = format!("({})", vec!["?"; col_count].join(", "));
            let mut c = pool
                .get_conn()
                .await
                .map_err(|e| AppError::Driver(format!("MySQL connection error: {e}")))?;

            while inserted < total_rows as u64 {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let take = ((total_rows as u64) - inserted).min(batch_size as u64) as usize;
                let mut params: Vec<MysqlValue> = Vec::with_capacity(take * col_count);
                for r in 0..take {
                    let row_idx = inserted + r as u64;
                    for col in &active_cols {
                        match generate_cell(&mut rng, col, row_idx, &fk_samples) {
                            Some(s) => params.push(MysqlValue::Bytes(s.into_bytes())),
                            None => params.push(MysqlValue::NULL),
                        }
                    }
                }
                let phs = vec![row_ph.as_str(); take].join(", ");
                let sql = format!("INSERT INTO {tbl_q} ({cols_sql}) VALUES {phs}");
                c.exec_drop(sql, params)
                    .await
                    .map_err(|e| AppError::Driver(format!("MySQL insert batch failed: {e}")))?;
                inserted += take as u64;

                if last_emit.elapsed().as_millis() >= 120 || inserted == total_rows as u64 {
                    on_progress(TransferProgress {
                        task_id: task_id.to_string(),
                        direction: "import".into(),
                        processed_rows: inserted,
                        total_rows: Some(total_rows as u64),
                        bytes_processed: 0,
                        current_item: Some(table.to_string()),
                        done: false,
                        cancelled: false,
                        error: None,
                    });
                    last_emit = Instant::now();
                }
            }
        }
        DriverBackend::Postgres(handle) => {
            let server_design = postgres::get_table_design(handle, database, schema, table).await?;
            let server_types: HashMap<String, String> = server_design
                .columns
                .into_iter()
                .map(|c| (c.name.trim().to_string(), c.column_type.trim().to_string()))
                .collect();
            let mut pg_col_types = Vec::with_capacity(active_cols.len());
            for col in &active_cols {
                let cname = col.column.trim();
                let real_ty = server_types.get(cname).ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "Unknown column '{cname}' in table '{table}'"
                    ))
                })?;
                validate_column_type(real_ty)?;
                pg_col_types.push(real_ty.clone());
            }

            let tbl_q = postgres::quote_pg_table(schema, table.trim())?;
            let cols_sql = active_cols
                .iter()
                .map(|c| quote_double_ident(c.column.trim()))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let mut client = handle.connect_dedicated(Some(database)).await?;
            let tx = client
                .transaction()
                .await
                .map_err(|e| AppError::Driver(format!("PG transaction start failed: {e}")))?;

            while inserted < total_rows as u64 {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let take = ((total_rows as u64) - inserted).min(batch_size as u64) as usize;
                let mut params: Vec<Option<String>> = Vec::with_capacity(take * col_count);
                let mut value_groups = Vec::with_capacity(take);
                let mut p_idx = 1usize;
                for r in 0..take {
                    let row_idx = inserted + r as u64;
                    let mut row_phs = Vec::with_capacity(col_count);
                    for (col, real_ty) in active_cols.iter().zip(pg_col_types.iter()) {
                        params.push(generate_cell(&mut rng, col, row_idx, &fk_samples));
                        row_phs.push(format!("CAST(${p_idx}::text AS {real_ty})"));
                        p_idx += 1;
                    }
                    value_groups.push(format!("({})", row_phs.join(", ")));
                }
                let sql = format!(
                    "INSERT INTO {tbl_q} ({cols_sql}) VALUES {}",
                    value_groups.join(", ")
                );
                let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params
                    .iter()
                    .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
                    .collect();
                tx.execute(&sql, &refs)
                    .await
                    .map_err(|e| AppError::Driver(format!("PG insert batch failed: {e}")))?;
                inserted += take as u64;

                if last_emit.elapsed().as_millis() >= 120 || inserted == total_rows as u64 {
                    on_progress(TransferProgress {
                        task_id: task_id.to_string(),
                        direction: "import".into(),
                        processed_rows: inserted,
                        total_rows: Some(total_rows as u64),
                        bytes_processed: 0,
                        current_item: Some(table.to_string()),
                        done: false,
                        cancelled: false,
                        error: None,
                    });
                    last_emit = Instant::now();
                }
            }

            if cancelled {
                let _ = tx.rollback().await;
                inserted = 0;
            } else {
                tx.commit()
                    .await
                    .map_err(|e| AppError::Driver(format!("PG transaction commit failed: {e}")))?;
            }
        }
        DriverBackend::Sqlite(handle) => {
            let db = if database.trim().is_empty() {
                "main"
            } else {
                database.trim()
            };
            let tbl_q = format!(
                "{}.{}",
                quote_double_ident(db)?,
                quote_double_ident(table.trim())?
            );
            let cols_sql = active_cols
                .iter()
                .map(|c| quote_double_ident(c.column.trim()))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            let row_ph = format!("({})", vec!["?"; col_count].join(", "));
            let sql_single = format!("INSERT INTO {tbl_q} ({cols_sql}) VALUES {row_ph}");

            while inserted < total_rows as u64 {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let take = ((total_rows as u64) - inserted).min(batch_size as u64) as usize;
                let mut batch_rows: Vec<Vec<SqliteValue>> = Vec::with_capacity(take);
                for r in 0..take {
                    let row_idx = inserted + r as u64;
                    let mut vals = Vec::with_capacity(col_count);
                    for col in &active_cols {
                        match generate_cell(&mut rng, col, row_idx, &fk_samples) {
                            Some(s) => vals.push(SqliteValue::Text(s)),
                            None => vals.push(SqliteValue::Null),
                        }
                    }
                    batch_rows.push(vals);
                }
                let stmt_sql = sql_single.clone();
                handle
                    .run(move |c| {
                        let tx = c
                            .transaction()
                            .map_err(|e| AppError::Driver(format!("SQLite tx failed: {e}")))?;
                        {
                            let mut stmt = tx
                                .prepare(&stmt_sql)
                                .map_err(|e| AppError::Driver(format!("SQLite prepare failed: {e}")))?;
                            for row in batch_rows {
                                stmt.execute(rusqlite::params_from_iter(row))
                                    .map_err(|e| AppError::Driver(format!("SQLite insert failed: {e}")))?;
                            }
                        }
                        tx.commit()
                            .map_err(|e| AppError::Driver(format!("SQLite commit failed: {e}")))?;
                        Ok(())
                    })
                    .await?;
                inserted += take as u64;

                if last_emit.elapsed().as_millis() >= 120 || inserted == total_rows as u64 {
                    on_progress(TransferProgress {
                        task_id: task_id.to_string(),
                        direction: "import".into(),
                        processed_rows: inserted,
                        total_rows: Some(total_rows as u64),
                        bytes_processed: 0,
                        current_item: Some(table.to_string()),
                        done: false,
                        cancelled: false,
                        error: None,
                    });
                    last_emit = Instant::now();
                }
            }
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => unreachable!(),
    }

    on_progress(TransferProgress {
        task_id: task_id.to_string(),
        direction: "import".into(),
        processed_rows: inserted,
        total_rows: Some(total_rows as u64),
        bytes_processed: 0,
        current_item: Some(table.to_string()),
        done: true,
        cancelled,
        error: None,
    });

    Ok(MockGenerateResult {
        inserted_rows: inserted,
        cancelled,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn load_table_design_for_mock(
    conn: &ActiveConnection,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<TableDesignDraft, AppError> {
    match &conn.backend {
        DriverBackend::Mysql(pool) => mysql::get_table_design(pool, database, table).await,
        DriverBackend::Postgres(handle) => {
            postgres::get_table_design(handle, database, schema, table).await
        }
        DriverBackend::Sqlite(handle) => sqlite::get_table_design(handle, database, table).await,
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mssql(_)
        | DriverBackend::Mongo(_) => Err(AppError::InvalidInput(
            "Mock data generator is only supported for MySQL, MariaDB, PostgreSQL, and SQLite".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ColumnDesign, ForeignKeyDesign};

    #[test]
    fn infers_mock_rules_and_parses_enum_and_length() {
        assert_eq!(
            parse_enum_values("ENUM('admin','user','it''s')"),
            Some(vec!["admin".into(), "user".into(), "it's".into()])
        );
        assert_eq!(parse_max_char_len("varchar(12)"), Some(12));
        assert_eq!(parse_max_char_len("character varying(64)"), Some(64));
        assert_eq!(parse_max_char_len("text"), None);

        let draft = TableDesignDraft {
            name: "orders".into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: String::new(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    column_type: "bigint".into(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: true,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "user_id".into(),
                    column_type: "bigint".into(),
                    nullable: false,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "email".into(),
                    column_type: "varchar(10)".into(),
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "status".into(),
                    column_type: "ENUM('open','closed')".into(),
                    nullable: false,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    comment: String::new(),
                },
            ],
            indexes: vec![],
            foreign_keys: vec![ForeignKeyDesign {
                original_name: None,
                name: "fk_user".into(),
                columns: vec!["user_id".into()],
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                on_update: "RESTRICT".into(),
            }],
        };

        let inferred = infer_mock_configs(&draft);
        assert!(matches!(inferred[0].rule, MockRuleKind::Skip));
        assert!(matches!(inferred[1].rule, MockRuleKind::ForeignKeySample { .. }));
        assert!(matches!(inferred[2].rule, MockRuleKind::Email));
        assert!(matches!(inferred[3].rule, MockRuleKind::EnumValues { .. }));

        let mut fk = HashMap::new();
        fk.insert("user_id".to_string(), vec!["1".into(), "2".into()]);
        let p1 = preview_mock_rows(&inferred, 5, Some(42), &fk);
        let p2 = preview_mock_rows(&inferred, 5, Some(42), &fk);
        assert_eq!(p1.rows, p2.rows);
        assert_eq!(p1.columns, vec!["user_id", "email", "status"]);
        for row in &p1.rows {
            let email = row[1].as_deref().unwrap();
            assert!(email.chars().count() <= 10);
        }

        // null_ratio = 1.0 always emits NULL for nullable columns
        let mut all_null = inferred.clone();
        all_null[2].null_ratio = 1.0;
        let p_null = preview_mock_rows(&all_null, 5, Some(7), &fk);
        assert!(p_null.rows.iter().all(|r| r[1].is_none()));

        // non-finite FloatRange safely falls back to finite 0.00
        let non_finite = vec![MockColumnConfig {
            column: "price".into(),
            column_type: "double".into(),
            nullable: false,
            rule: MockRuleKind::FloatRange {
                min: f64::NAN,
                max: f64::INFINITY,
                decimals: 2,
            },
            null_ratio: 0.0,
        }];
        let p_nf = preview_mock_rows(&non_finite, 2, Some(1), &HashMap::new());
        assert_eq!(p_nf.rows[0][0].as_deref(), Some("0.00"));
        assert_eq!(p_nf.rows[1][0].as_deref(), Some("0.00"));
    }

    #[tokio::test]
    async fn sqlite_mock_data_and_fk_sampling_lifecycle() {
        use crate::driver::{ConnectionConfig, ConnectionOptions};

        let cfg = ConnectionConfig {
            id: "sqlite-mock-test".into(),
            db_type: DbType::Sqlite,
            host: ":memory:".into(),
            port: 0,
            username: String::new(),
            password: None,
            ssh_secret: None,
            proxy_password: None,
            database: Some("main".into()),
            read_only: false,
            options: ConnectionOptions::default(),
        };
        let (handle, _) = sqlite::open_connection(&cfg).await.unwrap();
        let active = ActiveConnection {
            backend: DriverBackend::Sqlite(handle.clone()),
            read_only: false,
            db_type: DbType::Sqlite,
            config: Arc::new(cfg.clone()),
            local_port: None,
            tunnel: None,
        };
        sqlite::execute_statements(
            &handle,
            false,
            &[
                "CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);".into(),
                "CREATE TABLE orders (id INTEGER PRIMARY KEY AUTOINCREMENT, user_id INTEGER NOT NULL REFERENCES users(id), amount REAL);".into(),
            ],
            None,
        )
        .await
        .unwrap();

        let users_design = load_table_design_for_mock(&active, "main", None, "users")
            .await
            .unwrap();
        let users_rules = infer_mock_configs(&users_design);
        let flag = Arc::new(AtomicBool::new(false));
        let u_res = generate_mock_data(
            &active,
            "main",
            None,
            "users",
            &MockGenerateInput {
                columns: users_rules,
                row_count: 10,
                batch_size: Some(5),
                seed: Some(123),
            },
            "t1",
            &flag,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(u_res.inserted_rows, 10);

        let orders_design = load_table_design_for_mock(&active, "main", None, "orders")
            .await
            .unwrap();
        let orders_rules = infer_mock_configs(&orders_design);
        let o_res = generate_mock_data(
            &active,
            "main",
            None,
            "orders",
            &MockGenerateInput {
                columns: orders_rules.clone(),
                row_count: 25,
                batch_size: Some(10),
                seed: Some(456),
            },
            "t2",
            &flag,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(o_res.inserted_rows, 25);

        // Read-only connection must reject mock generation
        let ro_active = ActiveConnection {
            backend: DriverBackend::Sqlite(handle.clone()),
            read_only: true,
            db_type: DbType::Sqlite,
            config: Arc::new(cfg),
            local_port: None,
            tunnel: None,
        };
        assert!(generate_mock_data(
            &ro_active,
            "main",
            None,
            "orders",
            &MockGenerateInput {
                columns: orders_rules,
                row_count: 5,
                batch_size: None,
                seed: None,
            },
            "t3",
            &flag,
            |_| {},
        )
        .await
        .is_err());
    }

    #[tokio::test]
    #[ignore]
    async fn live_pg_mock_and_er_e2e() {
        use crate::driver::er_diagram::load_er_diagram;
        use crate::driver::{ConnectionConfig, ConnectionOptions};

        let host = std::env::var("DBCAT_PG_HOST").expect("DBCAT_PG_HOST not set");
        let port: u16 = std::env::var("DBCAT_PG_PORT")
            .unwrap_or_else(|_| "5432".into())
            .parse()
            .expect("invalid DBCAT_PG_PORT");
        let user = std::env::var("DBCAT_PG_USER").unwrap_or_else(|_| "postgres".into());
        let pass = std::env::var("DBCAT_PG_PASS").ok();
        let db = std::env::var("DBCAT_PG_DB").unwrap_or_else(|_| "postgres".into());

        let cfg = ConnectionConfig {
            id: "pg-er-mock-e2e".into(),
            db_type: DbType::Postgres,
            host,
            port,
            username: user,
            password: pass,
            ssh_secret: None,
            proxy_password: None,
            database: Some(db.clone()),
            read_only: false,
            options: ConnectionOptions::default(),
        };
        let (handle, _) = postgres::connect(&cfg, None).await.expect("pg connect failed");
        let active = ActiveConnection {
            backend: DriverBackend::Postgres(handle.clone()),
            read_only: false,
            db_type: DbType::Postgres,
            config: Arc::new(cfg),
            local_port: None,
            tunnel: None,
        };

        let schema = format!("_dbcat_er_mock_{}", uuid::Uuid::new_v4().simple());
        let test_res = async {
            let setup = vec![
                format!(r#"CREATE SCHEMA "{schema}";"#),
                format!(
                    r#"CREATE TABLE "{schema}"."users" ("id" bigint PRIMARY KEY, "email" varchar(120) UNIQUE NOT NULL, "name" varchar(80), "role" varchar(20));"#
                ),
                format!(
                    r#"CREATE TABLE "{schema}"."orders" ("id" bigint PRIMARY KEY, "user_id" bigint NOT NULL, "amount" numeric(10,2), "created_at" timestamp, CONSTRAINT "fk_orders_user" FOREIGN KEY ("user_id") REFERENCES "{schema}"."users" ("id") ON DELETE CASCADE);"#
                ),
            ];
            postgres::execute_statements(&handle, false, Some(&db), None, &setup, None, |_| {})
                .await
                .unwrap();

            let er = load_er_diagram(&active, &db, Some(&schema)).await.unwrap();
            assert_eq!(er.tables.len(), 2);
            assert_eq!(er.relations.len(), 1);
            assert_eq!(er.relations[0].cardinality, "1:N");
            assert_eq!(er.relations[0].source_table, "orders");
            assert_eq!(er.relations[0].target_table, "users");
            let users_node = er.tables.iter().find(|t| t.name == "users").unwrap();
            assert!(users_node.columns.iter().find(|c| c.name == "id").unwrap().primary_key);
            assert!(users_node.columns.iter().find(|c| c.name == "email").unwrap().unique);
            let orders_node = er.tables.iter().find(|t| t.name == "orders").unwrap();
            assert!(orders_node.columns.iter().find(|c| c.name == "user_id").unwrap().foreign_key);

            let users_design = load_table_design_for_mock(&active, &db, Some(&schema), "users")
                .await
                .unwrap();
            let mut users_rules = infer_mock_configs(&users_design);
            if let Some(email_col) = users_rules.iter_mut().find(|c| c.column == "email") {
                email_col.rule = MockRuleKind::TextTemplate {
                    template: "user_{seq}@example.com".into(),
                };
            }
            let flag = Arc::new(AtomicBool::new(false));
            let u_res = generate_mock_data(
                &active,
                &db,
                Some(&schema),
                "users",
                &MockGenerateInput {
                    columns: users_rules,
                    row_count: 20,
                    batch_size: Some(10),
                    seed: Some(99),
                },
                "pg-u",
                &flag,
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(u_res.inserted_rows, 20);

            let orders_design = load_table_design_for_mock(&active, &db, Some(&schema), "orders")
                .await
                .unwrap();
            let orders_rules = infer_mock_configs(&orders_design);
            let o_res = generate_mock_data(
                &active,
                &db,
                Some(&schema),
                "orders",
                &MockGenerateInput {
                    columns: orders_rules,
                    row_count: 50,
                    batch_size: Some(25),
                    seed: Some(101),
                },
                "pg-o",
                &flag,
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(o_res.inserted_rows, 50);

            let client = handle.get_client(Some(&db)).await.unwrap();
            let u_cnt: i64 = client
                .query_one(&format!(r#"SELECT COUNT(*) FROM "{schema}"."users""#), &[])
                .await
                .unwrap()
                .get(0);
            let o_cnt: i64 = client
                .query_one(&format!(r#"SELECT COUNT(*) FROM "{schema}"."orders""#), &[])
                .await
                .unwrap()
                .get(0);
            assert_eq!(u_cnt, 20);
            assert_eq!(o_cnt, 50);
        }
        .await;

        let _ = postgres::execute_statements(
            &handle,
            false,
            Some(&db),
            None,
            &[format!(r#"DROP SCHEMA IF EXISTS "{schema}" CASCADE;"#)],
            None,
            |_| {},
        )
        .await;
        handle.disconnect_all().await;
        test_res
    }
}
