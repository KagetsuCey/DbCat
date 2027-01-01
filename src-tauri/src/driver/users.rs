use serde::{Deserialize, Serialize};

use crate::driver::manager::DriverBackend;
use crate::driver::mssql::{self, quote_mssql_ident};
use crate::driver::mysql;
use crate::driver::postgres;
use crate::driver::sql_split::{quote_double_ident, quote_mysql_ident};
use crate::driver::{CellValue, DbType, QueryResultSet};
use crate::error::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbUserInfo {
    pub name: String,
    pub host: Option<String>,
    pub is_superuser: bool,
    pub can_login: bool,
    pub is_locked: bool,
    pub auth_plugin: Option<String>,
    pub roles: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbUserGrant {
    pub scope: String,
    pub privileges: Vec<String>,
    pub grant_option: bool,
    pub raw_sql: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UserManagementAction {
    CreateUser {
        username: String,
        host: Option<String>,
        password: Option<String>,
        #[serde(default)]
        is_superuser: bool,
        #[serde(default = "default_true")]
        can_login: bool,
        default_database: Option<String>,
    },
    AlterPassword {
        username: String,
        host: Option<String>,
        password: String,
    },
    DropUser {
        username: String,
        host: Option<String>,
    },
    ChangePrivileges {
        username: String,
        host: Option<String>,
        mode: String,
        privileges: Vec<String>,
        database: Option<String>,
        schema: Option<String>,
        table: Option<String>,
        #[serde(default)]
        with_grant_option: bool,
    },
}

fn default_true() -> bool {
    true
}

const MYSQL_ALLOWED_PRIVS: &[&str] = &[
    "ALL PRIVILEGES",
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "CREATE",
    "ALTER",
    "DROP",
    "INDEX",
    "REFERENCES",
    "EXECUTE",
    "TRIGGER",
    "SHOW VIEW",
    "CREATE VIEW",
    "CREATE ROUTINE",
    "ALTER ROUTINE",
    "CREATE TEMPORARY TABLES",
    "LOCK TABLES",
    "EVENT",
    "RELOAD",
    "PROCESS",
    "SHOW DATABASES",
    "REPLICATION SLAVE",
    "REPLICATION CLIENT",
];

const PG_ALLOWED_PRIVS: &[&str] = &[
    "ALL PRIVILEGES",
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
    "CONNECT",
    "CREATE",
    "TEMPORARY",
    "USAGE",
    "EXECUTE",
];

const MSSQL_ALLOWED_PRIVS: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "EXECUTE",
    "ALTER",
    "CONTROL",
    "VIEW DEFINITION",
    "CONNECT SQL",
    "VIEW SERVER STATE",
    "CREATE ANY DATABASE",
    "ALTER ANY LOGIN",
];

fn validate_principal_name(name: &str, label: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(AppError::InvalidInput(format!(
            "{label} must be between 1 and 128 bytes"
        )));
    }
    if trimmed.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
        return Err(AppError::InvalidInput(format!(
            "{label} contains forbidden control characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_mysql_host(host: Option<&str>) -> Result<String, AppError> {
    let h = host.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("%");
    if h.len() > 255 || h.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
        return Err(AppError::InvalidInput("Invalid MySQL host pattern".into()));
    }
    Ok(h.to_string())
}

fn validate_password_input(pwd: &str) -> Result<(), AppError> {
    if pwd.is_empty() {
        return Err(AppError::InvalidInput("Password cannot be empty".into()));
    }
    if pwd.len() > 512 || pwd.contains('\0') {
        return Err(AppError::InvalidInput(
            "Password exceeds 512 bytes or contains NUL byte".into(),
        ));
    }
    Ok(())
}

fn quote_mysql_str(s: &str) -> String {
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

fn quote_pg_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn quote_mssql_str(s: &str) -> String {
    format!("N'{}'", s.replace('\'', "''"))
}

pub fn is_protected_account(db_type: DbType, username: &str, _host: Option<&str>) -> bool {
    let lower = username.trim().to_ascii_lowercase();
    match db_type {
        DbType::Mysql | DbType::Mariadb => matches!(
            lower.as_str(),
            "root" | "mysql.sys" | "mysql.session" | "mysql.infoschema" | "mariadb.sys"
        ),
        DbType::Postgres => matches!(lower.as_str(), "postgres"),
        DbType::Mssql => {
            matches!(
                lower.as_str(),
                "sa" | "dbo" | "guest" | "sys" | "information_schema"
            ) || lower.starts_with("##ms_")
                || lower.starts_with("nt authority\\")
                || lower.starts_with("nt service\\")
        }
        _ => false,
    }
}

fn validate_privileges(db_type: DbType, raw_privs: &[String]) -> Result<Vec<String>, AppError> {
    let allowed: &[&str] = match db_type {
        DbType::Mysql | DbType::Mariadb => MYSQL_ALLOWED_PRIVS,
        DbType::Postgres => PG_ALLOWED_PRIVS,
        DbType::Mssql => MSSQL_ALLOWED_PRIVS,
        _ => {
            return Err(AppError::InvalidInput(format!(
                "User management is not supported for {}",
                db_type.display_name()
            )));
        }
    };
    if raw_privs.is_empty() {
        return Err(AppError::InvalidInput(
            "At least one privilege must be selected".into(),
        ));
    }
    let mut out = Vec::with_capacity(raw_privs.len());
    for p in raw_privs {
        let norm = p.trim().to_ascii_uppercase();
        if !allowed.contains(&norm.as_str()) {
            return Err(AppError::InvalidInput(format!(
                "Privilege '{p}' is not allowed for {}",
                db_type.display_name()
            )));
        }
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}

pub fn build_user_action_sql(
    db_type: DbType,
    action: &UserManagementAction,
    mask_secrets: bool,
) -> Result<Vec<String>, AppError> {
    match db_type {
        DbType::Mysql | DbType::Mariadb => build_mysql_user_sql(db_type, action, mask_secrets),
        DbType::Postgres => build_pg_user_sql(db_type, action, mask_secrets),
        DbType::Mssql => build_mssql_user_sql(db_type, action, mask_secrets),
        _ => Err(AppError::InvalidInput(format!(
            "User management is not supported for {}",
            db_type.display_name()
        ))),
    }
}

fn build_mysql_user_sql(
    db_type: DbType,
    action: &UserManagementAction,
    mask_secrets: bool,
) -> Result<Vec<String>, AppError> {
    match action {
        UserManagementAction::CreateUser {
            username,
            host,
            password,
            is_superuser,
            ..
        } => {
            let u = validate_principal_name(username, "Username")?;
            let h = validate_mysql_host(host.as_deref())?;
            let account = format!("{}@{}", quote_mysql_str(&u), quote_mysql_str(&h));
            let pwd_clause = match password.as_deref().filter(|s| !s.is_empty()) {
                Some(p) => {
                    validate_password_input(p)?;
                    if mask_secrets {
                        " IDENTIFIED BY '********'".to_string()
                    } else {
                        format!(" IDENTIFIED BY {}", quote_mysql_str(p))
                    }
                }
                None => String::new(),
            };
            let mut sqls = vec![format!("CREATE USER {account}{pwd_clause};")];
            if *is_superuser {
                sqls.push(format!(
                    "GRANT ALL PRIVILEGES ON *.* TO {account} WITH GRANT OPTION;"
                ));
            }
            Ok(sqls)
        }
        UserManagementAction::AlterPassword {
            username,
            host,
            password,
        } => {
            let u = validate_principal_name(username, "Username")?;
            let h = validate_mysql_host(host.as_deref())?;
            validate_password_input(password)?;
            let account = format!("{}@{}", quote_mysql_str(&u), quote_mysql_str(&h));
            let lit = if mask_secrets {
                "'********'".to_string()
            } else {
                quote_mysql_str(password)
            };
            Ok(vec![format!("ALTER USER {account} IDENTIFIED BY {lit};")])
        }
        UserManagementAction::DropUser { username, host } => {
            let u = validate_principal_name(username, "Username")?;
            let h = validate_mysql_host(host.as_deref())?;
            if is_protected_account(db_type, &u, Some(&h)) {
                return Err(AppError::InvalidInput(format!(
                    "Refusing to drop protected system account '{u}'"
                )));
            }
            Ok(vec![format!(
                "DROP USER {}@{};",
                quote_mysql_str(&u),
                quote_mysql_str(&h)
            )])
        }
        UserManagementAction::ChangePrivileges {
            username,
            host,
            mode,
            privileges,
            database,
            table,
            with_grant_option,
            ..
        } => {
            let u = validate_principal_name(username, "Username")?;
            let h = validate_mysql_host(host.as_deref())?;
            let privs = validate_privileges(db_type, privileges)?;
            let verb = match mode.trim().to_ascii_lowercase().as_str() {
                "grant" => "GRANT",
                "revoke" => "REVOKE",
                other => {
                    return Err(AppError::InvalidInput(format!(
                        "Invalid privilege mode: {other}"
                    )))
                }
            };
            let db_opt = database.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let tbl_opt = table.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let scope = match (db_opt, tbl_opt) {
                (None, _) => "*.*".to_string(),
                (Some(db), None) => format!("{}.*", quote_mysql_ident(db)?),
                (Some(db), Some(tbl)) => {
                    format!("{}.{}", quote_mysql_ident(db)?, quote_mysql_ident(tbl)?)
                }
            };
            let prep = if verb == "GRANT" { "TO" } else { "FROM" };
            let opt = if verb == "GRANT" && *with_grant_option {
                " WITH GRANT OPTION"
            } else {
                ""
            };
            Ok(vec![format!(
                "{verb} {} ON {scope} {prep} {}@{}{opt};",
                privs.join(", "),
                quote_mysql_str(&u),
                quote_mysql_str(&h)
            )])
        }
    }
}

fn build_pg_user_sql(
    db_type: DbType,
    action: &UserManagementAction,
    mask_secrets: bool,
) -> Result<Vec<String>, AppError> {
    match action {
        UserManagementAction::CreateUser {
            username,
            password,
            is_superuser,
            can_login,
            ..
        } => {
            let u = validate_principal_name(username, "Role name")?;
            let mut opts = Vec::new();
            opts.push(if *can_login { "LOGIN" } else { "NOLOGIN" }.to_string());
            if *is_superuser {
                opts.push("SUPERUSER".into());
            } else {
                opts.push("NOSUPERUSER".into());
            }
            if let Some(p) = password.as_deref().filter(|s| !s.is_empty()) {
                validate_password_input(p)?;
                let lit = if mask_secrets {
                    "'********'".to_string()
                } else {
                    quote_pg_str(p)
                };
                opts.push(format!("PASSWORD {lit}"));
            }
            Ok(vec![format!(
                "CREATE ROLE {} WITH {};",
                quote_double_ident(&u)?,
                opts.join(" ")
            )])
        }
        UserManagementAction::AlterPassword {
            username, password, ..
        } => {
            let u = validate_principal_name(username, "Role name")?;
            validate_password_input(password)?;
            let lit = if mask_secrets {
                "'********'".to_string()
            } else {
                quote_pg_str(password)
            };
            Ok(vec![format!(
                "ALTER ROLE {} WITH PASSWORD {lit};",
                quote_double_ident(&u)?
            )])
        }
        UserManagementAction::DropUser { username, .. } => {
            let u = validate_principal_name(username, "Role name")?;
            if is_protected_account(db_type, &u, None) {
                return Err(AppError::InvalidInput(format!(
                    "Refusing to drop protected PostgreSQL role '{u}'"
                )));
            }
            Ok(vec![format!("DROP ROLE {};", quote_double_ident(&u)?)])
        }
        UserManagementAction::ChangePrivileges {
            username,
            mode,
            privileges,
            database,
            schema,
            table,
            with_grant_option,
            ..
        } => {
            let u = validate_principal_name(username, "Role name")?;
            let privs = validate_privileges(db_type, privileges)?;
            let verb = match mode.trim().to_ascii_lowercase().as_str() {
                "grant" => "GRANT",
                "revoke" => "REVOKE",
                other => {
                    return Err(AppError::InvalidInput(format!(
                        "Invalid privilege mode: {other}"
                    )))
                }
            };
            let db_opt = database.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let sch_opt = schema.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let tbl_opt = table.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let target = if let Some(tbl) = tbl_opt {
                let sch = sch_opt.unwrap_or("public");
                format!(
                    "TABLE {}.{}",
                    quote_double_ident(sch)?,
                    quote_double_ident(tbl)?
                )
            } else if let Some(sch) = sch_opt {
                if privs
                    .iter()
                    .all(|p| matches!(p.as_str(), "USAGE" | "CREATE" | "ALL PRIVILEGES"))
                {
                    format!("SCHEMA {}", quote_double_ident(sch)?)
                } else {
                    format!("ALL TABLES IN SCHEMA {}", quote_double_ident(sch)?)
                }
            } else if let Some(db) = db_opt {
                format!("DATABASE {}", quote_double_ident(db)?)
            } else {
                return Err(AppError::InvalidInput(
                    "PostgreSQL GRANT/REVOKE requires a database, schema, or table target".into(),
                ));
            };
            let prep = if verb == "GRANT" { "TO" } else { "FROM" };
            let opt = if verb == "GRANT" && *with_grant_option {
                " WITH GRANT OPTION"
            } else {
                ""
            };
            Ok(vec![format!(
                "{verb} {} ON {target} {prep} {}{opt};",
                privs.join(", "),
                quote_double_ident(&u)?
            )])
        }
    }
}

fn build_mssql_user_sql(
    db_type: DbType,
    action: &UserManagementAction,
    mask_secrets: bool,
) -> Result<Vec<String>, AppError> {
    match action {
        UserManagementAction::CreateUser {
            username,
            password,
            is_superuser,
            default_database,
            ..
        } => {
            let u = validate_principal_name(username, "Login name")?;
            let pwd = password.as_deref().unwrap_or("");
            validate_password_input(pwd)?;
            let lit = if mask_secrets {
                "N'********'".to_string()
            } else {
                quote_mssql_str(pwd)
            };
            let def_db_clause = match default_database
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(db) => format!(", DEFAULT_DATABASE = {}", quote_mssql_ident(db)?),
                None => String::new(),
            };
            let qu = quote_mssql_ident(&u)?;
            let mut sqls = vec![format!(
                "CREATE LOGIN {qu} WITH PASSWORD = {lit}{def_db_clause};"
            )];
            if *is_superuser {
                sqls.push(format!("ALTER SERVER ROLE [sysadmin] ADD MEMBER {qu};"));
            }
            Ok(sqls)
        }
        UserManagementAction::AlterPassword {
            username, password, ..
        } => {
            let u = validate_principal_name(username, "Login name")?;
            validate_password_input(password)?;
            let lit = if mask_secrets {
                "N'********'".to_string()
            } else {
                quote_mssql_str(password)
            };
            Ok(vec![format!(
                "ALTER LOGIN {} WITH PASSWORD = {lit};",
                quote_mssql_ident(&u)?
            )])
        }
        UserManagementAction::DropUser { username, .. } => {
            let u = validate_principal_name(username, "Login name")?;
            if is_protected_account(db_type, &u, None) {
                return Err(AppError::InvalidInput(format!(
                    "Refusing to drop protected SQL Server principal '{u}'"
                )));
            }
            Ok(vec![format!("DROP LOGIN {};", quote_mssql_ident(&u)?)])
        }
        UserManagementAction::ChangePrivileges {
            username,
            mode,
            privileges,
            database,
            schema,
            table,
            with_grant_option,
            ..
        } => {
            let u = validate_principal_name(username, "Principal name")?;
            let privs = validate_privileges(db_type, privileges)?;
            let verb = match mode.trim().to_ascii_lowercase().as_str() {
                "grant" => "GRANT",
                "revoke" => "REVOKE",
                other => {
                    return Err(AppError::InvalidInput(format!(
                        "Invalid privilege mode: {other}"
                    )))
                }
            };
            let db_opt = database.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let sch_opt = schema.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let tbl_opt = table.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let on_clause = if let Some(tbl) = tbl_opt {
                let sch = sch_opt.unwrap_or("dbo");
                format!(
                    " ON OBJECT::{}.{}",
                    quote_mssql_ident(sch)?,
                    quote_mssql_ident(tbl)?
                )
            } else if let Some(sch) = sch_opt {
                format!(" ON SCHEMA::{}", quote_mssql_ident(sch)?)
            } else {
                String::new()
            };
            let prep = if verb == "GRANT" { "TO" } else { "FROM" };
            let opt = if verb == "GRANT" && *with_grant_option {
                " WITH GRANT OPTION"
            } else {
                ""
            };
            let mut sqls = Vec::new();
            if let Some(db) = db_opt {
                sqls.push(format!("USE {};", quote_mssql_ident(db)?));
            }
            sqls.push(format!(
                "{verb} {}{on_clause} {prep} {}{opt};",
                privs.join(", "),
                quote_mssql_ident(&u)?
            ));
            Ok(sqls)
        }
    }
}

fn cell_str(cell: Option<&CellValue>) -> String {
    match cell {
        Some(CellValue::Text(s))
        | Some(CellValue::Int(s))
        | Some(CellValue::Decimal(s))
        | Some(CellValue::DateTime(s))
        | Some(CellValue::Json(s)) => s.clone(),
        Some(CellValue::Bool(b)) => if *b { "true" } else { "false" }.into(),
        Some(CellValue::Float(f)) => f.to_string(),
        _ => String::new(),
    }
}

fn cell_bool(cell: Option<&CellValue>) -> bool {
    match cell {
        Some(CellValue::Bool(b)) => *b,
        Some(CellValue::Int(s)) => s != "0",
        Some(CellValue::Text(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "y" | "yes" | "true" | "t" | "1"
        ),
        _ => false,
    }
}

async fn run_read_query(
    backend: &DriverBackend,
    database: Option<&str>,
    sql: &str,
) -> Result<QueryResultSet, AppError> {
    let stmts = vec![sql.to_string()];
    let res = match backend {
        DriverBackend::Mysql(pool) => {
            mysql::execute_statements(pool, true, database, &stmts, Some(1000), |_| {}).await?
        }
        DriverBackend::Postgres(h) => {
            postgres::execute_statements(h, true, database, None, &stmts, Some(1000), |_| {}).await?
        }
        DriverBackend::Mssql(h) => {
            mssql::execute_statements(h, true, database, &stmts, Some(1000), |_| {}).await?
        }
        _ => {
            return Err(AppError::InvalidInput(
                "Users & Privileges is supported for MySQL, MariaDB, PostgreSQL, and SQL Server"
                    .into(),
            ));
        }
    };
    Ok(res.into_iter().next().unwrap_or(QueryResultSet {
        statement_index: 0,
        columns: Vec::new(),
        rows: Vec::new(),
        affected_rows: 0,
        last_insert_id: None,
        duration_ms: 0,
        truncated: false,
    }))
}

pub async fn list_users(backend: &DriverBackend) -> Result<Vec<DbUserInfo>, AppError> {
    match backend {
        DriverBackend::Mysql(_) => {
            let primary_sql =
                "SELECT User, Host, plugin, IFNULL(account_locked, 'N'), IFNULL(Super_priv, 'N') \
                 FROM mysql.user ORDER BY User, Host";
            let rs = match run_read_query(backend, None, primary_sql).await {
                Ok(r) => r,
                Err(_) => {
                    let fallback_sql =
                        "SELECT User, Host, plugin, 'N', IFNULL(Super_priv, 'N') \
                         FROM mysql.user ORDER BY User, Host";
                    run_read_query(backend, None, fallback_sql).await?
                }
            };
            Ok(rs
                .rows
                .into_iter()
                .map(|r| {
                    let name = cell_str(r.first());
                    let host = cell_str(r.get(1));
                    let plugin = cell_str(r.get(2));
                    let locked = cell_bool(r.get(3));
                    let superuser = cell_bool(r.get(4));
                    DbUserInfo {
                        summary: format!("{name}@{host}"),
                        name,
                        host: Some(host),
                        is_superuser: superuser,
                        can_login: !locked,
                        is_locked: locked,
                        auth_plugin: (!plugin.is_empty()).then_some(plugin),
                        roles: Vec::new(),
                    }
                })
                .collect())
        }
        DriverBackend::Postgres(_) => {
            let sql = "SELECT rolname, rolsuper, rolcanlogin, rolcreatedb, rolcreaterole \
                       FROM pg_roles ORDER BY rolname";
            let rs = run_read_query(backend, None, sql).await?;
            Ok(rs
                .rows
                .into_iter()
                .map(|r| {
                    let name = cell_str(r.first());
                    let superuser = cell_bool(r.get(1));
                    let can_login = cell_bool(r.get(2));
                    let mut roles = Vec::new();
                    if cell_bool(r.get(3)) {
                        roles.push("CREATEDB".into());
                    }
                    if cell_bool(r.get(4)) {
                        roles.push("CREATEROLE".into());
                    }
                    DbUserInfo {
                        summary: name.clone(),
                        name,
                        host: None,
                        is_superuser: superuser,
                        can_login,
                        is_locked: !can_login,
                        auth_plugin: None,
                        roles,
                    }
                })
                .collect())
        }
        DriverBackend::Mssql(_) => {
            let sql = "SELECT sp.name, sp.type_desc, sp.is_disabled, \
                              CAST(IS_SRVROLEMEMBER('sysadmin', sp.name) AS INT) AS is_sa \
                       FROM sys.server_principals sp \
                       WHERE sp.type IN ('S', 'U', 'G') \
                       ORDER BY sp.name";
            let rs = run_read_query(backend, Some("master"), sql).await?;
            Ok(rs
                .rows
                .into_iter()
                .map(|r| {
                    let name = cell_str(r.first());
                    let type_desc = cell_str(r.get(1));
                    let disabled = cell_bool(r.get(2));
                    let superuser = cell_bool(r.get(3));
                    DbUserInfo {
                        summary: type_desc.clone(),
                        name,
                        host: None,
                        is_superuser: superuser,
                        can_login: !disabled,
                        is_locked: disabled,
                        auth_plugin: (!type_desc.is_empty()).then_some(type_desc),
                        roles: Vec::new(),
                    }
                })
                .collect())
        }
        _ => Err(AppError::InvalidInput(
            "Users & Privileges is supported for MySQL, MariaDB, PostgreSQL, and SQL Server"
                .into(),
        )),
    }
}

pub async fn list_user_grants(
    backend: &DriverBackend,
    username: &str,
    host: Option<&str>,
    database: Option<&str>,
) -> Result<Vec<DbUserGrant>, AppError> {
    let u = validate_principal_name(username, "Username")?;
    match backend {
        DriverBackend::Mysql(_) => {
            let h = validate_mysql_host(host)?;
            let sql = format!(
                "SHOW GRANTS FOR {}@{}",
                quote_mysql_str(&u),
                quote_mysql_str(&h)
            );
            let rs = run_read_query(backend, None, &sql).await?;
            Ok(rs
                .rows
                .into_iter()
                .map(|r| {
                    let raw = cell_str(r.first());
                    let upper = raw.to_ascii_uppercase();
                    let scope = raw
                        .split(" ON ")
                        .nth(1)
                        .and_then(|s| s.split(" TO ").next())
                        .unwrap_or("*.*")
                        .trim()
                        .to_string();
                    let priv_str = upper
                        .strip_prefix("GRANT ")
                        .and_then(|s| s.split(" ON ").next())
                        .unwrap_or("")
                        .trim();
                    let privileges = priv_str
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    DbUserGrant {
                        scope,
                        privileges,
                        grant_option: upper.contains("WITH GRANT OPTION"),
                        raw_sql: raw,
                    }
                })
                .collect())
        }
        DriverBackend::Postgres(_) => {
            let lit = quote_pg_str(&u);
            let sql = format!(
                "SELECT table_schema || '.' || table_name AS scope, privilege_type, is_grantable \
                 FROM information_schema.role_table_grants \
                 WHERE grantee = {lit} \
                 ORDER BY table_schema, table_name, privilege_type \
                 LIMIT 200"
            );
            let rs = run_read_query(backend, database, &sql).await?;
            Ok(rs
                .rows
                .into_iter()
                .map(|r| {
                    let scope = cell_str(r.first());
                    let priv_t = cell_str(r.get(1));
                    let grantable = cell_bool(r.get(2));
                    let raw_sql = format!(
                        "GRANT {priv_t} ON TABLE {scope} TO {}{};",
                        quote_double_ident(&u).unwrap_or_else(|_| u.clone()),
                        if grantable { " WITH GRANT OPTION" } else { "" }
                    );
                    DbUserGrant {
                        scope,
                        privileges: vec![priv_t],
                        grant_option: grantable,
                        raw_sql,
                    }
                })
                .collect())
        }
        DriverBackend::Mssql(_) => {
            let lit = quote_mssql_str(&u);
            let sql = format!(
                "SELECT perm.class_desc, perm.permission_name, perm.state_desc \
                 FROM sys.server_permissions perm \
                 JOIN sys.server_principals p ON perm.grantee_principal_id = p.principal_id \
                 WHERE p.name = {lit} \
                 ORDER BY perm.permission_name"
            );
            let rs = run_read_query(backend, Some("master"), &sql).await?;
            Ok(rs
                .rows
                .into_iter()
                .map(|r| {
                    let scope = cell_str(r.first());
                    let priv_t = cell_str(r.get(1));
                    let state = cell_str(r.get(2));
                    DbUserGrant {
                        scope,
                        privileges: vec![priv_t.clone()],
                        grant_option: state.to_ascii_uppercase().contains("GRANT_OPTION"),
                        raw_sql: format!("{state} {priv_t} TO [{u}];"),
                    }
                })
                .collect())
        }
        _ => Err(AppError::InvalidInput(
            "Users & Privileges is supported for MySQL, MariaDB, PostgreSQL, and SQL Server"
                .into(),
        )),
    }
}

pub async fn apply_user_action(
    backend: &DriverBackend,
    db_type: DbType,
    read_only: bool,
    action: &UserManagementAction,
) -> Result<Vec<String>, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "User & privilege changes are blocked on read-only connections".into(),
        ));
    }
    let exec_sqls = build_user_action_sql(db_type, action, false)?;
    let masked_sqls = build_user_action_sql(db_type, action, true)?;
    let (pg_target_db, mssql_target_db) = match action {
        UserManagementAction::ChangePrivileges {
            database,
            schema,
            table,
            ..
        } => {
            let db_opt = database.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let has_pg_obj = schema.as_deref().is_some_and(|s| !s.trim().is_empty())
                || table.as_deref().is_some_and(|s| !s.trim().is_empty());
            (
                if has_pg_obj { db_opt } else { None },
                db_opt.or(Some("master")),
            )
        }
        _ => (None, Some("master")),
    };
    match backend {
        DriverBackend::Mysql(pool) => {
            let _ = mysql::execute_statements(pool, false, None, &exec_sqls, Some(100), |_| {})
                .await?;
        }
        DriverBackend::Postgres(h) => {
            let _ = postgres::execute_statements(
                h,
                false,
                pg_target_db,
                None,
                &exec_sqls,
                Some(100),
                |_| {},
            )
            .await?;
        }
        DriverBackend::Mssql(h) => {
            let _ = mssql::execute_statements(
                h,
                false,
                mssql_target_db,
                &exec_sqls,
                Some(100),
                |_| {},
            )
            .await?;
        }
        _ => {
            return Err(AppError::InvalidInput(
                "User management is not supported for this database type".into(),
            ));
        }
    }
    Ok(masked_sqls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_and_masks_user_sql_across_engines() {
        let create_mysql = UserManagementAction::CreateUser {
            username: "app_user".into(),
            host: Some("%".into()),
            password: Some("s3cr3t'pw".into()),
            is_superuser: false,
            can_login: true,
            default_database: None,
        };
        let masked = build_user_action_sql(DbType::Mysql, &create_mysql, true).unwrap();
        assert_eq!(
            masked,
            vec!["CREATE USER 'app_user'@'%' IDENTIFIED BY '********';"]
        );
        let raw = build_user_action_sql(DbType::Mysql, &create_mysql, false).unwrap();
        assert!(raw[0].contains("s3cr3t\\'pw"));

        let grant_pg = UserManagementAction::ChangePrivileges {
            username: "analyst".into(),
            host: None,
            mode: "grant".into(),
            privileges: vec!["SELECT".into(), "INSERT".into()],
            database: Some("app".into()),
            schema: Some("public".into()),
            table: Some("orders".into()),
            with_grant_option: true,
        };
        assert_eq!(
            build_user_action_sql(DbType::Postgres, &grant_pg, true).unwrap(),
            vec![r#"GRANT SELECT, INSERT ON TABLE "public"."orders" TO "analyst" WITH GRANT OPTION;"#]
        );

        let create_mssql = UserManagementAction::CreateUser {
            username: "dev_login".into(),
            host: None,
            password: Some("Strong!123".into()),
            is_superuser: false,
            can_login: true,
            default_database: Some("app_db".into()),
        };
        let mssql_masked = build_user_action_sql(DbType::Mssql, &create_mssql, true).unwrap();
        assert_eq!(
            mssql_masked,
            vec!["CREATE LOGIN [dev_login] WITH PASSWORD = N'********', DEFAULT_DATABASE = [app_db];"]
        );
    }

    #[test]
    fn blocks_privilege_injection_and_protected_account_drops() {
        let bad_priv = UserManagementAction::ChangePrivileges {
            username: "bob".into(),
            host: Some("%".into()),
            mode: "grant".into(),
            privileges: vec!["SELECT; DROP TABLE users;--".into()],
            database: Some("app".into()),
            schema: None,
            table: None,
            with_grant_option: false,
        };
        assert!(build_user_action_sql(DbType::Mysql, &bad_priv, true).is_err());

        assert!(build_user_action_sql(
            DbType::Mysql,
            &UserManagementAction::DropUser {
                username: "root".into(),
                host: Some("%".into()),
            },
            true
        )
        .is_err());
        assert!(build_user_action_sql(
            DbType::Postgres,
            &UserManagementAction::DropUser {
                username: "postgres".into(),
                host: None,
            },
            true
        )
        .is_err());
        assert!(build_user_action_sql(
            DbType::Mssql,
            &UserManagementAction::DropUser {
                username: "sa".into(),
                host: None,
            },
            true
        )
        .is_err());
    }
}
