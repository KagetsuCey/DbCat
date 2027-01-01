use std::collections::{HashMap, HashSet};

use crate::driver::mutate::escape_sql_string;
use crate::driver::sql_split::quote_mysql_ident;
use crate::driver::{ColumnDesign, ForeignKeyDesign, IndexDesign, TableDesignDraft};
use crate::error::AppError;

const ALLOWED_FK_RULES: &[&str] = &[
    "RESTRICT",
    "CASCADE",
    "SET NULL",
    "NO ACTION",
    "SET DEFAULT",
];

fn validate_simple_ident(val: &str, label: &str) -> Result<(), AppError> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AppError::InvalidInput(format!(
            "Invalid {label}: only ASCII letters, digits, and underscores are allowed"
        )));
    }
    Ok(())
}

pub(crate) fn validate_column_type(ty: &str) -> Result<(), AppError> {
    let trimmed = ty.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "Column data type cannot be empty".into(),
        ));
    }
    if trimmed.len() > 256 {
        return Err(AppError::InvalidInput(format!(
            "Invalid column type '{trimmed}': exceeds 256 characters"
        )));
    }
    if trimmed.contains(';')
        || trimmed.contains("--")
        || trimmed.contains("/*")
        || trimmed.contains("*/")
        || trimmed.contains('#')
        || trimmed.contains('`')
        || trimmed.contains('\0')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
    {
        return Err(AppError::InvalidInput(format!(
            "Invalid column type '{trimmed}': contains disallowed characters"
        )));
    }

    let mut paren_depth: i32 = 0;
    let mut in_single = false;
    let mut escaped = false;
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                if chars.get(i + 1).copied() == Some('\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if !ch.is_ascii_alphanumeric()
            && !matches!(ch, '_' | ' ' | '\t' | '(' | ')' | '[' | ']' | ',' | '.' | '\'' | '"')
        {
            return Err(AppError::InvalidInput(format!(
                "Invalid column type '{trimmed}': contains disallowed character '{ch}'"
            )));
        }
        match ch {
            '\'' => in_single = true,
            '(' => paren_depth += 1,
            ')' => {
                paren_depth -= 1;
                if paren_depth < 0 {
                    return Err(AppError::InvalidInput(format!(
                        "Invalid column type '{trimmed}': unbalanced parentheses"
                    )));
                }
            }
            _ => {}
        }
        i += 1;
    }
    if in_single || paren_depth != 0 {
        return Err(AppError::InvalidInput(format!(
            "Invalid column type '{trimmed}': unclosed quote or parenthesis"
        )));
    }
    // Reject SQL statement-level keywords outside quotes/parens.
    let upper_no_quotes = {
        let mut out = String::new();
        let mut q = false;
        let mut pdepth = 0i32;
        for ch in trimmed.chars() {
            if ch == '\'' {
                q = !q;
                continue;
            }
            if q {
                continue;
            }
            if ch == '(' {
                pdepth += 1;
                continue;
            }
            if ch == ')' {
                pdepth = (pdepth - 1).max(0);
                continue;
            }
            if pdepth == 0 {
                out.push(ch.to_ascii_uppercase());
            } else {
                out.push(' ');
            }
        }
        out
    };
    for tok in upper_no_quotes.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if matches!(
            tok,
            "DROP"
                | "DELETE"
                | "INSERT"
                | "UPDATE"
                | "ALTER"
                | "CREATE"
                | "TRUNCATE"
                | "GRANT"
                | "REVOKE"
                | "UNION"
                | "SELECT"
                | "EXEC"
                | "EXECUTE"
        ) {
            return Err(AppError::InvalidInput(format!(
                "Invalid column type '{trimmed}': contains disallowed keyword '{tok}'"
            )));
        }
    }
    Ok(())
}

fn validate_design(draft: &TableDesignDraft) -> Result<(), AppError> {
    quote_mysql_ident(draft.name.trim())?;
    validate_simple_ident(&draft.engine, "engine")?;
    validate_simple_ident(&draft.charset, "charset")?;
    validate_simple_ident(&draft.collation, "collation")?;
    if draft.columns.is_empty() {
        return Err(AppError::InvalidInput(
            "Table must have at least one column".into(),
        ));
    }
    let mut seen = HashSet::new();
    for col in &draft.columns {
        let name = col.name.trim();
        quote_mysql_ident(name)?;
        validate_column_type(&col.column_type)?;
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate column name: '{name}'"
            )));
        }
    }
    Ok(())
}

fn is_safe_timestamp_default(upper: &str) -> bool {
    if upper == "CURRENT_TIMESTAMP" || upper == "CURRENT_TIMESTAMP()" {
        return true;
    }
    if let Some(rest) = upper
        .strip_prefix("CURRENT_TIMESTAMP(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return matches!(rest, "0" | "1" | "2" | "3" | "4" | "5" | "6");
    }
    false
}

fn format_default_value(raw: &str) -> String {
    let trimmed = raw.trim();
    let upper = trimmed.to_ascii_uppercase();
    if matches!(upper.as_str(), "NULL" | "TRUE" | "FALSE") || is_safe_timestamp_default(&upper) {
        return trimmed.to_string();
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if let Ok(n) = trimmed.parse::<f64>() {
            if n.is_finite() {
                return trimmed.to_string();
            }
        }
    }
    format!("'{}'", escape_sql_string(trimmed))
}

fn format_column_def(col: &ColumnDesign) -> Result<String, AppError> {
    let mut parts = Vec::new();
    parts.push(quote_mysql_ident(col.name.trim())?);
    parts.push(col.column_type.trim().to_string());
    if col.nullable && !col.primary_key {
        parts.push("NULL".into());
    } else {
        parts.push("NOT NULL".into());
    }
    if let Some(def) = col.default_value.as_deref().filter(|s| !s.trim().is_empty()) {
        if !col.auto_increment {
            parts.push(format!("DEFAULT {}", format_default_value(def)));
        }
    }
    if col.auto_increment {
        parts.push("AUTO_INCREMENT".into());
    }
    if !col.comment.trim().is_empty() {
        parts.push(format!("COMMENT '{}'", escape_sql_string(col.comment.trim())));
    }
    Ok(parts.join(" "))
}

fn format_index_def(idx: &IndexDesign) -> Result<String, AppError> {
    let name = quote_mysql_ident(idx.name.trim())?;
    if idx.columns.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "Index '{}' must include at least one column",
            idx.name
        )));
    }
    let cols: Vec<String> = idx
        .columns
        .iter()
        .map(|c| quote_mysql_ident(c.trim()))
        .collect::<Result<_, _>>()?;
    let idx_type = idx.index_type.trim().to_ascii_uppercase();
    let keyword = if idx.unique {
        "UNIQUE KEY"
    } else if idx_type == "FULLTEXT" {
        "FULLTEXT KEY"
    } else if idx_type == "SPATIAL" {
        "SPATIAL KEY"
    } else {
        "KEY"
    };
    Ok(format!("{keyword} {name} ({})", cols.join(", ")))
}

fn sanitize_fk_rule(rule: &str) -> &'static str {
    let upper = rule.trim().to_ascii_uppercase();
    for allowed in ALLOWED_FK_RULES {
        if *allowed == upper {
            return allowed;
        }
    }
    "RESTRICT"
}

fn format_fk_def(fk: &ForeignKeyDesign) -> Result<String, AppError> {
    let name = quote_mysql_ident(fk.name.trim())?;
    if fk.columns.is_empty() || fk.ref_columns.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "Foreign key '{}' must specify local and referenced columns",
            fk.name
        )));
    }
    let cols: Vec<String> = fk
        .columns
        .iter()
        .map(|c| quote_mysql_ident(c.trim()))
        .collect::<Result<_, _>>()?;
    let ref_tbl = quote_mysql_ident(fk.ref_table.trim())?;
    let ref_cols: Vec<String> = fk
        .ref_columns
        .iter()
        .map(|c| quote_mysql_ident(c.trim()))
        .collect::<Result<_, _>>()?;
    let on_delete = sanitize_fk_rule(&fk.on_delete);
    let on_update = sanitize_fk_rule(&fk.on_update);
    Ok(format!(
        "CONSTRAINT {name} FOREIGN KEY ({}) REFERENCES {ref_tbl} ({}) ON DELETE {on_delete} ON UPDATE {on_update}",
        cols.join(", "),
        ref_cols.join(", ")
    ))
}

fn pk_columns(draft: &TableDesignDraft) -> Vec<String> {
    draft
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.trim().to_string())
        .collect()
}

pub fn generate_create_table_sql(
    database: &str,
    draft: &TableDesignDraft,
) -> Result<String, AppError> {
    validate_design(draft)?;
    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database)?,
        quote_mysql_ident(draft.name.trim())?
    );

    let mut lines = Vec::new();
    for col in &draft.columns {
        lines.push(format!("  {}", format_column_def(col)?));
    }

    let pks = pk_columns(draft);
    if !pks.is_empty() {
        let quoted_pks: Vec<String> = pks
            .iter()
            .map(|c| quote_mysql_ident(c))
            .collect::<Result<_, _>>()?;
        lines.push(format!("  PRIMARY KEY ({})", quoted_pks.join(", ")));
    }

    for idx in &draft.indexes {
        lines.push(format!("  {}", format_index_def(idx)?));
    }

    for fk in &draft.foreign_keys {
        lines.push(format!("  {}", format_fk_def(fk)?));
    }

    let mut options = Vec::new();
    if !draft.engine.trim().is_empty() {
        options.push(format!("ENGINE={}", draft.engine.trim()));
    }
    if !draft.charset.trim().is_empty() {
        options.push(format!("DEFAULT CHARSET={}", draft.charset.trim()));
    }
    if !draft.collation.trim().is_empty() {
        options.push(format!("COLLATE={}", draft.collation.trim()));
    }
    if !draft.comment.trim().is_empty() {
        options.push(format!(
            "COMMENT='{}'",
            escape_sql_string(draft.comment.trim())
        ));
    }

    let opts_str = if options.is_empty() {
        String::new()
    } else {
        format!(" {}", options.join(" "))
    };

    Ok(format!(
        "CREATE TABLE {qualified} (\n{}\n){opts_str};",
        lines.join(",\n")
    ))
}

fn col_changed(orig: &ColumnDesign, next: &ColumnDesign) -> bool {
    orig.name.trim() != next.name.trim()
        || !orig
            .column_type
            .trim()
            .eq_ignore_ascii_case(next.column_type.trim())
        || (orig.nullable && !orig.primary_key) != (next.nullable && !next.primary_key)
        || orig.auto_increment != next.auto_increment
        || orig.default_value.as_deref().map(str::trim)
            != next.default_value.as_deref().map(str::trim)
        || orig.comment.trim() != next.comment.trim()
}

fn idx_changed(orig: &IndexDesign, next: &IndexDesign) -> bool {
    orig.name.trim() != next.name.trim()
        || orig.columns != next.columns
        || orig.unique != next.unique
        || !orig
            .index_type
            .trim()
            .eq_ignore_ascii_case(next.index_type.trim())
}

fn fk_changed(orig: &ForeignKeyDesign, next: &ForeignKeyDesign) -> bool {
    orig.name.trim() != next.name.trim()
        || orig.columns != next.columns
        || orig.ref_table.trim() != next.ref_table.trim()
        || orig.ref_columns != next.ref_columns
        || sanitize_fk_rule(&orig.on_delete) != sanitize_fk_rule(&next.on_delete)
        || sanitize_fk_rule(&orig.on_update) != sanitize_fk_rule(&next.on_update)
}

pub fn generate_alter_table_sql(
    database: &str,
    original: &TableDesignDraft,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    validate_design(draft)?;
    let qdb = quote_mysql_ident(database)?;
    let orig_name = original.name.trim();
    let new_name = draft.name.trim();
    let mut active_table = format!("{qdb}.{}", quote_mysql_ident(orig_name)?);
    let mut statements = Vec::new();

    if orig_name != new_name {
        let target = format!("{qdb}.{}", quote_mysql_ident(new_name)?);
        statements.push(format!("RENAME TABLE {active_table} TO {target};"));
        active_table = target;
    }

    let mut drop_ops: Vec<String> = Vec::new();
    let mut col_ops: Vec<String> = Vec::new();
    let mut add_ops: Vec<String> = Vec::new();

    // Foreign keys diff: drop removed/changed first
    let orig_fks: HashMap<String, &ForeignKeyDesign> = original
        .foreign_keys
        .iter()
        .map(|fk| (fk.name.trim().to_string(), fk))
        .collect();
    let mut matched_fks = HashSet::new();
    for fk in &draft.foreign_keys {
        if let Some(orig_key) = fk.original_name.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(orig) = orig_fks.get(orig_key) {
                matched_fks.insert(orig_key.to_string());
                if fk_changed(orig, fk) {
                    drop_ops.push(format!("DROP FOREIGN KEY {}", quote_mysql_ident(orig_key)?));
                    add_ops.push(format!("ADD {}", format_fk_def(fk)?));
                }
                continue;
            }
        }
        add_ops.push(format!("ADD {}", format_fk_def(fk)?));
    }
    for orig in &original.foreign_keys {
        if !matched_fks.contains(orig.name.trim()) {
            drop_ops.push(format!(
                "DROP FOREIGN KEY {}",
                quote_mysql_ident(orig.name.trim())?
            ));
        }
    }

    // Secondary indexes diff
    let orig_idxs: HashMap<String, &IndexDesign> = original
        .indexes
        .iter()
        .map(|i| (i.name.trim().to_string(), i))
        .collect();
    let mut matched_idxs = HashSet::new();
    for idx in &draft.indexes {
        if let Some(orig_key) = idx.original_name.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(orig) = orig_idxs.get(orig_key) {
                matched_idxs.insert(orig_key.to_string());
                if idx_changed(orig, idx) {
                    drop_ops.push(format!("DROP INDEX {}", quote_mysql_ident(orig_key)?));
                    add_ops.push(format!("ADD {}", format_index_def(idx)?));
                }
                continue;
            }
        }
        add_ops.push(format!("ADD {}", format_index_def(idx)?));
    }
    for orig in &original.indexes {
        if !matched_idxs.contains(orig.name.trim()) {
            drop_ops.push(format!(
                "DROP INDEX {}",
                quote_mysql_ident(orig.name.trim())?
            ));
        }
    }

    // Primary key diff
    let orig_pk = pk_columns(original);
    let next_pk = pk_columns(draft);
    if orig_pk != next_pk {
        if !orig_pk.is_empty() {
            drop_ops.push("DROP PRIMARY KEY".into());
        }
        if !next_pk.is_empty() {
            let quoted: Vec<String> = next_pk
                .iter()
                .map(|c| quote_mysql_ident(c))
                .collect::<Result<_, _>>()?;
            add_ops.push(format!("ADD PRIMARY KEY ({})", quoted.join(", ")));
        }
    }

    // Columns diff
    let orig_cols: HashMap<String, &ColumnDesign> = original
        .columns
        .iter()
        .map(|c| (c.name.trim().to_string(), c))
        .collect();
    let mut matched_cols = HashSet::new();
    for col in &draft.columns {
        if let Some(orig_key) = col.original_name.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(orig) = orig_cols.get(orig_key) {
                matched_cols.insert(orig_key.to_string());
                if orig_key != col.name.trim() {
                    col_ops.push(format!(
                        "CHANGE COLUMN {} {}",
                        quote_mysql_ident(orig_key)?,
                        format_column_def(col)?
                    ));
                } else if col_changed(orig, col) {
                    col_ops.push(format!("MODIFY COLUMN {}", format_column_def(col)?));
                }
                continue;
            }
        }
        col_ops.push(format!("ADD COLUMN {}", format_column_def(col)?));
    }
    for orig in &original.columns {
        if !matched_cols.contains(orig.name.trim()) {
            col_ops.push(format!(
                "DROP COLUMN {}",
                quote_mysql_ident(orig.name.trim())?
            ));
        }
    }

    let mut table_opts = Vec::new();
    if !original
        .engine
        .trim()
        .eq_ignore_ascii_case(draft.engine.trim())
        && !draft.engine.trim().is_empty()
    {
        table_opts.push(format!("ENGINE={}", draft.engine.trim()));
    }
    if original.comment.trim() != draft.comment.trim() {
        table_opts.push(format!(
            "COMMENT='{}'",
            escape_sql_string(draft.comment.trim())
        ));
    }

    // Drop FKs first in their own statement so column/index alters succeed on InnoDB.
    let fk_drops: Vec<String> = drop_ops
        .iter()
        .filter(|op| op.starts_with("DROP FOREIGN KEY"))
        .cloned()
        .collect();
    let other_drops: Vec<String> = drop_ops
        .into_iter()
        .filter(|op| !op.starts_with("DROP FOREIGN KEY"))
        .collect();

    if !fk_drops.is_empty() {
        statements.push(format!("ALTER TABLE {active_table}\n  {};", fk_drops.join(",\n  ")));
    }

    let mut body_ops = Vec::new();
    body_ops.extend(other_drops);
    body_ops.extend(col_ops);
    body_ops.extend(add_ops);
    body_ops.extend(table_opts);

    if !body_ops.is_empty() {
        statements.push(format!("ALTER TABLE {active_table}\n  {};", body_ops.join(",\n  ")));
    }

    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, nullable: bool, pk: bool, ai: bool) -> ColumnDesign {
        ColumnDesign {
            original_name: Some(name.into()),
            name: name.into(),
            column_type: ty.into(),
            nullable,
            primary_key: pk,
            auto_increment: ai,
            default_value: None,
            comment: String::new(),
        }
    }

    fn base_draft() -> TableDesignDraft {
        TableDesignDraft {
            name: "users".into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: "App users".into(),
            columns: vec![
                col("id", "BIGINT", false, true, true),
                col("email", "VARCHAR(128)", false, false, false),
            ],
            indexes: vec![IndexDesign {
                original_name: Some("idx_email".into()),
                name: "idx_email".into(),
                columns: vec!["email".into()],
                unique: true,
                index_type: "BTREE".into(),
            }],
            foreign_keys: vec![],
        }
    }

    #[test]
    fn generates_create_table_sql() {
        let draft = base_draft();
        let sql = generate_create_table_sql("shop", &draft).unwrap();
        assert!(sql.contains("CREATE TABLE `shop`.`users`"));
        assert!(sql.contains("`id` BIGINT NOT NULL AUTO_INCREMENT"));
        assert!(sql.contains("PRIMARY KEY (`id`)"));
        assert!(sql.contains("UNIQUE KEY `idx_email` (`email`)"));
        assert!(sql.contains("COMMENT='App users'"));
    }

    #[test]
    fn generates_alter_table_diff_sql() {
        let orig = base_draft();
        let mut next = base_draft();
        next.name = "members".into();
        next.columns[1].name = "mail".into();
        next.columns[1].column_type = "VARCHAR(255)".into();
        next.columns.push(ColumnDesign {
            original_name: None,
            name: "created_at".into(),
            column_type: "DATETIME".into(),
            nullable: false,
            primary_key: false,
            auto_increment: false,
            default_value: Some("CURRENT_TIMESTAMP".into()),
            comment: String::new(),
        });
        next.indexes.clear();

        let stmts = generate_alter_table_sql("shop", &orig, &next).unwrap();
        assert!(stmts[0].contains("RENAME TABLE `shop`.`users` TO `shop`.`members`"));
        let alter = &stmts[1];
        assert!(alter.contains("DROP INDEX `idx_email`"));
        assert!(alter.contains("CHANGE COLUMN `email` `mail` VARCHAR(255) NOT NULL"));
        assert!(alter.contains("ADD COLUMN `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP"));
    }

    #[test]
    fn blocks_ddl_injection_and_quotes_unsafe_defaults() {
        let mut bad_type = base_draft();
        bad_type.columns[1].column_type = "VARCHAR(64); DROP TABLE users; --".into();
        assert!(generate_create_table_sql("shop", &bad_type).is_err());

        let mut bad_engine = base_draft();
        bad_engine.engine = "InnoDB; DROP TABLE users".into();
        assert!(generate_create_table_sql("shop", &bad_engine).is_err());

        let mut bad_charset = base_draft();
        bad_charset.charset = "utf8mb4 -- comment".into();
        assert!(generate_create_table_sql("shop", &bad_charset).is_err());

        let mut bad_collation = base_draft();
        bad_collation.collation = "utf8mb4_unicode_ci; SELECT 1".into();
        assert!(generate_create_table_sql("shop", &bad_collation).is_err());

        let mut unbalanced = base_draft();
        unbalanced.columns[1].column_type = "ENUM('a','b'".into();
        assert!(generate_create_table_sql("shop", &unbalanced).is_err());

        let mut escaped_quote = base_draft();
        escaped_quote.columns[1].column_type = "ENUM('a\\\\'); DROP TABLE x".into();
        assert!(generate_create_table_sql("shop", &escaped_quote).is_err());

        let mut backtick_type = base_draft();
        backtick_type.columns[1].column_type = "VARCHAR(32) `x`".into();
        assert!(generate_create_table_sql("shop", &backtick_type).is_err());

        // Unsafe expressions and raw quoted defaults must always be safely quoted/escaped.
        assert_eq!(
            format_default_value("('x'); DROP TABLE y"),
            "'(\\'x\\'); DROP TABLE y'"
        );
        assert_eq!(
            format_default_value("'a' OR 1=1"),
            "'\\'a\\' OR 1=1'"
        );
        assert_eq!(format_default_value("CURRENT_TIMESTAMP(6)"), "CURRENT_TIMESTAMP(6)");
        assert_eq!(format_default_value("42.5"), "42.5");
        assert_eq!(format_default_value("NaN"), "'NaN'");
    }
}
