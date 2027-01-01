use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::sql_split::{
    analyze_destructive_statements, quote_double_ident, quote_mysql_ident,
};
use crate::driver::{
    clickhouse, ddl, mssql, mysql, postgres, sqlite, ColumnDesign, DbType, ForeignKeyDesign,
    IndexDesign, TableDesignDraft,
};
use crate::error::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaEndpoint {
    pub connection_id: String,
    pub database: String,
    #[serde(default)]
    pub schema: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaDiffOptions {
    #[serde(default = "default_true")]
    pub include_drops: bool,
    #[serde(default = "default_true")]
    pub include_views: bool,
    #[serde(default)]
    pub ignore_comments: bool,
    #[serde(default)]
    pub ignore_table_options: bool,
}

fn default_true() -> bool {
    true
}

impl Default for SchemaDiffOptions {
    fn default() -> Self {
        Self {
            include_drops: true,
            include_views: true,
            ignore_comments: false,
            ignore_table_options: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffObjectKind {
    Table,
    View,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffAction {
    Create,
    Alter,
    Drop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaDiffItem {
    pub id: String,
    pub kind: DiffObjectKind,
    pub action: DiffAction,
    pub name: String,
    pub statements: Vec<String>,
    pub changes: Vec<String>,
    pub destructive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaDiffResult {
    pub source_engine: String,
    pub target_engine: String,
    pub items: Vec<SchemaDiffItem>,
    pub identical_tables: usize,
    pub identical_views: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaDiffApplyResult {
    pub executed_statements: usize,
    pub duration_ms: u64,
}

pub fn check_engine_compatibility(source: DbType, target: DbType) -> Result<(), AppError> {
    if matches!(source, DbType::Redis | DbType::Mongo)
        || matches!(target, DbType::Redis | DbType::Mongo)
    {
        return Err(AppError::InvalidInput(
            "Schema diff is only supported for SQL engines".into(),
        ));
    }
    let compatible = matches!(
        (source, target),
        (DbType::Mysql | DbType::Mariadb, DbType::Mysql | DbType::Mariadb)
            | (DbType::Postgres, DbType::Postgres)
            | (DbType::Sqlite, DbType::Sqlite)
            | (DbType::Mssql, DbType::Mssql)
            | (DbType::Clickhouse, DbType::Clickhouse)
    );
    if !compatible {
        return Err(AppError::InvalidInput(format!(
            "Cannot compare incompatible engines: {} vs {}",
            source.display_name(),
            target.display_name()
        )));
    }
    Ok(())
}

fn name_key(engine: DbType, name: &str) -> String {
    let trimmed = name.trim();
    if engine == DbType::Postgres {
        trimmed.to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn quote_table(
    engine: DbType,
    target_db: &str,
    target_schema: Option<&str>,
    table: &str,
) -> Result<String, AppError> {
    match engine {
        DbType::Mysql | DbType::Mariadb => Ok(format!(
            "{}.{}",
            quote_mysql_ident(target_db)?,
            quote_mysql_ident(table.trim())?
        )),
        DbType::Postgres => postgres::quote_pg_table(target_schema, table.trim()),
        DbType::Sqlite => {
            let db = target_db.trim();
            let db_q = if db.is_empty() {
                quote_double_ident("main")?
            } else {
                quote_double_ident(db)?
            };
            Ok(format!("{db_q}.{}", quote_double_ident(table.trim())?))
        }
        DbType::Mssql => {
            let sch = target_schema
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("dbo");
            Ok(format!(
                "{}.{}",
                mssql::quote_mssql_ident(sch)?,
                mssql::quote_mssql_ident(table.trim())?
            ))
        }
        DbType::Clickhouse => Ok(format!(
            "{}.{}",
            quote_mysql_ident(target_db)?,
            quote_mysql_ident(table.trim())?
        )),
        DbType::Redis | DbType::Mongo => Err(AppError::InvalidInput(
            "Schema diff is only supported for SQL engines".into(),
        )),
    }
}

fn sanitize_fk_rule_str(rule: &str) -> &'static str {
    match rule.trim().to_ascii_uppercase().as_str() {
        "CASCADE" => "CASCADE",
        "SET NULL" => "SET NULL",
        "NO ACTION" => "NO ACTION",
        "SET DEFAULT" => "SET DEFAULT",
        _ => "RESTRICT",
    }
}

fn normalize_opt(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn describe_column_diff(engine: DbType, target: &ColumnDesign, source: &ColumnDesign) -> Vec<String> {
    let mut notes = Vec::new();
    if !target
        .column_type
        .trim()
        .eq_ignore_ascii_case(source.column_type.trim())
    {
        notes.push(format!(
            "~ column {}: type {} -> {}",
            source.name.trim(),
            target.column_type.trim(),
            source.column_type.trim()
        ));
    }
    let t_null = if engine == DbType::Mysql || engine == DbType::Mariadb {
        target.nullable && !target.primary_key
    } else {
        target.nullable
    };
    let s_null = if engine == DbType::Mysql || engine == DbType::Mariadb {
        source.nullable && !source.primary_key
    } else {
        source.nullable
    };
    if t_null != s_null {
        notes.push(format!(
            "~ column {}: nullable {} -> {}",
            source.name.trim(),
            t_null,
            s_null
        ));
    }
    if target.auto_increment != source.auto_increment {
        notes.push(format!(
            "~ column {}: auto_increment {} -> {}",
            source.name.trim(),
            target.auto_increment,
            source.auto_increment
        ));
    }
    if normalize_opt(&target.default_value) != normalize_opt(&source.default_value) {
        notes.push(format!(
            "~ column {}: default {} -> {}",
            source.name.trim(),
            normalize_opt(&target.default_value).unwrap_or("NONE"),
            normalize_opt(&source.default_value).unwrap_or("NONE")
        ));
    }
    if target.comment.trim() != source.comment.trim() {
        notes.push(format!("~ column {}: comment changed", source.name.trim()));
    }
    notes
}

fn idx_differs(a: &IndexDesign, b: &IndexDesign) -> bool {
    a.unique != b.unique
        || a.columns != b.columns
        || !a.index_type.trim().eq_ignore_ascii_case(b.index_type.trim())
}

fn fk_differs(a: &ForeignKeyDesign, b: &ForeignKeyDesign) -> bool {
    a.columns != b.columns
        || a.ref_table.trim() != b.ref_table.trim()
        || a.ref_columns != b.ref_columns
        || sanitize_fk_rule_str(&a.on_delete) != sanitize_fk_rule_str(&b.on_delete)
        || sanitize_fk_rule_str(&a.on_update) != sanitize_fk_rule_str(&b.on_update)
}

fn align_drafts_for_diff(
    engine: DbType,
    target_orig: &TableDesignDraft,
    source_orig: &TableDesignDraft,
    options: &SchemaDiffOptions,
) -> (TableDesignDraft, TableDesignDraft, Vec<String>) {
    let mut tgt = target_orig.clone();
    let mut src = source_orig.clone();
    let mut changes = Vec::new();

    // Ensure table name stays anchored to target's exact name (for case-insensitive match).
    src.name = tgt.name.trim().to_string();

    if options.ignore_comments {
        tgt.comment.clear();
        src.comment.clear();
        for c in &mut tgt.columns {
            c.comment.clear();
        }
        for c in &mut src.columns {
            c.comment.clear();
        }
    } else if tgt.comment.trim() != src.comment.trim() {
        changes.push("~ table comment changed".into());
    }

    if options.ignore_table_options {
        src.engine = tgt.engine.clone();
        src.charset = tgt.charset.clone();
        src.collation = tgt.collation.clone();
    } else {
        if !tgt.engine.trim().eq_ignore_ascii_case(src.engine.trim())
            && !src.engine.trim().is_empty()
            && matches!(engine, DbType::Mysql | DbType::Mariadb)
        {
            changes.push(format!("~ engine: {} -> {}", tgt.engine.trim(), src.engine.trim()));
        }
        if !tgt.charset.trim().eq_ignore_ascii_case(src.charset.trim())
            && !src.charset.trim().is_empty()
            && matches!(engine, DbType::Mysql | DbType::Mariadb)
        {
            changes.push(format!(
                "~ charset: {} -> {}",
                tgt.charset.trim(),
                src.charset.trim()
            ));
        }
    }

    // Align columns
    for c in &mut tgt.columns {
        c.original_name = Some(c.name.trim().to_string());
    }
    let tgt_cols: BTreeMap<String, &ColumnDesign> = tgt
        .columns
        .iter()
        .map(|c| (name_key(engine, &c.name), c))
        .collect();
    let mut seen_cols = BTreeSet::new();
    for col in &mut src.columns {
        let key = name_key(engine, &col.name);
        if let Some(prev) = tgt_cols.get(&key) {
            seen_cols.insert(key);
            col.original_name = Some(prev.name.trim().to_string());
            // Keep target casing if matched case-insensitively on MySQL/SQLite.
            col.name = prev.name.trim().to_string();
            changes.extend(describe_column_diff(engine, prev, col));
        } else {
            col.original_name = None;
            changes.push(format!(
                "+ column {} ({})",
                col.name.trim(),
                col.column_type.trim()
            ));
        }
    }
    for prev in &tgt.columns {
        let key = name_key(engine, &prev.name);
        if !seen_cols.contains(&key) {
            changes.push(format!("- column {}", prev.name.trim()));
        }
    }

    // Check primary key differences
    let tgt_pk: Vec<String> = tgt
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| name_key(engine, &c.name))
        .collect();
    let src_pk: Vec<String> = src
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| name_key(engine, &c.name))
        .collect();
    if tgt_pk != src_pk {
        changes.push("~ primary key changed".into());
    }

    // Align indexes
    for idx in &mut tgt.indexes {
        idx.original_name = Some(idx.name.trim().to_string());
    }
    let tgt_idxs: BTreeMap<String, &IndexDesign> = tgt
        .indexes
        .iter()
        .map(|i| (name_key(engine, &i.name), i))
        .collect();
    let mut seen_idxs = BTreeSet::new();
    for idx in &mut src.indexes {
        let key = name_key(engine, &idx.name);
        if let Some(prev) = tgt_idxs.get(&key) {
            seen_idxs.insert(key);
            idx.original_name = Some(prev.name.trim().to_string());
            idx.name = prev.name.trim().to_string();
            if idx_differs(prev, idx) {
                changes.push(format!("~ index {} changed", idx.name));
            }
        } else {
            idx.original_name = None;
            changes.push(format!(
                "+ {}index {} ({})",
                if idx.unique { "unique " } else { "" },
                idx.name.trim(),
                idx.columns.join(", ")
            ));
        }
    }
    for prev in &tgt.indexes {
        let key = name_key(engine, &prev.name);
        if !seen_idxs.contains(&key) {
            changes.push(format!("- index {}", prev.name.trim()));
        }
    }

    // Align foreign keys
    for fk in &mut tgt.foreign_keys {
        fk.original_name = Some(fk.name.trim().to_string());
    }
    let tgt_fks: BTreeMap<String, &ForeignKeyDesign> = tgt
        .foreign_keys
        .iter()
        .map(|f| (name_key(engine, &f.name), f))
        .collect();
    let mut seen_fks = BTreeSet::new();
    for fk in &mut src.foreign_keys {
        let key = name_key(engine, &fk.name);
        if let Some(prev) = tgt_fks.get(&key) {
            seen_fks.insert(key);
            fk.original_name = Some(prev.name.trim().to_string());
            fk.name = prev.name.trim().to_string();
            if fk_differs(prev, fk) {
                changes.push(format!("~ foreign key {} changed", fk.name));
            }
        } else {
            fk.original_name = None;
            changes.push(format!(
                "+ foreign key {} -> {} ({})",
                fk.name.trim(),
                fk.ref_table.trim(),
                fk.ref_columns.join(", ")
            ));
        }
    }
    for prev in &tgt.foreign_keys {
        let key = name_key(engine, &prev.name);
        if !seen_fks.contains(&key) {
            changes.push(format!("- foreign key {}", prev.name.trim()));
        }
    }

    (tgt, src, changes)
}

fn generate_pg_fk_alter_sql(
    schema: Option<&str>,
    tgt: &TableDesignDraft,
    src: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    let sch = postgres::normalize_schema(schema);
    let tbl_q = postgres::quote_pg_table(Some(sch), tgt.name.trim())?;
    let mut drops = Vec::new();
    let mut adds = Vec::new();

    let tgt_fks: BTreeMap<&str, &ForeignKeyDesign> = tgt
        .foreign_keys
        .iter()
        .map(|f| (f.name.trim(), f))
        .collect();
    let mut kept = BTreeSet::new();

    for fk in &src.foreign_keys {
        if let Some(on) = fk.original_name.as_deref() {
            if let Some(prev) = tgt_fks.get(on) {
                if !fk_differs(prev, fk) {
                    kept.insert(on);
                    continue;
                }
            }
        }
        adds.push(fk);
    }

    for old_fk in &tgt.foreign_keys {
        let name = old_fk.name.trim();
        if !kept.contains(name) {
            drops.push(format!(
                "ALTER TABLE {tbl_q} DROP CONSTRAINT IF EXISTS {};",
                quote_double_ident(name)?
            ));
        }
    }

    let mut stmts = drops;
    for fk in adds {
        if fk.columns.is_empty() || fk.ref_columns.is_empty() {
            continue;
        }
        let cols = fk
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let ref_tbl = postgres::quote_pg_table(Some(sch), fk.ref_table.trim())?;
        let ref_cols = fk
            .ref_columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let on_del = sanitize_fk_rule_str(&fk.on_delete);
        let on_upd = sanitize_fk_rule_str(&fk.on_update);
        stmts.push(format!(
            "ALTER TABLE {tbl_q} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {ref_tbl} ({}) ON DELETE {on_del} ON UPDATE {on_upd};",
            quote_double_ident(fk.name.trim())?,
            cols.join(", "),
            ref_cols.join(", ")
        ));
    }

    Ok(stmts)
}

/// Pure table diff function (target → source migration direction).
/// Generates executable SQL statements that bring `target_tables` to match `source_tables`.
pub fn diff_table_designs(
    engine: DbType,
    target_db: &str,
    target_schema: Option<&str>,
    source_tables: &[TableDesignDraft],
    target_tables: &[TableDesignDraft],
    options: &SchemaDiffOptions,
) -> Result<(Vec<SchemaDiffItem>, usize), AppError> {
    if matches!(engine, DbType::Redis | DbType::Mongo) {
        return Err(AppError::InvalidInput(
            "Schema diff is only supported for SQL engines".into(),
        ));
    }

    let tgt_map: BTreeMap<String, &TableDesignDraft> = target_tables
        .iter()
        .map(|t| (name_key(engine, &t.name), t))
        .collect();
    let src_map: BTreeMap<String, &TableDesignDraft> = source_tables
        .iter()
        .map(|t| (name_key(engine, &t.name), t))
        .collect();

    let mut items = Vec::new();
    let mut identical = 0usize;

    for (key, src) in &src_map {
        match tgt_map.get(key) {
            None => {
                let statements = match engine {
                    DbType::Mysql | DbType::Mariadb => {
                        vec![ddl::generate_create_table_sql(target_db, src)?]
                    }
                    DbType::Postgres => postgres::generate_create_table_sql(target_schema, src)?,
                    DbType::Sqlite => sqlite::generate_create_table_sql(target_db, src)?,
                    DbType::Mssql => mssql::generate_create_table_sql(target_schema, src)?,
                    DbType::Clickhouse => clickhouse::generate_create_table_sql(target_db, src)?,
                    DbType::Redis | DbType::Mongo => unreachable!(),
                };
                items.push(SchemaDiffItem {
                    id: format!("table:create:{}", src.name.trim()),
                    kind: DiffObjectKind::Table,
                    action: DiffAction::Create,
                    name: src.name.trim().to_string(),
                    changes: vec![format!("+ table {} ({} columns)", src.name.trim(), src.columns.len())],
                    destructive: false,
                    statements,
                });
            }
            Some(tgt) => {
                let (aligned_tgt, aligned_src, changes) =
                    align_drafts_for_diff(engine, tgt, src, options);
                let mut statements = match engine {
                    DbType::Mysql | DbType::Mariadb => {
                        ddl::generate_alter_table_sql(target_db, &aligned_tgt, &aligned_src)?
                    }
                    DbType::Postgres => {
                        let mut s = postgres::generate_alter_table_sql(
                            target_schema,
                            &aligned_tgt,
                            &aligned_src,
                        )?;
                        let fk_stmts =
                            generate_pg_fk_alter_sql(target_schema, &aligned_tgt, &aligned_src)?;
                        s.extend(fk_stmts);
                        s
                    }
                    DbType::Sqlite => {
                        sqlite::generate_alter_table_sql(target_db, &aligned_tgt, &aligned_src)?
                    }
                    DbType::Mssql => {
                        mssql::generate_alter_table_sql(target_schema, &aligned_tgt, &aligned_src)?
                    }
                    DbType::Clickhouse => {
                        clickhouse::generate_alter_table_sql(target_db, &aligned_tgt, &aligned_src)?
                    }
                    DbType::Redis | DbType::Mongo => unreachable!(),
                };

                if statements.is_empty() {
                    identical += 1;
                    continue;
                }

                // Filter out accidental trailing empties if any
                statements.retain(|s| !s.trim().is_empty());
                if statements.is_empty() {
                    identical += 1;
                    continue;
                }

                let destructive = !analyze_destructive_statements(&statements).is_empty();
                items.push(SchemaDiffItem {
                    id: format!("table:alter:{}", tgt.name.trim()),
                    kind: DiffObjectKind::Table,
                    action: DiffAction::Alter,
                    name: tgt.name.trim().to_string(),
                    statements,
                    changes,
                    destructive,
                });
            }
        }
    }

    if options.include_drops {
        for (key, tgt) in &tgt_map {
            if !src_map.contains_key(key) {
                let qualified = quote_table(engine, target_db, target_schema, &tgt.name)?;
                items.push(SchemaDiffItem {
                    id: format!("table:drop:{}", tgt.name.trim()),
                    kind: DiffObjectKind::Table,
                    action: DiffAction::Drop,
                    name: tgt.name.trim().to_string(),
                    statements: vec![format!("DROP TABLE {qualified};")],
                    changes: vec![format!("- table {}", tgt.name.trim())],
                    destructive: true,
                });
            }
        }
    }

    Ok((items, identical))
}

fn extract_view_body(ddl: &str) -> (bool, String) {
    let trimmed = ddl.trim().trim_end_matches(';').trim();
    let upper = trimmed.to_ascii_uppercase();
    let is_materialized = upper.starts_with("CREATE MATERIALIZED VIEW");
    if let Some(pos) = find_top_level_as_keyword(trimmed) {
        let body = trimmed[pos + 2..].trim().to_string();
        return (is_materialized, body);
    }
    (is_materialized, trimmed.to_string())
}

fn find_top_level_as_keyword(sql: &str) -> Option<usize> {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if b == b'`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'`' => in_backtick = true,
            b'(' => depth += 1,
            b')' => depth = (depth - 1).max(0),
            b'A' | b'a' if depth == 0 => {
                let prev_ws = i == 0 || bytes[i - 1].is_ascii_whitespace();
                let next_a = bytes.get(i + 1).is_some_and(|c| *c == b'S' || *c == b's');
                let after_ws = bytes
                    .get(i + 2)
                    .is_some_and(|c| c.is_ascii_whitespace());
                if prev_ws && next_a && after_ws {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn normalize_view_body(body: &str) -> String {
    body.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pure view diff function (target → source migration direction).
pub fn diff_views(
    engine: DbType,
    target_db: &str,
    target_schema: Option<&str>,
    source_views: &[(String, String)],
    target_views: &[(String, String)],
    options: &SchemaDiffOptions,
) -> Result<(Vec<SchemaDiffItem>, usize), AppError> {
    if !options.include_views {
        return Ok((Vec::new(), 0));
    }
    let tgt_map: BTreeMap<String, (&str, &str)> = target_views
        .iter()
        .map(|(n, d)| (name_key(engine, n), (n.as_str(), d.as_str())))
        .collect();
    let src_map: BTreeMap<String, (&str, &str)> = source_views
        .iter()
        .map(|(n, d)| (name_key(engine, n), (n.as_str(), d.as_str())))
        .collect();

    let mut items = Vec::new();
    let mut identical = 0usize;

    for (key, (src_name, src_ddl)) in &src_map {
        let (is_mat, src_body) = extract_view_body(src_ddl);
        let qualified = quote_table(engine, target_db, target_schema, src_name)?;
        match tgt_map.get(key) {
            None => {
                let stmt = if is_mat && engine == DbType::Postgres {
                    format!("CREATE MATERIALIZED VIEW {qualified} AS\n{src_body};")
                } else {
                    format!("CREATE VIEW {qualified} AS\n{src_body};")
                };
                items.push(SchemaDiffItem {
                    id: format!("view:create:{}", src_name.trim()),
                    kind: DiffObjectKind::View,
                    action: DiffAction::Create,
                    name: src_name.trim().to_string(),
                    statements: vec![stmt],
                    changes: vec![format!("+ view {}", src_name.trim())],
                    destructive: false,
                });
            }
            Some((tgt_name, tgt_ddl)) => {
                let (tgt_mat, tgt_body) = extract_view_body(tgt_ddl);
                if tgt_mat == is_mat
                    && normalize_view_body(&tgt_body) == normalize_view_body(&src_body)
                {
                    identical += 1;
                    continue;
                }
                let tgt_q = quote_table(engine, target_db, target_schema, tgt_name)?;
                let (statements, destructive) = match engine {
                    DbType::Mysql | DbType::Mariadb => (
                        vec![format!("CREATE OR REPLACE VIEW {tgt_q} AS\n{src_body};")],
                        false,
                    ),
                    DbType::Postgres if is_mat || tgt_mat => {
                        let drop_kw = if tgt_mat { "MATERIALIZED VIEW" } else { "VIEW" };
                        let create_kw = if is_mat { "MATERIALIZED VIEW" } else { "VIEW" };
                        (
                            vec![
                                format!("DROP {drop_kw} IF EXISTS {tgt_q};"),
                                format!("CREATE {create_kw} {tgt_q} AS\n{src_body};"),
                            ],
                            true,
                        )
                    }
                    DbType::Postgres => (
                        vec![format!("CREATE OR REPLACE VIEW {tgt_q} AS\n{src_body};")],
                        false,
                    ),
                    DbType::Mssql => (
                        vec![format!("CREATE OR ALTER VIEW {tgt_q} AS\n{src_body};")],
                        false,
                    ),
                    DbType::Clickhouse => (
                        vec![format!("CREATE OR REPLACE VIEW {tgt_q} AS\n{src_body};")],
                        false,
                    ),
                    DbType::Sqlite => (
                        vec![
                            format!("DROP VIEW IF EXISTS {tgt_q};"),
                            format!("CREATE VIEW {tgt_q} AS\n{src_body};"),
                        ],
                        true,
                    ),
                    DbType::Redis | DbType::Mongo => unreachable!(),
                };
                items.push(SchemaDiffItem {
                    id: format!("view:alter:{}", tgt_name.trim()),
                    kind: DiffObjectKind::View,
                    action: DiffAction::Alter,
                    name: tgt_name.trim().to_string(),
                    statements,
                    changes: vec!["~ view definition changed".into()],
                    destructive,
                });
            }
        }
    }

    if options.include_drops {
        for (key, (tgt_name, tgt_ddl)) in &tgt_map {
            if !src_map.contains_key(key) {
                let (tgt_mat, _) = extract_view_body(tgt_ddl);
                let tgt_q = quote_table(engine, target_db, target_schema, tgt_name)?;
                let kw = if tgt_mat && engine == DbType::Postgres {
                    "MATERIALIZED VIEW"
                } else {
                    "VIEW"
                };
                items.push(SchemaDiffItem {
                    id: format!("view:drop:{}", tgt_name.trim()),
                    kind: DiffObjectKind::View,
                    action: DiffAction::Drop,
                    name: tgt_name.trim().to_string(),
                    statements: vec![format!("DROP {kw} {tgt_q};")],
                    changes: vec![format!("- view {}", tgt_name.trim())],
                    destructive: true,
                });
            }
        }
    }

    Ok((items, identical))
}

async fn load_endpoint_schema(
    conn: &ActiveConnection,
    endpoint: &SchemaEndpoint,
    include_views: bool,
) -> Result<(Vec<TableDesignDraft>, Vec<(String, String)>), AppError> {
    let objs = match &conn.backend {
        DriverBackend::Mysql(pool) => {
            mysql::list_database_objects(pool, &endpoint.database).await?
        }
        DriverBackend::Postgres(handle) => {
            postgres::list_database_objects(handle, &endpoint.database, endpoint.schema.as_deref())
                .await?
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::list_database_objects(handle, &endpoint.database).await?
        }
        DriverBackend::Mssql(handle) => {
            mssql::list_database_objects(handle, &endpoint.database, endpoint.schema.as_deref())
                .await?
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::list_database_objects(handle, &endpoint.database).await?
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => {
            return Err(AppError::InvalidInput(
                "Schema diff is only supported for SQL engines".into(),
            ));
        }
    };

    let mut tables = Vec::with_capacity(objs.tables.len());
    for chunk in objs.tables.chunks(4) {
        let mut set = tokio::task::JoinSet::new();
        for t in chunk {
            let backend = conn.backend.clone();
            let db = endpoint.database.clone();
            let sch = endpoint.schema.clone();
            let name = t.name.clone();
            set.spawn(async move {
                match backend {
                    DriverBackend::Mysql(pool) => mysql::get_table_design(&pool, &db, &name).await,
                    DriverBackend::Postgres(handle) => {
                        postgres::get_table_design(&handle, &db, sch.as_deref(), &name).await
                    }
                    DriverBackend::Sqlite(handle) => {
                        sqlite::get_table_design(&handle, &db, &name).await
                    }
                    DriverBackend::Mssql(handle) => {
                        mssql::get_table_design(&handle, &db, sch.as_deref(), &name).await
                    }
                    DriverBackend::ClickHouse(handle) => {
                        clickhouse::get_table_design(&handle, &db, &name).await
                    }
                    DriverBackend::Redis(_) | DriverBackend::Mongo(_) => unreachable!(),
                }
            });
        }
        while let Some(res) = set.join_next().await {
            let draft = res.map_err(|e| AppError::Driver(format!("Schema load task failed: {e}")))??;
            tables.push(draft);
        }
    }

    let mut views = Vec::new();
    if include_views {
        for chunk in objs.views.chunks(4) {
            let mut set = tokio::task::JoinSet::new();
            for v in chunk {
                let backend = conn.backend.clone();
                let db = endpoint.database.clone();
                let sch = endpoint.schema.clone();
                let name = v.name.clone();
                set.spawn(async move {
                    let ddl_res = match backend {
                        DriverBackend::Mysql(pool) => mysql::get_table_ddl(&pool, &db, &name).await,
                        DriverBackend::Postgres(handle) => {
                            postgres::get_table_ddl(&handle, &db, sch.as_deref(), &name).await
                        }
                        DriverBackend::Sqlite(handle) => {
                            sqlite::get_table_ddl(&handle, &db, &name).await
                        }
                        DriverBackend::Mssql(handle) => {
                            mssql::get_table_ddl(&handle, &db, sch.as_deref(), &name).await
                        }
                        DriverBackend::ClickHouse(handle) => {
                            clickhouse::get_table_ddl(&handle, &db, &name).await
                        }
                        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => unreachable!(),
                    };
                    ddl_res.map(|d| (name, d))
                });
            }
            while let Some(res) = set.join_next().await {
                let pair =
                    res.map_err(|e| AppError::Driver(format!("View load task failed: {e}")))??;
                views.push(pair);
            }
        }
    }

    Ok((tables, views))
}

pub async fn compare_endpoints(
    source_conn: &ActiveConnection,
    source: &SchemaEndpoint,
    target_conn: &ActiveConnection,
    target: &SchemaEndpoint,
    options: &SchemaDiffOptions,
) -> Result<SchemaDiffResult, AppError> {
    check_engine_compatibility(source_conn.db_type, target_conn.db_type)?;
    let started = Instant::now();

    let (src_res, tgt_res) = tokio::join!(
        load_endpoint_schema(source_conn, source, options.include_views),
        load_endpoint_schema(target_conn, target, options.include_views)
    );
    let (src_tables, src_views) = src_res?;
    let (tgt_tables, tgt_views) = tgt_res?;

    let target_engine = target_conn.db_type;
    let (mut items, identical_tables) = diff_table_designs(
        target_engine,
        &target.database,
        target.schema.as_deref(),
        &src_tables,
        &tgt_tables,
        options,
    )?;

    let (view_items, identical_views) = diff_views(
        target_engine,
        &target.database,
        target.schema.as_deref(),
        &src_views,
        &tgt_views,
        options,
    )?;
    items.extend(view_items);

    Ok(SchemaDiffResult {
        source_engine: source_conn.db_type.as_str().to_string(),
        target_engine: target_conn.db_type.as_str().to_string(),
        items,
        identical_tables,
        identical_views,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn apply_migration_statements(
    target_conn: &ActiveConnection,
    target: &SchemaEndpoint,
    statements: &[String],
    confirm_destructive: bool,
) -> Result<SchemaDiffApplyResult, AppError> {
    if target_conn.read_only {
        return Err(AppError::InvalidInput(
            "Target connection is read-only; schema migration blocked".into(),
        ));
    }
    let clean: Vec<String> = statements
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if clean.is_empty() {
        return Err(AppError::InvalidInput(
            "No migration statements selected".into(),
        ));
    }

    let total_bytes: usize = clean.iter().map(|s| s.len()).sum();
    if total_bytes > 2_000_000 {
        return Err(AppError::InvalidInput(
            "Migration SQL payload exceeds maximum allowed size (2 MB)".into(),
        ));
    }

    let lex_opts = crate::driver::sql_split::SqlLexOptions::for_db_type(target_conn.db_type);
    let mut split_stmts = Vec::with_capacity(clean.len());
    for entry in &clean {
        split_stmts.extend(crate::driver::sql_split::split_sql_statements_with_lex(
            entry, lex_opts,
        ));
    }
    let warnings = crate::driver::sql_split::analyze_destructive_statements_with_opts(
        &split_stmts,
        lex_opts,
    );
    if !warnings.is_empty() && !confirm_destructive {
        return Err(AppError::InvalidInput(format!(
            "DESTRUCTIVE_SCHEMA_DIFF:{}",
            warnings.len()
        )));
    }

    let started = Instant::now();
    match &target_conn.backend {
        DriverBackend::Mysql(pool) => {
            mysql::execute_statements(pool, false, Some(&target.database), &clean, None, |_| {})
                .await?;
        }
        DriverBackend::Postgres(handle) => {
            postgres::execute_statements(
                handle,
                false,
                Some(&target.database),
                target.schema.as_deref(),
                &clean,
                None,
                |_| {},
            )
            .await?;
        }
        DriverBackend::Sqlite(handle) => {
            sqlite::execute_statements(handle, false, &clean, None).await?;
        }
        DriverBackend::Mssql(handle) => {
            mssql::execute_statements(handle, false, Some(&target.database), &clean, None, |_| {})
                .await?;
        }
        DriverBackend::ClickHouse(handle) => {
            clickhouse::execute_statements(
                handle,
                false,
                Some(&target.database),
                &clean,
                None,
                "schema-diff",
            )
            .await?;
        }
        DriverBackend::Redis(_) | DriverBackend::Mongo(_) => {
            return Err(AppError::InvalidInput(
                "Schema diff is only supported for SQL engines".into(),
            ));
        }
    }

    Ok(SchemaDiffApplyResult {
        executed_statements: clean.len(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, nullable: bool, pk: bool, comment: &str) -> ColumnDesign {
        ColumnDesign {
            original_name: Some(name.into()),
            name: name.into(),
            column_type: ty.into(),
            nullable,
            primary_key: pk,
            auto_increment: false,
            default_value: None,
            comment: comment.into(),
        }
    }

    fn tbl(name: &str, cols: Vec<ColumnDesign>, comment: &str) -> TableDesignDraft {
        TableDesignDraft {
            name: name.into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: comment.into(),
            columns: cols,
            indexes: vec![],
            foreign_keys: vec![],
        }
    }

    #[test]
    fn rejects_incompatible_engines_and_redis() {
        assert!(check_engine_compatibility(DbType::Mysql, DbType::Mariadb).is_ok());
        assert!(check_engine_compatibility(DbType::Postgres, DbType::Postgres).is_ok());
        assert!(check_engine_compatibility(DbType::Sqlite, DbType::Sqlite).is_ok());
        assert!(check_engine_compatibility(DbType::Mysql, DbType::Postgres).is_err());
        assert!(check_engine_compatibility(DbType::Redis, DbType::Redis).is_err());
    }

    #[test]
    fn diffs_mysql_tables_with_options() {
        let src = vec![
            tbl(
                "users",
                vec![
                    col("id", "bigint", false, true, "pk"),
                    col("email", "varchar(255)", false, false, "mail"),
                    col("bio", "text", true, false, ""),
                ],
                "new comment",
            ),
            tbl("audit", vec![col("id", "bigint", false, true, "")], ""),
        ];
        let tgt = vec![
            tbl(
                "users",
                vec![
                    col("id", "bigint", false, true, "old pk"),
                    col("email", "varchar(128)", false, false, "old mail"),
                    col("legacy", "int", true, false, ""),
                ],
                "old comment",
            ),
            tbl("obsolete", vec![col("id", "int", false, true, "")], ""),
        ];

        let opts = SchemaDiffOptions::default();
        let (items, identical) =
            diff_table_designs(DbType::Mysql, "app", None, &src, &tgt, &opts).unwrap();
        assert_eq!(identical, 0);
        assert_eq!(items.len(), 3);

        let create = items.iter().find(|i| i.action == DiffAction::Create).unwrap();
        assert_eq!(create.name, "audit");
        assert!(create.statements[0].contains("CREATE TABLE `app`.`audit`"));

        let drop = items.iter().find(|i| i.action == DiffAction::Drop).unwrap();
        assert_eq!(drop.name, "obsolete");
        assert!(drop.destructive);

        let alter = items.iter().find(|i| i.action == DiffAction::Alter).unwrap();
        assert_eq!(alter.name, "users");
        assert!(alter.destructive); // DROP COLUMN legacy
        let sql = alter.statements.join("\n");
        assert!(sql.contains("ADD COLUMN `bio` text NULL"));
        assert!(sql.contains("MODIFY COLUMN `email` varchar(255) NOT NULL"));
        assert!(sql.contains("DROP COLUMN `legacy`"));

        // include_drops = false removes DROP TABLE
        let no_drops = SchemaDiffOptions {
            include_drops: false,
            ..Default::default()
        };
        let (items_nd, _) =
            diff_table_designs(DbType::Mysql, "app", None, &src, &tgt, &no_drops).unwrap();
        assert!(items_nd.iter().all(|i| i.action != DiffAction::Drop));

        // ignore_comments suppresses comment-only diffs
        let cmt_src = vec![tbl("t", vec![col("id", "int", false, true, "a")], "c1")];
        let cmt_tgt = vec![tbl("t", vec![col("id", "int", false, true, "b")], "c2")];
        let ignore_cmt = SchemaDiffOptions {
            ignore_comments: true,
            ..Default::default()
        };
        let (items_ic, identical_ic) =
            diff_table_designs(DbType::Mysql, "app", None, &cmt_src, &cmt_tgt, &ignore_cmt).unwrap();
        assert!(items_ic.is_empty());
        assert_eq!(identical_ic, 1);
    }

    #[test]
    fn diffs_postgres_and_sqlite_tables_and_views() {
        let pg_src = vec![TableDesignDraft {
            name: "orders".into(),
            engine: String::new(),
            charset: String::new(),
            collation: String::new(),
            comment: String::new(),
            columns: vec![
                col("id", "bigint", false, true, ""),
                col("user_id", "bigint", false, false, ""),
            ],
            indexes: vec![IndexDesign {
                original_name: None,
                name: "idx_orders_user".into(),
                columns: vec!["user_id".into()],
                unique: false,
                index_type: "BTREE".into(),
            }],
            foreign_keys: vec![ForeignKeyDesign {
                original_name: None,
                name: "fk_orders_user".into(),
                columns: vec!["user_id".into()],
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                on_update: "NO ACTION".into(),
            }],
        }];
        let pg_tgt = vec![tbl("orders", vec![col("id", "bigint", false, true, "")], "")];
        let (pg_items, _) = diff_table_designs(
            DbType::Postgres,
            "postgres",
            Some("public"),
            &pg_src,
            &pg_tgt,
            &SchemaDiffOptions::default(),
        )
        .unwrap();
        assert_eq!(pg_items.len(), 1);
        let pg_sql = pg_items[0].statements.join("\n");
        assert!(pg_sql.contains(r#"ALTER TABLE "public"."orders" ADD COLUMN "user_id" bigint NOT NULL;"#));
        assert!(pg_sql.contains(r#"CREATE INDEX "idx_orders_user" ON "public"."orders" ("user_id");"#));
        assert!(pg_sql.contains(r#"ADD CONSTRAINT "fk_orders_user" FOREIGN KEY ("user_id") REFERENCES "public"."users" ("id") ON DELETE CASCADE ON UPDATE NO ACTION;"#));

        // SQLite diff
        let sq_src = vec![tbl(
            "notes",
            vec![
                col("id", "INTEGER", false, true, ""),
                col("title", "TEXT", false, false, ""),
            ],
            "",
        )];
        let sq_tgt = vec![tbl("notes", vec![col("id", "INTEGER", false, true, "")], "")];
        let (sq_items, _) = diff_table_designs(
            DbType::Sqlite,
            "main",
            None,
            &sq_src,
            &sq_tgt,
            &SchemaDiffOptions::default(),
        )
        .unwrap();
        assert_eq!(sq_items.len(), 1);
        assert!(sq_items[0].statements.join("\n").contains("title"));

        // View diff
        let v_src = vec![("active_users".into(), "CREATE VIEW \"src\".\"active_users\" AS SELECT id FROM users;".into())];
        let v_tgt = vec![("active_users".into(), "CREATE VIEW \"dst\".\"active_users\" AS SELECT id, email FROM users;".into())];
        let (v_items, v_same) = diff_views(
            DbType::Postgres,
            "postgres",
            Some("dst"),
            &v_src,
            &v_tgt,
            &SchemaDiffOptions::default(),
        )
        .unwrap();
        assert_eq!(v_same, 0);
        assert_eq!(v_items.len(), 1);
        assert!(v_items[0].statements[0].contains(r#"CREATE OR REPLACE VIEW "dst"."active_users" AS"#));
    }

    #[tokio::test]
    #[ignore]
    async fn live_pg_schema_diff_e2e() {
        use crate::driver::ConnectionOptions;

        let host = std::env::var("DBCAT_PG_HOST").expect("DBCAT_PG_HOST not set");
        let port: u16 = std::env::var("DBCAT_PG_PORT")
            .unwrap_or_else(|_| "5432".into())
            .parse()
            .expect("invalid DBCAT_PG_PORT");
        let user = std::env::var("DBCAT_PG_USER").unwrap_or_else(|_| "postgres".into());
        let pass = std::env::var("DBCAT_PG_PASS").ok();
        let db = std::env::var("DBCAT_PG_DB").unwrap_or_else(|_| "postgres".into());

        let cfg = crate::driver::ConnectionConfig {
            id: "pg-diff-e2e".into(),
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
            config: std::sync::Arc::new(cfg),
            local_port: None,
            tunnel: None,
        };
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let src_schema = format!("_dbcat_diff_src_{suffix}");
        let dst_schema = format!("_dbcat_diff_dst_{suffix}");
        let src_ep = SchemaEndpoint {
            connection_id: "pg-diff-e2e".into(),
            database: db.clone(),
            schema: Some(src_schema.clone()),
        };
        let dst_ep = SchemaEndpoint {
            connection_id: "pg-diff-e2e".into(),
            database: db.clone(),
            schema: Some(dst_schema.clone()),
        };

        let test_res = async {
            let setup_stmts = vec![
                format!(r#"CREATE SCHEMA "{src_schema}";"#),
                format!(r#"CREATE SCHEMA "{dst_schema}";"#),
                format!(
                    r#"CREATE TABLE "{src_schema}"."users" ("id" bigint PRIMARY KEY, "email" varchar(255) NOT NULL, "bio" text);"#
                ),
                format!(
                    r#"CREATE TABLE "{src_schema}"."orders" ("id" bigint PRIMARY KEY, "user_id" bigint NOT NULL, CONSTRAINT "fk_orders_user" FOREIGN KEY ("user_id") REFERENCES "{src_schema}"."users" ("id") ON DELETE CASCADE);"#
                ),
                format!(
                    r#"CREATE TABLE "{dst_schema}"."users" ("id" bigint PRIMARY KEY, "email" varchar(128) NOT NULL, "legacy" integer);"#
                ),
                format!(
                    r#"CREATE TABLE "{dst_schema}"."obsolete" ("id" integer PRIMARY KEY);"#
                ),
            ];
            postgres::execute_statements(&handle, false, Some(&db), None, &setup_stmts, None, |_| {})
                .await
                .unwrap();

            let diff = compare_endpoints(
                &active,
                &src_ep,
                &active,
                &dst_ep,
                &SchemaDiffOptions {
                    include_drops: true,
                    include_views: false,
                    ignore_comments: false,
                    ignore_table_options: false,
                },
            )
            .await
            .unwrap();
            assert_eq!(diff.items.len(), 3, "expected users(alter), orders(create), obsolete(drop)");

            let mut all_stmts = Vec::new();
            for item in &diff.items {
                all_stmts.extend(item.statements.clone());
            }
            // Destructive guard must reject without confirm_destructive
            assert!(apply_migration_statements(&active, &dst_ep, &all_stmts, false)
                .await
                .is_err());

            apply_migration_statements(&active, &dst_ep, &all_stmts, true)
                .await
                .unwrap();

            let after = compare_endpoints(
                &active,
                &src_ep,
                &active,
                &dst_ep,
                &SchemaDiffOptions {
                    include_drops: true,
                    include_views: false,
                    ignore_comments: false,
                    ignore_table_options: false,
                },
            )
            .await
            .unwrap();
            assert!(
                after.items.is_empty(),
                "expected zero diff after migration, got: {:?}",
                after.items
            );
            assert_eq!(after.identical_tables, 2);
        }
        .await;

        let cleanup = vec![
            format!(r#"DROP SCHEMA IF EXISTS "{src_schema}" CASCADE;"#),
            format!(r#"DROP SCHEMA IF EXISTS "{dst_schema}" CASCADE;"#),
        ];
        let _ = postgres::execute_statements(&handle, false, Some(&db), None, &cleanup, None, |_| {})
            .await;
        handle.disconnect_all().await;
        test_res
    }

    #[test]
    fn diffs_mssql_and_clickhouse_tables_and_views() {
        let opts = SchemaDiffOptions::default();
        assert!(check_engine_compatibility(DbType::Mssql, DbType::Mssql).is_ok());
        assert!(check_engine_compatibility(DbType::Clickhouse, DbType::Clickhouse).is_ok());
        assert!(check_engine_compatibility(DbType::Mssql, DbType::Clickhouse).is_err());

        let src_tbl = tbl(
            "metrics",
            vec![
                col("id", "INT", false, true, ""),
                col("val", "DECIMAL(18,4)", true, false, ""),
            ],
            "",
        );
        let tgt_tbl = tbl("metrics", vec![col("id", "INT", false, true, "")], "");
        let (items, _) =
            diff_table_designs(DbType::Mssql, "app", Some("dbo"), std::slice::from_ref(&src_tbl), std::slice::from_ref(&tgt_tbl), &opts)
                .unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].statements.iter().any(|s| s.contains("ALTER TABLE [dbo].[metrics] ADD [val]")));

        let (v_items, _) = diff_views(
            DbType::Mssql,
            "app",
            Some("dbo"),
            &[("v_metrics".into(), "CREATE VIEW [dbo].[v_metrics] AS SELECT 2 AS x".into())],
            &[("v_metrics".into(), "CREATE VIEW [dbo].[v_metrics] AS SELECT 1 AS x".into())],
            &opts,
        )
        .unwrap();
        assert!(v_items[0].statements[0].starts_with("CREATE OR ALTER VIEW [dbo].[v_metrics]"));

        let (ch_items, _) = diff_table_designs(
            DbType::Clickhouse,
            "analytics",
            None,
            &[tbl("events", vec![col("id", "UInt64", false, true, ""), col("tag", "String", true, false, "")], "")],
            &[tbl("events", vec![col("id", "UInt64", false, true, "")], "")],
            &opts,
        )
        .unwrap();
        assert_eq!(ch_items.len(), 1);
        assert!(ch_items[0].statements.iter().any(|s| s.contains("ADD COLUMN `tag` Nullable(String)")));
    }
}
