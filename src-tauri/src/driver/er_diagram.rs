use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::{mssql, mysql, postgres, sqlite, DbType, TableDesignDraft};
use crate::error::AppError;

const MAX_EXPORT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErColumn {
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub foreign_key: bool,
    pub unique: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErTableNode {
    pub name: String,
    pub comment: String,
    pub columns: Vec<ErColumn>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErRelation {
    pub id: String,
    pub name: String,
    pub source_table: String,
    pub source_columns: Vec<String>,
    pub target_table: String,
    pub target_columns: Vec<String>,
    pub cardinality: String,
    pub on_delete: String,
    pub on_update: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErDiagramResponse {
    pub engine: String,
    pub database: String,
    pub schema: Option<String>,
    pub tables: Vec<ErTableNode>,
    pub relations: Vec<ErRelation>,
    pub duration_ms: u64,
}

fn norm_cols(engine: DbType, cols: &[String]) -> BTreeSet<String> {
    cols.iter()
        .map(|c| {
            let t = c.trim();
            if engine == DbType::Postgres {
                t.to_string()
            } else {
                t.to_ascii_lowercase()
            }
        })
        .collect()
}

fn norm_name(engine: DbType, name: &str) -> String {
    let t = name.trim();
    if engine == DbType::Postgres {
        t.to_string()
    } else {
        t.to_ascii_lowercase()
    }
}

/// Pure function building an ER diagram model from loaded table designs.
/// Infers `1:1` cardinality when a foreign key's columns match the table's PK
/// or any unique index column set; otherwise `1:N`.
pub fn build_er_diagram(
    engine: DbType,
    database: &str,
    schema: Option<&str>,
    drafts: &[TableDesignDraft],
) -> ErDiagramResponse {
    let mut tables = Vec::with_capacity(drafts.len());
    let mut relations = Vec::new();

    let mut sorted_drafts: Vec<&TableDesignDraft> = drafts.iter().collect();
    sorted_drafts.sort_by_key(|a| a.name.to_ascii_lowercase());

    for draft in sorted_drafts {
        let mut fk_cols = BTreeSet::new();
        let mut unique_single_cols = BTreeSet::new();
        let mut unique_sets: Vec<BTreeSet<String>> = Vec::new();

        let pk_set: BTreeSet<String> = draft
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| norm_name(engine, &c.name))
            .collect();
        if !pk_set.is_empty() {
            unique_sets.push(pk_set);
        }

        for idx in &draft.indexes {
            if idx.unique && !idx.columns.is_empty() {
                let s = norm_cols(engine, &idx.columns);
                if s.len() == 1 {
                    if let Some(col_key) = s.iter().next() {
                        unique_single_cols.insert(col_key.clone());
                    }
                }
                unique_sets.push(s);
            }
        }

        for fk in &draft.foreign_keys {
            for col in &fk.columns {
                fk_cols.insert(norm_name(engine, col));
            }
            let fk_set = norm_cols(engine, &fk.columns);
            let is_one_to_one = !fk_set.is_empty() && unique_sets.iter().any(|u| u == &fk_set);
            relations.push(ErRelation {
                id: format!(
                    "{}.{}->{}",
                    draft.name.trim(),
                    fk.name.trim(),
                    fk.ref_table.trim()
                ),
                name: fk.name.trim().to_string(),
                source_table: draft.name.trim().to_string(),
                source_columns: fk.columns.iter().map(|s| s.trim().to_string()).collect(),
                target_table: fk.ref_table.trim().to_string(),
                target_columns: fk.ref_columns.iter().map(|s| s.trim().to_string()).collect(),
                cardinality: if is_one_to_one { "1:1" } else { "1:N" }.to_string(),
                on_delete: fk.on_delete.trim().to_string(),
                on_update: fk.on_update.trim().to_string(),
            });
        }

        let columns = draft
            .columns
            .iter()
            .map(|c| {
                let key = norm_name(engine, &c.name);
                ErColumn {
                    name: c.name.trim().to_string(),
                    column_type: c.column_type.trim().to_string(),
                    nullable: c.nullable,
                    primary_key: c.primary_key,
                    foreign_key: fk_cols.contains(&key),
                    unique: unique_single_cols.contains(&key),
                }
            })
            .collect();

        tables.push(ErTableNode {
            name: draft.name.trim().to_string(),
            comment: draft.comment.trim().to_string(),
            columns,
        });
    }

    relations.sort_by_key(|a| a.id.to_ascii_lowercase());

    ErDiagramResponse {
        engine: engine.as_str().to_string(),
        database: database.to_string(),
        schema: schema.map(|s| s.to_string()),
        tables,
        relations,
        duration_ms: 0,
    }
}

pub async fn load_er_diagram(
    conn: &ActiveConnection,
    database: &str,
    schema: Option<&str>,
) -> Result<ErDiagramResponse, AppError> {
    if matches!(
        conn.db_type,
        DbType::Redis | DbType::Clickhouse | DbType::Mongo
    ) {
        return Err(AppError::InvalidInput(format!(
            "ER diagram is not yet supported for {} connections",
            conn.db_type.display_name()
        )));
    }
    let started = Instant::now();
    let objs = match &conn.backend {
        DriverBackend::Mysql(pool) => mysql::list_database_objects(pool, database).await?,
        DriverBackend::Postgres(handle) => {
            postgres::list_database_objects(handle, database, schema).await?
        }
        DriverBackend::Sqlite(handle) => sqlite::list_database_objects(handle, database).await?,
        DriverBackend::Mssql(handle) => {
            mssql::list_database_objects(handle, database, schema).await?
        }
        DriverBackend::Redis(_)
        | DriverBackend::ClickHouse(_)
        | DriverBackend::Mongo(_) => unreachable!(),
    };

    let mut drafts = Vec::with_capacity(objs.tables.len());
    for chunk in objs.tables.chunks(4) {
        let mut set = tokio::task::JoinSet::new();
        for t in chunk {
            let backend = conn.backend.clone();
            let db = database.to_string();
            let sch = schema.map(|s| s.to_string());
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
                    DriverBackend::Redis(_)
                    | DriverBackend::ClickHouse(_)
                    | DriverBackend::Mongo(_) => unreachable!(),
                }
            });
        }
        while let Some(res) = set.join_next().await {
            let draft =
                res.map_err(|e| AppError::Driver(format!("ER metadata task failed: {e}")))??;
            drafts.push(draft);
        }
    }

    let mut resp = build_er_diagram(conn.db_type, database, schema, &drafts);
    resp.duration_ms = started.elapsed().as_millis() as u64;
    Ok(resp)
}

pub fn save_er_export_file(
    path: &Path,
    format: &str,
    content_base64: &str,
) -> Result<usize, AppError> {
    let raw_path = path.to_string_lossy();
    if raw_path.trim().is_empty() || raw_path.contains('\0') {
        return Err(AppError::InvalidInput("Invalid export file path".into()));
    }
    let fmt = format.trim().to_ascii_lowercase();
    if fmt != "svg" && fmt != "png" {
        return Err(AppError::InvalidInput(format!(
            "Unsupported ER export format: {format}"
        )));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if ext.as_deref() != Some(fmt.as_str()) {
        return Err(AppError::InvalidInput(format!(
            "Export file extension must be .{fmt}"
        )));
    }
    if content_base64.len() > MAX_EXPORT_BYTES * 2 {
        return Err(AppError::InvalidInput(
            "ER export payload exceeds maximum size (32 MB)".into(),
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(content_base64.trim())
        .map_err(|e| AppError::InvalidInput(format!("Invalid base64 export payload: {e}")))?;
    if bytes.is_empty() || bytes.len() > MAX_EXPORT_BYTES {
        return Err(AppError::InvalidInput(
            "ER export image must be between 1 byte and 32 MB".into(),
        ));
    }
    if fmt == "png" {
        const PNG_SIG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        if !bytes.starts_with(PNG_SIG) {
            return Err(AppError::InvalidInput(
                "Invalid PNG signature in ER export payload".into(),
            ));
        }
    } else {
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| AppError::InvalidInput("SVG export payload must be valid UTF-8".into()))?;
        let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text).trim_start();
        let prefix = trimmed.get(..trimmed.len().min(5)).unwrap_or("");
        if !(prefix.len() >= 4 && prefix[..4].eq_ignore_ascii_case("<svg")
            || prefix.eq_ignore_ascii_case("<?xml"))
        {
            return Err(AppError::InvalidInput(
                "Invalid SVG header in ER export payload".into(),
            ));
        }
    }
    std::fs::write(path, &bytes)
        .map_err(|e| AppError::Storage(format!("Failed to write ER export file: {e}")))?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ColumnDesign, ForeignKeyDesign, IndexDesign};

    fn col(name: &str, ty: &str, nullable: bool, pk: bool) -> ColumnDesign {
        ColumnDesign {
            original_name: Some(name.into()),
            name: name.into(),
            column_type: ty.into(),
            nullable,
            primary_key: pk,
            auto_increment: false,
            default_value: None,
            comment: String::new(),
        }
    }

    #[test]
    fn builds_er_diagram_with_1_to_n_and_1_to_1_cardinality() {
        let users = TableDesignDraft {
            name: "users".into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: "Accounts".into(),
            columns: vec![
                col("id", "bigint", false, true),
                col("email", "varchar(128)", false, false),
            ],
            indexes: vec![IndexDesign {
                original_name: Some("uk_email".into()),
                name: "uk_email".into(),
                columns: vec!["email".into()],
                unique: true,
                index_type: "BTREE".into(),
            }],
            foreign_keys: vec![],
        };
        let profiles = TableDesignDraft {
            name: "profiles".into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: String::new(),
            columns: vec![
                col("user_id", "bigint", false, true),
                col("bio", "text", true, false),
            ],
            indexes: vec![],
            foreign_keys: vec![ForeignKeyDesign {
                original_name: Some("fk_profile_user".into()),
                name: "fk_profile_user".into(),
                columns: vec!["user_id".into()],
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                on_update: "RESTRICT".into(),
            }],
        };
        let orders = TableDesignDraft {
            name: "orders".into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: String::new(),
            columns: vec![
                col("id", "bigint", false, true),
                col("user_id", "bigint", false, false),
            ],
            indexes: vec![],
            foreign_keys: vec![ForeignKeyDesign {
                original_name: Some("fk_orders_user".into()),
                name: "fk_orders_user".into(),
                columns: vec!["user_id".into()],
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                on_update: "RESTRICT".into(),
            }],
        };

        let er = build_er_diagram(DbType::Mysql, "shop", None, &[orders, users, profiles]);
        assert_eq!(er.tables.len(), 3);
        assert_eq!(er.tables[0].name, "orders");
        assert_eq!(er.tables[2].name, "users");
        assert!(er.tables[2].columns[1].unique);
        assert!(er.tables[1].columns[0].primary_key && er.tables[1].columns[0].foreign_key);

        let rel_profile = er
            .relations
            .iter()
            .find(|r| r.source_table == "profiles")
            .unwrap();
        assert_eq!(rel_profile.cardinality, "1:1");

        let rel_order = er
            .relations
            .iter()
            .find(|r| r.source_table == "orders")
            .unwrap();
        assert_eq!(rel_order.cardinality, "1:N");
    }

    #[test]
    fn validates_and_writes_er_export_file() {
        let dir = std::env::temp_dir().join(format!("dbcat_er_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad_ext = dir.join("diagram.txt");
        let svg_b64 = base64::engine::general_purpose::STANDARD.encode("<svg></svg>");
        assert!(save_er_export_file(&bad_ext, "svg", &svg_b64).is_err());
        assert!(save_er_export_file(&dir.join("diagram.exe"), "exe", &svg_b64).is_err());

        let ok_svg = dir.join("diagram.svg");
        let written = save_er_export_file(&ok_svg, "svg", &svg_b64).unwrap();
        assert_eq!(written, "<svg></svg>".len());
        assert_eq!(std::fs::read_to_string(&ok_svg).unwrap(), "<svg></svg>");

        let spoof_svg = base64::engine::general_purpose::STANDARD.encode("<html><script>1</script></html>");
        assert!(save_er_export_file(&dir.join("bad.svg"), "svg", &spoof_svg).is_err());

        let spoof_png = base64::engine::general_purpose::STANDARD.encode("not a png");
        assert!(save_er_export_file(&dir.join("bad.png"), "png", &spoof_png).is_err());

        let valid_png_b64 = base64::engine::general_purpose::STANDARD
            .encode([0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0]);
        assert!(save_er_export_file(&dir.join("ok.png"), "png", &valid_png_b64).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
