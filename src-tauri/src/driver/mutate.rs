use std::time::Instant;

use mysql_async::prelude::Queryable;
use mysql_async::{Params, Pool, TxOpts, Value};

use crate::driver::sql_split::quote_mysql_ident;
use crate::driver::{ColumnValueInput, MutationResult, TableMutation};
use crate::error::AppError;

pub fn escape_sql_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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
    out
}

fn format_preview_value(input: &ColumnValueInput) -> String {
    if input.is_null {
        return "NULL".into();
    }
    let raw = input.value.as_deref().unwrap_or("");
    format!("'{}'", escape_sql_string(raw))
}

fn to_mysql_value(input: &ColumnValueInput) -> Value {
    if input.is_null {
        Value::NULL
    } else {
        let raw = input.value.as_deref().unwrap_or("");
        Value::Bytes(raw.as_bytes().to_vec())
    }
}

fn build_where_clause_preview(pk: &[ColumnValueInput]) -> Result<String, AppError> {
    if pk.is_empty() {
        return Err(AppError::InvalidInput(
            "Primary key values are required for update/delete".into(),
        ));
    }
    let mut parts = Vec::with_capacity(pk.len());
    for item in pk {
        let col = quote_mysql_ident(&item.column)?;
        if item.is_null {
            parts.push(format!("{col} IS NULL"));
        } else {
            parts.push(format!("{col} = {}", format_preview_value(item)));
        }
    }
    Ok(parts.join(" AND "))
}

fn build_where_clause_param(pk: &[ColumnValueInput]) -> Result<(String, Vec<Value>), AppError> {
    if pk.is_empty() {
        return Err(AppError::InvalidInput(
            "Primary key values are required for update/delete".into(),
        ));
    }
    let mut parts = Vec::with_capacity(pk.len());
    let mut params = Vec::new();
    for item in pk {
        let col = quote_mysql_ident(&item.column)?;
        if item.is_null {
            parts.push(format!("{col} IS NULL"));
        } else {
            parts.push(format!("{col} = ?"));
            params.push(to_mysql_value(item));
        }
    }
    Ok((parts.join(" AND "), params))
}

/// Generates human-readable SQL statements for preview before committing edits.
pub fn preview_mutations_sql(
    database: &str,
    table: &str,
    mutations: &[TableMutation],
) -> Result<Vec<String>, AppError> {
    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database)?,
        quote_mysql_ident(table)?
    );
    let mut sqls = Vec::with_capacity(mutations.len());

    for mutation in mutations {
        match mutation {
            TableMutation::Insert { values } => {
                if values.is_empty() {
                    return Err(AppError::InvalidInput(
                        "Insert mutation must specify at least one column".into(),
                    ));
                }
                let cols: Result<Vec<String>, AppError> =
                    values.iter().map(|v| quote_mysql_ident(&v.column)).collect();
                let vals: Vec<String> = values.iter().map(format_preview_value).collect();
                sqls.push(format!(
                    "INSERT INTO {qualified} ({}) VALUES ({});",
                    cols?.join(", "),
                    vals.join(", ")
                ));
            }
            TableMutation::Update { pk, changes } => {
                if changes.is_empty() {
                    return Err(AppError::InvalidInput(
                        "Update mutation must specify at least one changed column".into(),
                    ));
                }
                let mut assignments = Vec::with_capacity(changes.len());
                for ch in changes {
                    assignments.push(format!(
                        "{} = {}",
                        quote_mysql_ident(&ch.column)?,
                        format_preview_value(ch)
                    ));
                }
                let where_clause = build_where_clause_preview(pk)?;
                sqls.push(format!(
                    "UPDATE {qualified} SET {} WHERE {where_clause};",
                    assignments.join(", ")
                ));
            }
            TableMutation::Delete { pk } => {
                let where_clause = build_where_clause_preview(pk)?;
                sqls.push(format!("DELETE FROM {qualified} WHERE {where_clause};"));
            }
        }
    }

    Ok(sqls)
}

/// Applies all pending insert/update/delete mutations inside a single transaction
/// using parameterized queries. Any failure rolls back the entire batch.
pub async fn apply_mutations(
    pool: &Pool,
    read_only: bool,
    database: &str,
    table: &str,
    mutations: &[TableMutation],
) -> Result<MutationResult, AppError> {
    if read_only {
        return Err(AppError::Driver(
            "Blocked by Read-Only mode: cannot modify table rows".into(),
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

    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database)?,
        quote_mysql_ident(table)?
    );

    let started = Instant::now();
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    let mut tx = conn
        .start_transaction(TxOpts::default())
        .await
        .map_err(|e| AppError::Driver(format!("Failed to start transaction: {e}")))?;

    let mut inserted = 0usize;
    let mut updated = 0usize;
    let mut deleted = 0usize;

    let res: Result<(), AppError> = async {
        for mutation in mutations {
            match mutation {
                TableMutation::Insert { values } => {
                    if values.is_empty() {
                        return Err(AppError::InvalidInput(
                            "Insert mutation must specify at least one column".into(),
                        ));
                    }
                    let cols: Vec<String> = values
                        .iter()
                        .map(|v| quote_mysql_ident(&v.column))
                        .collect::<Result<_, _>>()?;
                    let placeholders = vec!["?"; values.len()].join(", ");
                    let params: Vec<Value> = values.iter().map(to_mysql_value).collect();
                    let sql = format!(
                        "INSERT INTO {qualified} ({}) VALUES ({placeholders})",
                        cols.join(", ")
                    );
                    tx.exec_drop(sql, Params::Positional(params))
                        .await
                        .map_err(|e| AppError::Driver(format!("Insert failed: {e}")))?;
                    inserted += 1;
                }
                TableMutation::Update { pk, changes } => {
                    if changes.is_empty() {
                        return Err(AppError::InvalidInput(
                            "Update mutation must specify at least one changed column".into(),
                        ));
                    }
                    let mut set_parts = Vec::with_capacity(changes.len());
                    let mut params = Vec::with_capacity(changes.len() + pk.len());
                    for ch in changes {
                        set_parts.push(format!("{} = ?", quote_mysql_ident(&ch.column)?));
                        params.push(to_mysql_value(ch));
                    }
                    let (where_sql, where_params) = build_where_clause_param(pk)?;
                    params.extend(where_params);
                    let sql = format!(
                        "UPDATE {qualified} SET {} WHERE {where_sql}",
                        set_parts.join(", ")
                    );
                    tx.exec_drop(sql, Params::Positional(params))
                        .await
                        .map_err(|e| AppError::Driver(format!("Update failed: {e}")))?;
                    updated += 1;
                }
                TableMutation::Delete { pk } => {
                    let (where_sql, params) = build_where_clause_param(pk)?;
                    let sql = format!("DELETE FROM {qualified} WHERE {where_sql}");
                    tx.exec_drop(sql, Params::Positional(params))
                        .await
                        .map_err(|e| AppError::Driver(format!("Delete failed: {e}")))?;
                    deleted += 1;
                }
            }
        }
        Ok(())
    }
    .await;

    match res {
        Ok(()) => {
            tx.commit()
                .await
                .map_err(|e| AppError::Driver(format!("Transaction commit failed: {e}")))?;
            Ok(MutationResult {
                inserted,
                updated,
                deleted,
                duration_ms: started.elapsed().as_millis() as u64,
            })
        }
        Err(err) => {
            let _ = tx.rollback().await;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn val(col: &str, v: &str) -> ColumnValueInput {
        ColumnValueInput {
            column: col.into(),
            value: Some(v.into()),
            is_null: false,
        }
    }

    fn null_val(col: &str) -> ColumnValueInput {
        ColumnValueInput {
            column: col.into(),
            value: None,
            is_null: true,
        }
    }

    #[test]
    fn previews_insert_update_delete_sql() {
        let muts = vec![
            TableMutation::Insert {
                values: vec![val("name", "O'Reilly"), null_val("note")],
            },
            TableMutation::Update {
                pk: vec![val("id", "42")],
                changes: vec![val("name", "DbCat")],
            },
            TableMutation::Delete {
                pk: vec![val("id", "42"), null_val("tenant")],
            },
        ];
        let sqls = preview_mutations_sql("app_db", "users", &muts).unwrap();
        assert_eq!(sqls.len(), 3);
        assert_eq!(
            sqls[0],
            "INSERT INTO `app_db`.`users` (`name`, `note`) VALUES ('O\\'Reilly', NULL);"
        );
        assert_eq!(
            sqls[1],
            "UPDATE `app_db`.`users` SET `name` = 'DbCat' WHERE `id` = '42';"
        );
        assert_eq!(
            sqls[2],
            "DELETE FROM `app_db`.`users` WHERE `id` = '42' AND `tenant` IS NULL;"
        );
    }

    #[test]
    fn rejects_empty_primary_key_on_update_and_delete() {
        let upd = vec![TableMutation::Update {
            pk: vec![],
            changes: vec![val("a", "1")],
        }];
        assert!(preview_mutations_sql("db", "t", &upd).is_err());

        let del = vec![TableMutation::Delete { pk: vec![] }];
        assert!(preview_mutations_sql("db", "t", &del).is_err());
    }
}
