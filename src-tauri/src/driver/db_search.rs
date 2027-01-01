use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::driver::clickhouse::{self, ClickHouseHandle};
use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::mssql::{self, MssqlHandle};
use crate::driver::mysql;
use crate::driver::postgres::{self, PostgresHandle};
use crate::driver::sqlite::SqliteHandle;
use crate::driver::CellValue;
use crate::error::AppError;

const DEFAULT_MAX_RESULTS: usize = 200;
const HARD_MAX_RESULTS: usize = 500;
const SNIPPET_BEFORE_CHARS: usize = 36;
const SNIPPET_AFTER_CHARS: usize = 84;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct DbSearchOptions {
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub schema: Option<String>,
    pub query: String,
    #[serde(default = "default_true")]
    pub search_tables: bool,
    #[serde(default = "default_true")]
    pub search_views: bool,
    #[serde(default = "default_true")]
    pub search_columns: bool,
    #[serde(default = "default_true")]
    pub search_routines: bool,
    #[serde(default = "default_true")]
    pub search_triggers: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub max_results: Option<usize>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DbSearchHit {
    pub database: String,
    pub schema: Option<String>,
    pub object_type: String,
    pub object_name: String,
    pub parent_name: Option<String>,
    pub matched_in: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbSearchResult {
    pub hits: Vec<DbSearchHit>,
    pub truncated: bool,
    pub duration_ms: u64,
    pub scanned_objects: usize,
}

fn find_match_char_range(text: &str, needle: &str, case_sensitive: bool) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return None;
    }
    if case_sensitive {
        let pos = text.find(needle)?;
        let start_char = text[..pos].chars().count();
        let len_chars = needle.chars().count();
        return Some((start_char, start_char + len_chars));
    }

    let needle_lower: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle_lower.is_empty() {
        return None;
    }
    let text_chars: Vec<char> = text.chars().collect();
    // Build folded char stream mapped back to original char indices.
    let mut folded: Vec<char> = Vec::with_capacity(text_chars.len());
    let mut origin_idx: Vec<usize> = Vec::with_capacity(text_chars.len());
    for (i, ch) in text_chars.iter().enumerate() {
        for lc in ch.to_lowercase() {
            folded.push(lc);
            origin_idx.push(i);
        }
    }
    if folded.len() < needle_lower.len() {
        return None;
    }
    let last_start = folded.len() - needle_lower.len();
    for start in 0..=last_start {
        if folded[start..start + needle_lower.len()] == needle_lower[..] {
            let orig_start = origin_idx[start];
            let orig_end = origin_idx[start + needle_lower.len() - 1] + 1;
            return Some((orig_start, orig_end));
        }
    }
    None
}

/// Builds a compact UTF-8-safe single-line snippet centered around the matched keyword.
pub fn make_snippet(text: &str, needle: &str, case_sensitive: bool) -> String {
    let normalized: String = text
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    let chars: Vec<char> = normalized.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let Some((match_start, match_end)) =
        find_match_char_range(&normalized, needle, case_sensitive)
    else {
        let preview: String = chars.iter().take(SNIPPET_BEFORE_CHARS + SNIPPET_AFTER_CHARS).collect();
        return if chars.len() > SNIPPET_BEFORE_CHARS + SNIPPET_AFTER_CHARS {
            format!("{}…", preview.trim())
        } else {
            preview.trim().to_string()
        };
    };

    let win_start = match_start.saturating_sub(SNIPPET_BEFORE_CHARS);
    let win_end = (match_end + SNIPPET_AFTER_CHARS).min(chars.len());
    let mut out = String::new();
    if win_start > 0 {
        out.push('…');
    }
    let slice: String = chars[win_start..win_end].iter().collect();
    out.push_str(slice.trim_matches(' '));
    if win_end < chars.len() {
        out.push('…');
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn push_hit_if_match(
    hits: &mut Vec<DbSearchHit>,
    max_results: usize,
    truncated: &mut bool,
    needle: &str,
    case_sensitive: bool,
    database: &str,
    schema: Option<&str>,
    object_type: &str,
    object_name: &str,
    parent_name: Option<&str>,
    matched_in: &str,
    haystack: &str,
) -> bool {
    if haystack.is_empty() {
        return false;
    }
    if find_match_char_range(haystack, needle, case_sensitive).is_none() {
        return false;
    }
    if hits.len() >= max_results {
        *truncated = true;
        return true;
    }
    hits.push(DbSearchHit {
        database: database.to_string(),
        schema: schema.map(ToOwned::to_owned),
        object_type: object_type.to_string(),
        object_name: object_name.to_string(),
        parent_name: parent_name.map(ToOwned::to_owned),
        matched_in: matched_in.to_string(),
        snippet: make_snippet(haystack, needle, case_sensitive),
    });
    true
}

fn cell_to_text(cell: Option<&CellValue>) -> String {
    match cell {
        Some(CellValue::Text(s))
        | Some(CellValue::Json(s))
        | Some(CellValue::DateTime(s))
        | Some(CellValue::Int(s))
        | Some(CellValue::Decimal(s))
        | Some(CellValue::Bytes(s)) => s.clone(),
        Some(CellValue::Bool(b)) => b.to_string(),
        Some(CellValue::Float(f)) => f.to_string(),
        Some(CellValue::Null) | None => String::new(),
    }
}

pub async fn search_database_objects(
    active: &ActiveConnection,
    opts: &DbSearchOptions,
) -> Result<DbSearchResult, AppError> {
    let needle = opts.query.trim();
    if needle.is_empty() {
        return Err(AppError::InvalidInput("Search query cannot be empty".into()));
    }
    if needle.contains('\0')
        || opts.database.as_deref().is_some_and(|s| s.contains('\0'))
        || opts.schema.as_deref().is_some_and(|s| s.contains('\0'))
    {
        return Err(AppError::InvalidInput(
            "Search parameters cannot contain NUL bytes".into(),
        ));
    }
    if needle.chars().count() > 256 {
        return Err(AppError::InvalidInput("Search query is too long".into()));
    }
    if !opts.search_tables
        && !opts.search_views
        && !opts.search_columns
        && !opts.search_routines
        && !opts.search_triggers
    {
        return Ok(DbSearchResult {
            hits: Vec::new(),
            truncated: false,
            duration_ms: 0,
            scanned_objects: 0,
        });
    }

    let max_results = opts
        .max_results
        .unwrap_or(DEFAULT_MAX_RESULTS)
        .clamp(1, HARD_MAX_RESULTS);
    let started = Instant::now();
    let mut hits = Vec::new();
    let mut truncated = false;
    let mut scanned = 0usize;

    match &active.backend {
        DriverBackend::Mysql(pool) => {
            search_mysql(
                pool,
                opts,
                needle,
                max_results,
                &mut hits,
                &mut truncated,
                &mut scanned,
            )
            .await?;
        }
        DriverBackend::Postgres(handle) => {
            search_postgres(
                handle,
                opts,
                needle,
                max_results,
                &mut hits,
                &mut truncated,
                &mut scanned,
            )
            .await?;
        }
        DriverBackend::Sqlite(handle) => {
            search_sqlite(
                handle,
                opts,
                needle,
                max_results,
                &mut hits,
                &mut truncated,
                &mut scanned,
            )
            .await?;
        }
        DriverBackend::ClickHouse(handle) => {
            search_clickhouse(
                handle,
                opts,
                needle,
                max_results,
                &mut hits,
                &mut truncated,
                &mut scanned,
            )
            .await?;
        }
        DriverBackend::Mssql(handle) => {
            search_mssql(
                handle,
                opts,
                needle,
                max_results,
                &mut hits,
                &mut truncated,
                &mut scanned,
            )
            .await?;
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => {
            return Err(AppError::InvalidInput(
                "Cross-database object search is only supported for SQL engines".into(),
            ));
        }
    }

    Ok(DbSearchResult {
        hits,
        truncated,
        duration_ms: started.elapsed().as_millis() as u64,
        scanned_objects: scanned,
    })
}

async fn search_mysql(
    pool: &mysql_async::Pool,
    opts: &DbSearchOptions,
    needle: &str,
    max_results: usize,
    hits: &mut Vec<DbSearchHit>,
    truncated: &mut bool,
    scanned: &mut usize,
) -> Result<(), AppError> {
    use mysql_async::prelude::Queryable;

    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    let target_dbs: Vec<String> = match opts.database.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        Some(db) => vec![db.to_string()],
        None => mysql::list_databases(pool)
            .await?
            .into_iter()
            .filter(|db| {
                !matches!(
                    db.to_ascii_lowercase().as_str(),
                    "information_schema" | "performance_schema" | "mysql" | "sys"
                )
            })
            .collect(),
    };

    for db in target_dbs {
        if *truncated {
            break;
        }
        if opts.search_tables || opts.search_views {
            let rows: Vec<(String, String, Option<String>)> = conn
                .exec(
                    "SELECT TABLE_NAME, TABLE_TYPE, TABLE_COMMENT \
                     FROM information_schema.TABLES WHERE TABLE_SCHEMA = ?",
                    (&db,),
                )
                .await
                .map_err(|e| AppError::Driver(format!("Search tables failed: {e}")))?;
            for (name, ttype, comment) in rows {
                let is_view = ttype.eq_ignore_ascii_case("VIEW");
                if (is_view && !opts.search_views) || (!is_view && !opts.search_tables) {
                    continue;
                }
                *scanned += 1;
                let obj_type = if is_view { "view" } else { "table" };
                let matched_name = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db,
                    None,
                    obj_type,
                    &name,
                    None,
                    "name",
                    &name,
                );
                if !matched_name {
                    if let Some(c) = comment.as_deref() {
                        push_hit_if_match(
                            hits,
                            max_results,
                            truncated,
                            needle,
                            opts.case_sensitive,
                            &db,
                            None,
                            obj_type,
                            &name,
                            None,
                            "comment",
                            c,
                        );
                    }
                }
                if *truncated {
                    break;
                }
            }
        }

        if opts.search_views && !*truncated {
            let rows: Vec<(String, Option<String>)> = conn
                .exec(
                    "SELECT TABLE_NAME, VIEW_DEFINITION \
                     FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ?",
                    (&db,),
                )
                .await
                .map_err(|e| AppError::Driver(format!("Search views failed: {e}")))?;
            for (name, def) in rows {
                if let Some(sql_def) = def.as_deref() {
                    push_hit_if_match(
                        hits,
                        max_results,
                        truncated,
                        needle,
                        opts.case_sensitive,
                        &db,
                        None,
                        "view",
                        &name,
                        None,
                        "definition",
                        sql_def,
                    );
                }
                if *truncated {
                    break;
                }
            }
        }

        if opts.search_columns && !*truncated {
            let rows: Vec<(String, String, Option<String>)> = conn
                .exec(
                    "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_COMMENT \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ?",
                    (&db,),
                )
                .await
                .map_err(|e| AppError::Driver(format!("Search columns failed: {e}")))?;
            for (table_name, col_name, comment) in rows {
                *scanned += 1;
                let matched_name = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db,
                    None,
                    "column",
                    &col_name,
                    Some(&table_name),
                    "name",
                    &col_name,
                );
                if !matched_name {
                    if let Some(c) = comment.as_deref() {
                        push_hit_if_match(
                            hits,
                            max_results,
                            truncated,
                            needle,
                            opts.case_sensitive,
                            &db,
                            None,
                            "column",
                            &col_name,
                            Some(&table_name),
                            "comment",
                            c,
                        );
                    }
                }
                if *truncated {
                    break;
                }
            }
        }

        if opts.search_routines && !*truncated {
            let rows: Vec<(String, String, Option<String>)> = conn
                .exec(
                    "SELECT ROUTINE_NAME, ROUTINE_TYPE, ROUTINE_DEFINITION \
                     FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ?",
                    (&db,),
                )
                .await
                .map_err(|e| AppError::Driver(format!("Search routines failed: {e}")))?;
            for (name, rtype, def) in rows {
                *scanned += 1;
                let obj_type = if rtype.eq_ignore_ascii_case("FUNCTION") {
                    "function"
                } else {
                    "procedure"
                };
                let matched_name = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db,
                    None,
                    obj_type,
                    &name,
                    None,
                    "name",
                    &name,
                );
                if !matched_name {
                    if let Some(sql_def) = def.as_deref() {
                        push_hit_if_match(
                            hits,
                            max_results,
                            truncated,
                            needle,
                            opts.case_sensitive,
                            &db,
                            None,
                            obj_type,
                            &name,
                            None,
                            "definition",
                            sql_def,
                        );
                    }
                }
                if *truncated {
                    break;
                }
            }
        }

        if opts.search_triggers && !*truncated {
            let rows: Vec<(String, String, Option<String>)> = conn
                .exec(
                    "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE, ACTION_STATEMENT \
                     FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ?",
                    (&db,),
                )
                .await
                .map_err(|e| AppError::Driver(format!("Search triggers failed: {e}")))?;
            for (name, tbl_name, def) in rows {
                *scanned += 1;
                let matched_name = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db,
                    None,
                    "trigger",
                    &name,
                    Some(&tbl_name),
                    "name",
                    &name,
                );
                if !matched_name {
                    if let Some(sql_def) = def.as_deref() {
                        push_hit_if_match(
                            hits,
                            max_results,
                            truncated,
                            needle,
                            opts.case_sensitive,
                            &db,
                            None,
                            "trigger",
                            &name,
                            Some(&tbl_name),
                            "definition",
                            sql_def,
                        );
                    }
                }
                if *truncated {
                    break;
                }
            }
        }
    }

    Ok(())
}

async fn search_postgres(
    handle: &PostgresHandle,
    opts: &DbSearchOptions,
    needle: &str,
    max_results: usize,
    hits: &mut Vec<DbSearchHit>,
    truncated: &mut bool,
    scanned: &mut usize,
) -> Result<(), AppError> {
    let db_name = match opts.database.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => d.to_string(),
        None => postgres::list_databases(handle)
            .await?
            .into_iter()
            .next()
            .unwrap_or_else(|| "postgres".into()),
    };
    let schema_filter = opts
        .schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let client = handle.get_client(Some(&db_name)).await?;

    if opts.search_tables || opts.search_views {
        let rows = client
            .query(
                "SELECT n.nspname, c.relname, c.relkind::text, \
                        COALESCE(obj_description(c.oid, 'pg_class'), ''), \
                        CASE WHEN c.relkind IN ('v', 'm') THEN COALESCE(pg_get_viewdef(c.oid, true), '') ELSE '' END \
                 FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind IN ('r', 'p', 'v', 'm') \
                   AND (($1::text IS NOT NULL AND n.nspname = $1) \
                        OR ($1::text IS NULL AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')))",
                &[&schema_filter],
            )
            .await
            .map_err(|e| AppError::Driver(format!("Search PostgreSQL objects failed: {e}")))?;

        for row in rows {
            let sch: String = row.get(0);
            let name: String = row.get(1);
            let kind: String = row.get(2);
            let comment: String = row.get(3);
            let view_def: String = row.get(4);
            let is_view = matches!(kind.as_str(), "v" | "m");
            if (is_view && !opts.search_views) || (!is_view && !opts.search_tables) {
                continue;
            }
            *scanned += 1;
            let obj_type = if is_view { "view" } else { "table" };
            let matched = push_hit_if_match(
                hits,
                max_results,
                truncated,
                needle,
                opts.case_sensitive,
                &db_name,
                Some(&sch),
                obj_type,
                &name,
                None,
                "name",
                &name,
            );
            if !matched && !comment.is_empty() {
                push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    obj_type,
                    &name,
                    None,
                    "comment",
                    &comment,
                );
            }
            if is_view && !view_def.is_empty() {
                push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    obj_type,
                    &name,
                    None,
                    "definition",
                    &view_def,
                );
            }
            if *truncated {
                return Ok(());
            }
        }
    }

    if opts.search_columns && !*truncated {
        let rows = client
            .query(
                "SELECT n.nspname, c.relname, a.attname, \
                        COALESCE(col_description(c.oid, a.attnum), '') \
                 FROM pg_attribute a \
                 JOIN pg_class c ON c.oid = a.attrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE a.attnum > 0 AND NOT a.attisdropped \
                   AND c.relkind IN ('r', 'p', 'v', 'm') \
                   AND (($1::text IS NOT NULL AND n.nspname = $1) \
                        OR ($1::text IS NULL AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')))",
                &[&schema_filter],
            )
            .await
            .map_err(|e| AppError::Driver(format!("Search PostgreSQL columns failed: {e}")))?;

        for row in rows {
            let sch: String = row.get(0);
            let tbl: String = row.get(1);
            let col: String = row.get(2);
            let comment: String = row.get(3);
            *scanned += 1;
            let matched = push_hit_if_match(
                hits,
                max_results,
                truncated,
                needle,
                opts.case_sensitive,
                &db_name,
                Some(&sch),
                "column",
                &col,
                Some(&tbl),
                "name",
                &col,
            );
            if !matched && !comment.is_empty() {
                push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    "column",
                    &col,
                    Some(&tbl),
                    "comment",
                    &comment,
                );
            }
            if *truncated {
                return Ok(());
            }
        }
    }

    if opts.search_routines && !*truncated {
        let rows = client
            .query(
                "SELECT n.nspname, p.proname, p.prokind::text, COALESCE(p.prosrc, '') \
                 FROM pg_proc p \
                 JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.prokind IN ('f', 'p') \
                   AND (($1::text IS NOT NULL AND n.nspname = $1) \
                        OR ($1::text IS NULL AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')))",
                &[&schema_filter],
            )
            .await
            .map_err(|e| AppError::Driver(format!("Search PostgreSQL routines failed: {e}")))?;

        for row in rows {
            let sch: String = row.get(0);
            let name: String = row.get(1);
            let kind: String = row.get(2);
            let src: String = row.get(3);
            *scanned += 1;
            let obj_type = if kind == "p" { "procedure" } else { "function" };
            let matched = push_hit_if_match(
                hits,
                max_results,
                truncated,
                needle,
                opts.case_sensitive,
                &db_name,
                Some(&sch),
                obj_type,
                &name,
                None,
                "name",
                &name,
            );
            if !matched && !src.is_empty() {
                push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    obj_type,
                    &name,
                    None,
                    "definition",
                    &src,
                );
            }
            if *truncated {
                return Ok(());
            }
        }
    }

    if opts.search_triggers && !*truncated {
        let rows = client
            .query(
                "SELECT n.nspname, c.relname, t.tgname, COALESCE(pg_get_triggerdef(t.oid, true), '') \
                 FROM pg_trigger t \
                 JOIN pg_class c ON c.oid = t.tgrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE NOT t.tgisinternal \
                   AND (($1::text IS NOT NULL AND n.nspname = $1) \
                        OR ($1::text IS NULL AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')))",
                &[&schema_filter],
            )
            .await
            .map_err(|e| AppError::Driver(format!("Search PostgreSQL triggers failed: {e}")))?;

        for row in rows {
            let sch: String = row.get(0);
            let tbl: String = row.get(1);
            let name: String = row.get(2);
            let def: String = row.get(3);
            *scanned += 1;
            let matched = push_hit_if_match(
                hits,
                max_results,
                truncated,
                needle,
                opts.case_sensitive,
                &db_name,
                Some(&sch),
                "trigger",
                &name,
                Some(&tbl),
                "name",
                &name,
            );
            if !matched && !def.is_empty() {
                push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    "trigger",
                    &name,
                    Some(&tbl),
                    "definition",
                    &def,
                );
            }
            if *truncated {
                return Ok(());
            }
        }
    }

    Ok(())
}

async fn search_sqlite(
    handle: &SqliteHandle,
    opts: &DbSearchOptions,
    needle: &str,
    max_results: usize,
    hits: &mut Vec<DbSearchHit>,
    truncated: &mut bool,
    scanned: &mut usize,
) -> Result<(), AppError> {
    let db_name = opts
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string();
    let needle_owned = needle.to_string();
    let opts_owned = opts.clone();

    let (found, was_truncated, count) = handle
        .run(move |conn| {
            let db_q = crate::driver::sql_split::quote_double_ident(&db_name)?;
            let master_sql = format!(
                "SELECT type, name, tbl_name, COALESCE(sql, '') FROM {db_q}.sqlite_master \
                 WHERE type IN ('table', 'view', 'trigger') AND name NOT LIKE 'sqlite_%'"
            );
            let mut stmt = conn
                .prepare(&master_sql)
                .map_err(|e| AppError::Driver(format!("Search SQLite master failed: {e}")))?;
            let objs: Vec<(String, String, String, String)> = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .map_err(|e| AppError::Driver(format!("Search SQLite query failed: {e}")))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Driver(format!("Search SQLite row failed: {e}")))?;

            let mut local_hits = Vec::new();
            let mut local_trunc = false;
            let mut local_scanned = 0usize;

            for (otype, name, tbl_name, ddl) in objs {
                if local_trunc {
                    break;
                }
                let want_obj = match otype.as_str() {
                    "table" => opts_owned.search_tables,
                    "view" => opts_owned.search_views,
                    "trigger" => opts_owned.search_triggers,
                    _ => false,
                };
                if want_obj {
                    local_scanned += 1;
                    let parent = if otype == "trigger" {
                        Some(tbl_name.as_str())
                    } else {
                        None
                    };
                    let matched = push_hit_if_match(
                        &mut local_hits,
                        max_results,
                        &mut local_trunc,
                        &needle_owned,
                        opts_owned.case_sensitive,
                        &db_name,
                        None,
                        &otype,
                        &name,
                        parent,
                        "name",
                        &name,
                    );
                    if !matched && !ddl.is_empty() && matches!(otype.as_str(), "view" | "trigger" | "table")
                    {
                        push_hit_if_match(
                            &mut local_hits,
                            max_results,
                            &mut local_trunc,
                            &needle_owned,
                            opts_owned.case_sensitive,
                            &db_name,
                            None,
                            &otype,
                            &name,
                            parent,
                            "definition",
                            &ddl,
                        );
                    }
                }

                if opts_owned.search_columns && matches!(otype.as_str(), "table" | "view") && !local_trunc {
                    let tbl_q = crate::driver::sql_split::quote_double_ident(&name)?;
                    let mut p_stmt = conn
                        .prepare(&format!("PRAGMA {db_q}.table_info({tbl_q})"))
                        .map_err(|e| AppError::Driver(format!("PRAGMA table_info failed: {e}")))?;
                    let cols: Vec<String> = p_stmt
                        .query_map([], |row| row.get(1))
                        .map_err(|e| AppError::Driver(format!("Read columns failed: {e}")))?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| AppError::Driver(format!("Read column row failed: {e}")))?;
                    for col_name in cols {
                        local_scanned += 1;
                        push_hit_if_match(
                            &mut local_hits,
                            max_results,
                            &mut local_trunc,
                            &needle_owned,
                            opts_owned.case_sensitive,
                            &db_name,
                            None,
                            "column",
                            &col_name,
                            Some(&name),
                            "name",
                            &col_name,
                        );
                        if local_trunc {
                            break;
                        }
                    }
                }
            }

            Ok((local_hits, local_trunc, local_scanned))
        })
        .await?;

    *hits = found;
    *truncated = was_truncated;
    *scanned = count;
    Ok(())
}

async fn search_clickhouse(
    handle: &ClickHouseHandle,
    opts: &DbSearchOptions,
    needle: &str,
    max_results: usize,
    hits: &mut Vec<DbSearchHit>,
    truncated: &mut bool,
    scanned: &mut usize,
) -> Result<(), AppError> {
    let target_dbs: Vec<String> = match opts.database.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        Some(db) => vec![db.to_string()],
        None => clickhouse::list_databases(handle)
            .await?
            .into_iter()
            .filter(|db| {
                !matches!(
                    db.to_ascii_lowercase().as_str(),
                    "system" | "information_schema"
                )
            })
            .collect(),
    };

    for db in target_dbs {
        if *truncated {
            break;
        }
        let db_esc = clickhouse::escape_ch_string_literal(&db);

        if opts.search_tables || opts.search_views {
            let sql = format!(
                "SELECT name, engine, comment, as_select FROM system.tables WHERE database = '{db_esc}'"
            );
            let (_, rows, _) = handle.query_json_compact(&sql, None, None, true).await?;
            for r in rows {
                let name = cell_to_text(r.first());
                let engine = cell_to_text(r.get(1));
                let comment = cell_to_text(r.get(2));
                let as_select = cell_to_text(r.get(3));
                let is_view = engine.eq_ignore_ascii_case("View")
                    || engine.eq_ignore_ascii_case("MaterializedView");
                if (is_view && !opts.search_views) || (!is_view && !opts.search_tables) {
                    continue;
                }
                *scanned += 1;
                let obj_type = if is_view { "view" } else { "table" };
                let matched = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db,
                    None,
                    obj_type,
                    &name,
                    None,
                    "name",
                    &name,
                );
                if !matched && !comment.is_empty() {
                    push_hit_if_match(
                        hits,
                        max_results,
                        truncated,
                        needle,
                        opts.case_sensitive,
                        &db,
                        None,
                        obj_type,
                        &name,
                        None,
                        "comment",
                        &comment,
                    );
                }
                if is_view && !as_select.is_empty() {
                    push_hit_if_match(
                        hits,
                        max_results,
                        truncated,
                        needle,
                        opts.case_sensitive,
                        &db,
                        None,
                        obj_type,
                        &name,
                        None,
                        "definition",
                        &as_select,
                    );
                }
                if *truncated {
                    break;
                }
            }
        }

        if opts.search_columns && !*truncated {
            let sql = format!(
                "SELECT table, name, comment FROM system.columns WHERE database = '{db_esc}'"
            );
            let (_, rows, _) = handle.query_json_compact(&sql, None, None, true).await?;
            for r in rows {
                let tbl = cell_to_text(r.first());
                let col = cell_to_text(r.get(1));
                let comment = cell_to_text(r.get(2));
                *scanned += 1;
                let matched = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db,
                    None,
                    "column",
                    &col,
                    Some(&tbl),
                    "name",
                    &col,
                );
                if !matched && !comment.is_empty() {
                    push_hit_if_match(
                        hits,
                        max_results,
                        truncated,
                        needle,
                        opts.case_sensitive,
                        &db,
                        None,
                        "column",
                        &col,
                        Some(&tbl),
                        "comment",
                        &comment,
                    );
                }
                if *truncated {
                    break;
                }
            }
        }
    }

    Ok(())
}

async fn search_mssql(
    handle: &MssqlHandle,
    opts: &DbSearchOptions,
    needle: &str,
    max_results: usize,
    hits: &mut Vec<DbSearchHit>,
    truncated: &mut bool,
    scanned: &mut usize,
) -> Result<(), AppError> {
    let db_name = match opts.database.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => d.to_string(),
        None => mssql::list_databases(handle)
            .await?
            .into_iter()
            .find(|d| !mssql::is_protected_database(d))
            .unwrap_or_else(|| "master".into()),
    };
    let schema_clause = match opts.schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => format!(" AND s.name = N'{}'", s.replace('\'', "''")),
        None => String::new(),
    };

    if opts.search_tables || opts.search_views || opts.search_routines || opts.search_triggers {
        let sql = format!(
            "SELECT s.name, o.name, RTRIM(o.type), \
                    COALESCE(OBJECT_NAME(o.parent_object_id), N''), \
                    COALESCE(m.definition, N'') \
             FROM sys.objects o \
             JOIN sys.schemas s ON s.schema_id = o.schema_id \
             LEFT JOIN sys.sql_modules m ON m.object_id = o.object_id \
             WHERE o.is_ms_shipped = 0 \
               AND o.type IN ('U', 'V', 'P', 'FN', 'IF', 'TF', 'TR'){schema_clause}"
        );
        let res = mssql::execute_statements(handle, true, Some(&db_name), &[sql], Some(10_000), |_| {})
            .await?;
        if let Some(rs) = res.into_iter().next() {
            for r in rs.rows {
                let sch = cell_to_text(r.first());
                let name = cell_to_text(r.get(1));
                let code = cell_to_text(r.get(2)).to_ascii_uppercase();
                let parent = cell_to_text(r.get(3));
                let def = cell_to_text(r.get(4));
                let (obj_type, want) = match code.as_str() {
                    "U" => ("table", opts.search_tables),
                    "V" => ("view", opts.search_views),
                    "P" => ("procedure", opts.search_routines),
                    "FN" | "IF" | "TF" => ("function", opts.search_routines),
                    "TR" => ("trigger", opts.search_triggers),
                    _ => continue,
                };
                if !want {
                    continue;
                }
                *scanned += 1;
                let parent_opt = if parent.is_empty() {
                    None
                } else {
                    Some(parent.as_str())
                };
                let matched = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    obj_type,
                    &name,
                    parent_opt,
                    "name",
                    &name,
                );
                if !matched && !def.is_empty() {
                    push_hit_if_match(
                        hits,
                        max_results,
                        truncated,
                        needle,
                        opts.case_sensitive,
                        &db_name,
                        Some(&sch),
                        obj_type,
                        &name,
                        parent_opt,
                        "definition",
                        &def,
                    );
                }
                if *truncated {
                    return Ok(());
                }
            }
        }
    }

    if opts.search_columns && !*truncated {
        let sql = format!(
            "SELECT s.name, o.name, c.name, COALESCE(CAST(ep.value AS NVARCHAR(4000)), N'') \
             FROM sys.columns c \
             JOIN sys.objects o ON o.object_id = c.object_id \
             JOIN sys.schemas s ON s.schema_id = o.schema_id \
             LEFT JOIN sys.extended_properties ep \
               ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.name = N'MS_Description' \
             WHERE o.is_ms_shipped = 0 AND o.type IN ('U', 'V'){schema_clause}"
        );
        let res = mssql::execute_statements(handle, true, Some(&db_name), &[sql], Some(20_000), |_| {})
            .await?;
        if let Some(rs) = res.into_iter().next() {
            for r in rs.rows {
                let sch = cell_to_text(r.first());
                let tbl = cell_to_text(r.get(1));
                let col = cell_to_text(r.get(2));
                let comment = cell_to_text(r.get(3));
                *scanned += 1;
                let matched = push_hit_if_match(
                    hits,
                    max_results,
                    truncated,
                    needle,
                    opts.case_sensitive,
                    &db_name,
                    Some(&sch),
                    "column",
                    &col,
                    Some(&tbl),
                    "name",
                    &col,
                );
                if !matched && !comment.is_empty() {
                    push_hit_if_match(
                        hits,
                        max_results,
                        truncated,
                        needle,
                        opts.case_sensitive,
                        &db_name,
                        Some(&sch),
                        "column",
                        &col,
                        Some(&tbl),
                        "comment",
                        &comment,
                    );
                }
                if *truncated {
                    return Ok(());
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::sqlite;
    use crate::driver::{ConnectionConfig, ConnectionOptions, DbType};
    use std::sync::Arc;

    #[test]
    fn make_snippet_is_utf8_safe_and_centers_match() {
        let text = "SELECT '你好世界'\nFROM users\nWHERE email LIKE '%alice@example.com%' AND status = 'active'";
        let snip = make_snippet(text, "alice@example", false);
        assert!(snip.contains("alice@example"));
        assert!(!snip.contains('\n'));

        let unicode = "前置中文内容很多很多".repeat(6) + "目标Key" + &"后续中文内容很多很多".repeat(12);
        let usnip = make_snippet(&unicode, "目标key", false);
        assert!(usnip.starts_with('…'));
        assert!(usnip.ends_with('…'));
        assert!(usnip.contains("目标Key"));
    }

    #[tokio::test]
    async fn sqlite_search_finds_tables_columns_views_and_triggers() {
        let tmp = std::env::temp_dir().join(format!("dbcat-search-{}.sqlite", uuid::Uuid::new_v4()));
        let cfg = ConnectionConfig {
            id: "s1".into(),
            db_type: DbType::Sqlite,
            host: tmp.to_string_lossy().into_owned(),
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
        sqlite::execute_statements(
            &handle,
            false,
            &[
                "CREATE TABLE customers (id INTEGER PRIMARY KEY, loyalty_code TEXT)".into(),
                "CREATE VIEW active_customers AS SELECT id, loyalty_code FROM customers".into(),
                "CREATE TRIGGER trg_customers_insert AFTER INSERT ON customers BEGIN SELECT 1; END".into(),
            ],
            None,
        )
        .await
        .unwrap();

        let active = ActiveConnection {
            backend: DriverBackend::Sqlite(handle),
            read_only: false,
            db_type: DbType::Sqlite,
            config: Arc::new(cfg),
            local_port: None,
            tunnel: None,
        };

        let opts = DbSearchOptions {
            database: Some("main".into()),
            schema: None,
            query: "loyalty_code".into(),
            search_tables: true,
            search_views: true,
            search_columns: true,
            search_routines: true,
            search_triggers: true,
            case_sensitive: false,
            max_results: Some(50),
        };
        let res = search_database_objects(&active, &opts).await.unwrap();
        assert!(res.hits.iter().any(|h| h.object_type == "column" && h.object_name == "loyalty_code"));
        assert!(res.hits.iter().any(|h| h.object_type == "view" && h.object_name == "active_customers" && h.matched_in == "definition"));
        let _ = std::fs::remove_file(&tmp);
    }
}
