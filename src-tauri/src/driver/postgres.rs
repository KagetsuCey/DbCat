use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error as StdError;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};
use tokio::sync::RwLock;
use tokio_postgres::config::SslMode;
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::types::{FromSql, Type};
use tokio_postgres::{Client, NoTls, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::driver::proxy::NoCertificateVerification;
use crate::driver::sql_split::quote_double_ident;
use crate::driver::transfer::ExportVal;
use crate::driver::{
    CellValue, ColumnDesign, ColumnInfo, ColumnMeta, ColumnValueInput, ConnectionConfig,
    DatabaseObjects, ExplainPlanResponse, FilterOp, ForeignKeyDesign, IndexDesign, IndexInfo,
    MutationResult, PingResult, ProcessInfo, QueryResultSet, RoutineInfo, SortDirection,
    TableDesignDraft, TableFilter, TableInfo, TableMaintenanceAction, TableMutation,
    TablePageResponse, TableSort, TlsMode,
};
use crate::error::AppError;

const MAX_BYTES_PREVIEW: usize = 4096;
const DEFAULT_MAX_ROWS: usize = 1000;
const HARD_MAX_ROWS: usize = 10_000;
const MAX_PAGE_SIZE: u32 = 2000;

/// Thin wrapper around `MakeRustlsConnect` that overrides the TLS SNI server name
/// when tunneling through a local SSH/Proxy port (`127.0.0.1`).
#[derive(Clone)]
pub struct PgRustlsConnect {
    inner: MakeRustlsConnect,
    sni_override: Option<String>,
}

impl<S> MakeTlsConnect<S> for PgRustlsConnect
where
    MakeRustlsConnect: MakeTlsConnect<S>,
{
    type Stream = <MakeRustlsConnect as MakeTlsConnect<S>>::Stream;
    type TlsConnect = <MakeRustlsConnect as MakeTlsConnect<S>>::TlsConnect;
    type Error = <MakeRustlsConnect as MakeTlsConnect<S>>::Error;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        let effective = self.sni_override.as_deref().unwrap_or(domain);
        self.inner.make_tls_connect(effective)
    }
}

#[allow(deprecated)]
pub fn build_pg_tls(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<PgRustlsConnect, AppError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_config = if config.options.accept_invalid_certs {
        ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("PostgreSQL TLS init failed: {e}")))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertificateVerification(provider)))
            .with_no_client_auth()
    } else {
        let mut root_store = RootCertStore::empty();
        if let Some(ca_path) = config
            .options
            .ca_cert_path
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            let trimmed = ca_path.trim();
            if !Path::new(trimmed).is_file() {
                return Err(AppError::InvalidInput(format!(
                    "CA certificate file not found: {trimmed}"
                )));
            }
            let certs = CertificateDer::pem_file_iter(trimmed)
                .map_err(|e| AppError::Driver(format!("Failed to read CA certificate: {e}")))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Driver(format!("Failed to parse CA PEM: {e}")))?;
            if certs.is_empty() {
                return Err(AppError::InvalidInput(
                    "CA certificate file contains no valid certificates".into(),
                ));
            }
            for cert in certs {
                root_store
                    .add(cert)
                    .map_err(|e| AppError::Driver(format!("Failed to add CA certificate: {e}")))?;
            }
        } else {
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("PostgreSQL TLS init failed: {e}")))?
            .with_root_certificates(root_store)
            .with_no_client_auth()
    };

    let sni_override = local_port.map(|_| config.host.trim().to_string());
    Ok(PgRustlsConnect {
        inner: MakeRustlsConnect::new(tls_config),
        sni_override,
    })
}

fn build_pg_config(
    config: &ConnectionConfig,
    database: &str,
    local_port: Option<u16>,
) -> tokio_postgres::Config {
    let (target_host, target_port) = match local_port {
        Some(port) => ("127.0.0.1", port),
        None => (config.host.trim(), config.port),
    };

    let mut pg_cfg = tokio_postgres::Config::new();
    pg_cfg
        .host(target_host)
        .port(target_port)
        .user(config.username.trim())
        .dbname(database)
        .application_name("DbCat")
        .connect_timeout(Duration::from_secs(
            config.options.connect_timeout_secs.clamp(2, 120),
        ));

    if let Some(ref pw) = config.password {
        pg_cfg.password(pw);
    }

    match config.options.tls_mode {
        TlsMode::Disabled => {
            pg_cfg.ssl_mode(SslMode::Disable);
        }
        TlsMode::Preferred => {
            pg_cfg.ssl_mode(SslMode::Prefer);
        }
        TlsMode::Required => {
            pg_cfg.ssl_mode(SslMode::Require);
        }
    }

    pg_cfg
}

pub async fn connect_raw_client(
    config: &ConnectionConfig,
    database: &str,
    local_port: Option<u16>,
) -> Result<Client, AppError> {
    let pg_cfg = build_pg_config(config, database, local_port);
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));

    match config.options.tls_mode {
        TlsMode::Disabled => {
            let fut = pg_cfg.connect(NoTls);
            let (client, connection) = tokio::time::timeout(timeout_dur, fut)
                .await
                .map_err(|_| {
                    AppError::Driver(format!(
                        "PostgreSQL connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))
                })?
                .map_err(|e| AppError::Driver(format!("PostgreSQL connect failed: {e}")))?;
            tokio::spawn(async move {
                if let Err(err) = connection.await {
                    tracing::debug!(error = %err, "PostgreSQL connection closed");
                }
            });
            Ok(client)
        }
        TlsMode::Preferred | TlsMode::Required => {
            let tls = build_pg_tls(config, local_port)?;
            let fut = pg_cfg.connect(tls);
            let (client, connection) = tokio::time::timeout(timeout_dur, fut)
                .await
                .map_err(|_| {
                    AppError::Driver(format!(
                        "PostgreSQL connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))
                })?
                .map_err(|e| AppError::Driver(format!("PostgreSQL TLS connect failed: {e}")))?;
            tokio::spawn(async move {
                if let Err(err) = connection.await {
                    tracing::debug!(error = %err, "PostgreSQL TLS connection closed");
                }
            });
            Ok(client)
        }
    }
}

pub async fn cancel_with_token(
    cancel_token: &tokio_postgres::CancelToken,
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<(), AppError> {
    match config.options.tls_mode {
        TlsMode::Disabled => cancel_token
            .cancel_query(NoTls)
            .await
            .map_err(|e| AppError::Driver(format!("Failed to cancel PostgreSQL query: {e}"))),
        TlsMode::Preferred | TlsMode::Required => {
            let tls = build_pg_tls(config, local_port)?;
            cancel_token
                .cancel_query(tls)
                .await
                .map_err(|e| AppError::Driver(format!("Failed to cancel PostgreSQL query: {e}")))
        }
    }
}

#[derive(Clone)]
pub struct PostgresHandle {
    pub config: Arc<ConnectionConfig>,
    pub local_port: Option<u16>,
    pub default_db: String,
    clients: Arc<RwLock<HashMap<String, Arc<Client>>>>,
}

impl PostgresHandle {
    pub fn resolve_db<'a>(&'a self, database: Option<&'a str>) -> &'a str {
        database
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.default_db)
    }

    pub async fn connect_dedicated(&self, database: Option<&str>) -> Result<Client, AppError> {
        let db = self.resolve_db(database);
        connect_raw_client(&self.config, db, self.local_port).await
    }

    pub async fn get_client(&self, database: Option<&str>) -> Result<Arc<Client>, AppError> {
        let db = self.resolve_db(database).to_string();
        {
            let guard = self.clients.read().await;
            if let Some(c) = guard.get(&db) {
                if !c.is_closed() {
                    return Ok(c.clone());
                }
            }
        }
        let fresh = Arc::new(connect_raw_client(&self.config, &db, self.local_port).await?);
        let mut guard = self.clients.write().await;
        guard.insert(db, fresh.clone());
        Ok(fresh)
    }

    pub async fn evict_client(&self, database: &str) {
        let mut guard = self.clients.write().await;
        guard.remove(database);
    }

    pub async fn disconnect_all(&self) {
        let mut guard = self.clients.write().await;
        guard.clear();
    }
}

pub async fn connect(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<(PostgresHandle, PingResult), AppError> {
    let started = Instant::now();
    let explicit_db = config
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (default_db, client) = if let Some(db) = explicit_db {
        (
            db.to_string(),
            connect_raw_client(config, db, local_port).await?,
        )
    } else {
        match connect_raw_client(config, "postgres", local_port).await {
            Ok(c) => ("postgres".to_string(), c),
            Err(first_err) => {
                let user_db = config.username.trim();
                if !user_db.is_empty() && user_db != "postgres" {
                    match connect_raw_client(config, user_db, local_port).await {
                        Ok(c) => (user_db.to_string(), c),
                        Err(_) => return Err(first_err),
                    }
                } else {
                    return Err(first_err);
                }
            }
        }
    };

    let version: String = client
        .query_one("SELECT version()", &[])
        .await
        .map(|row| row.get::<_, String>(0))
        .unwrap_or_else(|_| "PostgreSQL".into());

    let short_version = version
        .split(" on ")
        .next()
        .unwrap_or(&version)
        .trim()
        .to_string();

    let mut clients = HashMap::new();
    clients.insert(default_db.clone(), Arc::new(client));

    Ok((
        PostgresHandle {
            config: Arc::new(config.clone()),
            local_port,
            default_db,
            clients: Arc::new(RwLock::new(clients)),
        },
        PingResult {
            server_version: short_version,
            latency_ms: started.elapsed().as_millis() as u64,
        },
    ))
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let tunnel = crate::driver::tunnel::start_forwarder(config).await?;
    let local_port = tunnel.as_ref().map(|h| h.local_port);
    let res = connect(config, local_port).await;
    match res {
        Ok((handle, ping)) => {
            handle.disconnect_all().await;
            if let Some(t) = tunnel {
                t.shutdown().await;
            }
            Ok(ping)
        }
        Err(err) => {
            if let Some(t) = tunnel {
                let t_err = t.last_error().await;
                t.shutdown().await;
                if let Some(te) = t_err {
                    return Err(AppError::Driver(format!("{te} (underlying: {err})")));
                }
            }
            Err(err)
        }
    }
}

/// Decodes PostgreSQL binary wire-format `NUMERIC` (base-10000 digits) to an exact decimal string.
pub fn decode_pg_numeric(raw: &[u8]) -> Result<String, AppError> {
    if raw.len() < 8 {
        return Err(AppError::Driver("Invalid PostgreSQL NUMERIC payload".into()));
    }
    let ndigits = u16::from_be_bytes([raw[0], raw[1]]) as usize;
    let weight = i16::from_be_bytes([raw[2], raw[3]]) as i32;
    let sign = u16::from_be_bytes([raw[4], raw[5]]);
    let dscale = u16::from_be_bytes([raw[6], raw[7]]) as usize;

    match sign {
        0xC000 => return Ok("NaN".into()),
        0xD000 => return Ok("Infinity".into()),
        0xF000 => return Ok("-Infinity".into()),
        0x0000 | 0x4000 => {}
        _ => return Err(AppError::Driver(format!("Unknown NUMERIC sign: {sign:#x}"))),
    }

    if raw.len() < 8 + ndigits * 2 {
        return Err(AppError::Driver(
            "Truncated PostgreSQL NUMERIC digits".into(),
        ));
    }

    let mut digits = Vec::with_capacity(ndigits);
    for i in 0..ndigits {
        let off = 8 + i * 2;
        digits.push(u16::from_be_bytes([raw[off], raw[off + 1]]));
    }

    let mut out = String::new();
    if sign == 0x4000 && !digits.is_empty() {
        out.push('-');
    }

    // Integer part
    if weight < 0 || digits.is_empty() {
        out.push('0');
    } else {
        for i in 0..=(weight as usize) {
            let d = digits.get(i).copied().unwrap_or(0);
            if i == 0 {
                out.push_str(&d.to_string());
            } else {
                out.push_str(&format!("{d:04}"));
            }
        }
    }

    // Fractional part
    if dscale > 0 {
        out.push('.');
        let mut frac = String::with_capacity(dscale + 4);
        let first_frac_idx = weight + 1;
        let mut idx = first_frac_idx;
        while frac.len() < dscale {
            if idx < 0 {
                frac.push_str("0000");
            } else {
                let d = digits.get(idx as usize).copied().unwrap_or(0);
                frac.push_str(&format!("{d:04}"));
            }
            idx += 1;
        }
        frac.truncate(dscale);
        out.push_str(&frac);
    }

    Ok(out)
}

fn format_bytes_preview(bytes: &[u8]) -> String {
    if bytes.len() <= MAX_BYTES_PREVIEW {
        format!("0x{}", hex::encode(bytes))
    } else {
        format!(
            "0x{}… ({} bytes)",
            hex::encode(&bytes[..MAX_BYTES_PREVIEW]),
            bytes.len()
        )
    }
}

/// Decodes any PostgreSQL column type safely into `CellValue`.
pub struct PgAnyValue(pub CellValue);

impl<'a> FromSql<'a> for PgAnyValue {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        let cell = match *ty {
            Type::BOOL => CellValue::Bool(raw.first().copied().unwrap_or(0) != 0),
            Type::INT2 => {
                let v = i16::from_sql(ty, raw)?;
                CellValue::Int(v.to_string())
            }
            Type::INT4 => {
                let v = i32::from_sql(ty, raw)?;
                CellValue::Int(v.to_string())
            }
            Type::INT8 => {
                let v = i64::from_sql(ty, raw)?;
                CellValue::Int(v.to_string())
            }
            Type::OID => {
                let v = u32::from_sql(ty, raw)?;
                CellValue::Int(v.to_string())
            }
            Type::FLOAT4 => {
                let v = f32::from_sql(ty, raw)? as f64;
                if v.is_finite() {
                    CellValue::Float(v)
                } else {
                    CellValue::Text(v.to_string())
                }
            }
            Type::FLOAT8 => {
                let v = f64::from_sql(ty, raw)?;
                if v.is_finite() {
                    CellValue::Float(v)
                } else {
                    CellValue::Text(v.to_string())
                }
            }
            Type::NUMERIC => {
                let s = decode_pg_numeric(raw).map_err(|e| e.to_string())?;
                CellValue::Decimal(s)
            }
            Type::JSON => CellValue::Json(String::from_utf8_lossy(raw).into_owned()),
            Type::JSONB => {
                let payload = if raw.first() == Some(&1) {
                    &raw[1..]
                } else {
                    raw
                };
                CellValue::Json(String::from_utf8_lossy(payload).into_owned())
            }
            Type::UUID => {
                let u = uuid::Uuid::from_sql(ty, raw)?;
                CellValue::Text(u.to_string())
            }
            Type::DATE => {
                let d = chrono::NaiveDate::from_sql(ty, raw)?;
                CellValue::DateTime(d.format("%Y-%m-%d").to_string())
            }
            Type::TIME => {
                let t = chrono::NaiveTime::from_sql(ty, raw)?;
                CellValue::DateTime(t.format("%H:%M:%S%.f").to_string())
            }
            Type::TIMESTAMP => {
                let ts = chrono::NaiveDateTime::from_sql(ty, raw)?;
                CellValue::DateTime(ts.format("%Y-%m-%d %H:%M:%S%.f").to_string())
            }
            Type::TIMESTAMPTZ => {
                let ts = chrono::DateTime::<chrono::Utc>::from_sql(ty, raw)?;
                CellValue::DateTime(ts.to_rfc3339())
            }
            Type::BYTEA => CellValue::Bytes(format_bytes_preview(raw)),
            Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::CHAR | Type::XML => {
                CellValue::Text(String::from_utf8_lossy(raw).into_owned())
            }
            _ => match std::str::from_utf8(raw) {
                Ok(s) => CellValue::Text(s.to_string()),
                Err(_) => CellValue::Bytes(format_bytes_preview(raw)),
            },
        };
        Ok(PgAnyValue(cell))
    }

    fn from_sql_null(_ty: &Type) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(PgAnyValue(CellValue::Null))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// Decodes any PostgreSQL column type into a full-precision `ExportVal`.
pub struct PgExportValue(pub ExportVal);

impl<'a> FromSql<'a> for PgExportValue {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        let val = match *ty {
            Type::BOOL => ExportVal::Text(if raw.first().copied().unwrap_or(0) != 0 {
                "true".into()
            } else {
                "false".into()
            }),
            Type::INT2 => ExportVal::Int(i16::from_sql(ty, raw)?.to_string()),
            Type::INT4 => ExportVal::Int(i32::from_sql(ty, raw)?.to_string()),
            Type::INT8 => ExportVal::Int(i64::from_sql(ty, raw)?.to_string()),
            Type::OID => ExportVal::Int(u32::from_sql(ty, raw)?.to_string()),
            Type::FLOAT4 => ExportVal::Float(f32::from_sql(ty, raw)? as f64),
            Type::FLOAT8 => ExportVal::Float(f64::from_sql(ty, raw)?),
            Type::NUMERIC => ExportVal::Decimal(decode_pg_numeric(raw).map_err(|e| e.to_string())?),
            Type::JSON => ExportVal::Text(String::from_utf8_lossy(raw).into_owned()),
            Type::JSONB => {
                let payload = if raw.first() == Some(&1) {
                    &raw[1..]
                } else {
                    raw
                };
                ExportVal::Text(String::from_utf8_lossy(payload).into_owned())
            }
            Type::UUID => ExportVal::Text(uuid::Uuid::from_sql(ty, raw)?.to_string()),
            Type::DATE => ExportVal::DateTime(
                chrono::NaiveDate::from_sql(ty, raw)?
                    .format("%Y-%m-%d")
                    .to_string(),
            ),
            Type::TIME => ExportVal::DateTime(
                chrono::NaiveTime::from_sql(ty, raw)?
                    .format("%H:%M:%S%.f")
                    .to_string(),
            ),
            Type::TIMESTAMP => ExportVal::DateTime(
                chrono::NaiveDateTime::from_sql(ty, raw)?
                    .format("%Y-%m-%d %H:%M:%S%.f")
                    .to_string(),
            ),
            Type::TIMESTAMPTZ => ExportVal::DateTime(
                chrono::DateTime::<chrono::Utc>::from_sql(ty, raw)?.to_rfc3339(),
            ),
            Type::BYTEA => ExportVal::Binary(raw.to_vec()),
            _ => match std::str::from_utf8(raw) {
                Ok(s) => ExportVal::Text(s.to_string()),
                Err(_) => ExportVal::Binary(raw.to_vec()),
            },
        };
        Ok(PgExportValue(val))
    }

    fn from_sql_null(_ty: &Type) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(PgExportValue(ExportVal::Null))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

pub fn normalize_schema(schema: Option<&str>) -> &str {
    schema
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("public")
}

pub fn quote_pg_table(schema: Option<&str>, table: &str) -> Result<String, AppError> {
    let s = quote_double_ident(normalize_schema(schema))?;
    let t = quote_double_ident(table)?;
    Ok(format!("{s}.{t}"))
}

pub async fn list_databases(handle: &PostgresHandle) -> Result<Vec<String>, AppError> {
    let client = handle.get_client(None).await?;
    let rows = client
        .query(
            "SELECT datname FROM pg_database \
             WHERE datistemplate = false AND datallowconn = true \
             ORDER BY datname",
            &[],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list PostgreSQL databases: {e}")))?;
    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

pub async fn list_schemas(handle: &PostgresHandle, database: &str) -> Result<Vec<String>, AppError> {
    let client = handle.get_client(Some(database)).await?;
    let rows = client
        .query(
            "SELECT schema_name FROM information_schema.schemata \
             WHERE schema_name NOT IN ('pg_catalog', 'information_schema') \
               AND schema_name NOT LIKE 'pg_toast%' \
               AND schema_name NOT LIKE 'pg_temp%' \
             ORDER BY CASE WHEN schema_name = 'public' THEN 0 ELSE 1 END, schema_name",
            &[],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list PostgreSQL schemas: {e}")))?;
    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

pub(crate) fn is_protected_pg_db(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "postgres" | "template0" | "template1"
    )
}

pub(crate) fn is_protected_pg_schema(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "public" || lower == "information_schema" || lower.starts_with("pg_")
}

fn validate_pg_ident_name(name: &str, label: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(format!("{label} cannot be empty")));
    }
    if trimmed.chars().count() > 63 {
        return Err(AppError::InvalidInput(format!(
            "{label} cannot exceed 63 characters"
        )));
    }
    if trimmed.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(AppError::InvalidInput(format!(
            "{label} contains disallowed control characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_pg_encoding(val: &str) -> Result<String, AppError> {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return Err(AppError::InvalidInput("Invalid PostgreSQL encoding".into()));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(AppError::InvalidInput(
            "Invalid PostgreSQL encoding: only ASCII letters, digits, '_', and '-' are allowed"
                .into(),
        ));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn build_create_database_sql(
    name: &str,
    encoding: Option<&str>,
) -> Result<String, AppError> {
    let db = validate_pg_ident_name(name, "Database name")?;
    let mut sql = format!("CREATE DATABASE {}", quote_double_ident(&db)?);
    if let Some(enc) = encoding.map(str::trim).filter(|s| !s.is_empty()) {
        let valid_enc = validate_pg_encoding(enc)?;
        sql.push_str(&format!(" WITH ENCODING '{valid_enc}'"));
    }
    Ok(sql)
}

pub(crate) fn build_drop_database_sql(name: &str) -> Result<String, AppError> {
    let db = validate_pg_ident_name(name, "Database name")?;
    if is_protected_pg_db(&db) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop system database '{db}'"
        )));
    }
    Ok(format!("DROP DATABASE {}", quote_double_ident(&db)?))
}

pub(crate) fn build_create_schema_sql(schema: &str) -> Result<String, AppError> {
    let sch = validate_pg_ident_name(schema, "Schema name")?;
    if sch.to_ascii_lowercase().starts_with("pg_") {
        return Err(AppError::InvalidInput(format!(
            "Schema name '{sch}' uses reserved 'pg_' prefix"
        )));
    }
    Ok(format!("CREATE SCHEMA {}", quote_double_ident(&sch)?))
}

pub(crate) fn build_drop_schema_sql(schema: &str, cascade: bool) -> Result<String, AppError> {
    let sch = validate_pg_ident_name(schema, "Schema name")?;
    if is_protected_pg_schema(&sch) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop protected schema '{sch}'"
        )));
    }
    let mode = if cascade { "CASCADE" } else { "RESTRICT" };
    Ok(format!("DROP SCHEMA {} {mode}", quote_double_ident(&sch)?))
}

pub async fn create_database(
    handle: &PostgresHandle,
    name: &str,
    encoding: Option<&str>,
) -> Result<(), AppError> {
    let sql = build_create_database_sql(name, encoding)?;
    let client = handle.connect_dedicated(None).await?;
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to create PostgreSQL database: {e}")))?;
    Ok(())
}

pub async fn drop_database(handle: &PostgresHandle, name: &str) -> Result<(), AppError> {
    let trimmed = name.trim();
    let sql = build_drop_database_sql(trimmed)?;
    let admin_db = if !handle.default_db.eq_ignore_ascii_case(trimmed) {
        handle.default_db.as_str()
    } else if !trimmed.eq_ignore_ascii_case("postgres") {
        "postgres"
    } else {
        return Err(AppError::InvalidInput(
            "Cannot drop the active maintenance database".into(),
        ));
    };
    handle.evict_client(trimmed).await;
    let client = handle.connect_dedicated(Some(admin_db)).await?;
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to drop PostgreSQL database: {e}")))?;
    Ok(())
}

pub async fn create_schema(
    handle: &PostgresHandle,
    database: &str,
    schema: &str,
) -> Result<(), AppError> {
    let sql = build_create_schema_sql(schema)?;
    let client = handle.connect_dedicated(Some(database)).await?;
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to create PostgreSQL schema: {e}")))?;
    Ok(())
}

pub async fn drop_schema(
    handle: &PostgresHandle,
    database: &str,
    schema: &str,
    cascade: bool,
) -> Result<(), AppError> {
    let sql = build_drop_schema_sql(schema, cascade)?;
    let client = handle.connect_dedicated(Some(database)).await?;
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| AppError::Driver(format!("Failed to drop PostgreSQL schema: {e}")))?;
    Ok(())
}

pub async fn list_database_objects(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
) -> Result<DatabaseObjects, AppError> {
    let client = handle.get_client(Some(database)).await?;
    let sch = normalize_schema(schema);

    let obj_rows = client
        .query(
            "SELECT c.relname, c.relkind::text, \
                    CASE WHEN c.reltuples >= 0 THEN c.reltuples::bigint::text ELSE NULL END, \
                    obj_description(c.oid, 'pg_class') \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') \
             ORDER BY c.relname",
            &[&sch],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list PostgreSQL objects: {e}")))?;

    let mut tables = Vec::new();
    let mut views = Vec::new();
    for r in obj_rows {
        let name: String = r.get(0);
        let relkind: String = r.get(1);
        let rows_est: Option<String> = r.get(2);
        let comment: Option<String> = r.get(3);
        match relkind.as_str() {
            "r" | "p" => tables.push(TableInfo {
                name,
                table_type: if relkind == "p" {
                    "PARTITIONED TABLE".into()
                } else {
                    "BASE TABLE".into()
                },
                engine: Some("heap".into()),
                table_rows: rows_est,
                comment,
            }),
            "v" | "m" => views.push(TableInfo {
                name,
                table_type: if relkind == "m" {
                    "MATERIALIZED VIEW".into()
                } else {
                    "VIEW".into()
                },
                engine: None,
                table_rows: None,
                comment,
            }),
            _ => {}
        }
    }

    let routine_rows = client
        .query(
            "SELECT p.proname, CASE WHEN p.prokind = 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END \
             FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
             ORDER BY p.proname",
            &[&sch],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list PostgreSQL routines: {e}")))?;

    let mut routines: Vec<RoutineInfo> = routine_rows
        .into_iter()
        .map(|r| RoutineInfo {
            name: r.get(0),
            routine_type: r.get(1),
        })
        .collect();

    let trigger_rows = client
        .query(
            "SELECT DISTINCT t.tgname \
             FROM pg_trigger t \
             JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND NOT t.tgisinternal \
             ORDER BY t.tgname",
            &[&sch],
        )
        .await
        .unwrap_or_default();

    for r in trigger_rows {
        routines.push(RoutineInfo {
            name: r.get(0),
            routine_type: "TRIGGER".into(),
        });
    }

    Ok(DatabaseObjects {
        tables,
        views,
        routines,
    })
}

pub async fn list_table_columns_on_client(
    client: &Client,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let sch = normalize_schema(schema);
    let rows = client
        .query(
            "SELECT \
                a.attname AS name, \
                t.typname AS data_type, \
                format_type(a.atttypid, a.atttypmod) AS column_type, \
                NOT a.attnotnull AS nullable, \
                EXISTS ( \
                    SELECT 1 FROM pg_constraint con \
                    WHERE con.conrelid = c.oid AND con.contype = 'p' AND a.attnum = ANY(con.conkey) \
                ) AS is_pk, \
                pg_get_expr(ad.adbin, ad.adrelid) AS default_value, \
                a.attidentity::text AS identity_kind, \
                COALESCE(col_description(c.oid, a.attnum), '') AS comment \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
             WHERE n.nspname = $1 AND c.relname = $2 \
               AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list PostgreSQL columns: {e}")))?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let default_value: Option<String> = r.get(5);
            let identity_kind: String = r.get(6);
            let is_pk: bool = r.get(4);
            let is_serial = default_value
                .as_deref()
                .map(|d| d.starts_with("nextval("))
                .unwrap_or(false);
            let is_identity = identity_kind == "a" || identity_kind == "d";
            ColumnInfo {
                name: r.get(0),
                data_type: r.get(1),
                column_type: r.get(2),
                nullable: r.get(3),
                column_key: if is_pk { "PRI".into() } else { String::new() },
                default_value,
                extra: if is_identity || is_serial {
                    "auto_increment".into()
                } else {
                    String::new()
                },
                comment: r.get(7),
            }
        })
        .collect())
}

pub async fn list_table_columns(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let client = handle.get_client(Some(database)).await?;
    list_table_columns_on_client(&client, schema, table).await
}

async fn list_primary_keys_on_client(
    client: &Client,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<String>, AppError> {
    let sch = normalize_schema(schema);
    let rows = client
        .query(
            "SELECT a.attname \
             FROM pg_constraint con \
             JOIN pg_class c ON c.oid = con.conrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN unnest(con.conkey) WITH ORDINALITY AS k(attnum, ord) ON true \
             JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum \
             WHERE n.nspname = $1 AND c.relname = $2 AND con.contype = 'p' \
             ORDER BY k.ord",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list primary keys: {e}")))?;
    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

pub async fn list_table_indexes(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<IndexInfo>, AppError> {
    let client = handle.get_client(Some(database)).await?;
    let sch = normalize_schema(schema);
    let rows = client
        .query(
            "SELECT \
                ic.relname AS index_name, \
                ix.indisunique AS is_unique, \
                am.amname AS index_type, \
                ARRAY( \
                    SELECT a.attname \
                    FROM unnest(ix.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
                    LEFT JOIN pg_attribute a ON a.attrelid = tc.oid AND a.attnum = k.attnum \
                    WHERE k.attnum > 0 \
                    ORDER BY k.ord \
                ) AS columns \
             FROM pg_index ix \
             JOIN pg_class tc ON tc.oid = ix.indrelid \
             JOIN pg_class ic ON ic.oid = ix.indexrelid \
             JOIN pg_namespace n ON n.oid = tc.relnamespace \
             JOIN pg_am am ON am.oid = ic.relam \
             WHERE n.nspname = $1 AND tc.relname = $2 \
             ORDER BY ix.indisprimary DESC, ic.relname",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list PostgreSQL indexes: {e}")))?;

    Ok(rows
        .into_iter()
        .map(|r| IndexInfo {
            name: r.get(0),
            non_unique: !r.get::<_, bool>(1),
            index_type: r.get::<_, String>(2).to_ascii_uppercase(),
            columns: r.get::<_, Vec<String>>(3),
        })
        .collect())
}

pub async fn get_table_ddl_on_client(
    client: &Client,
    schema: Option<&str>,
    table: &str,
) -> Result<String, AppError> {
    let sch = normalize_schema(schema);
    let tbl_q = quote_pg_table(Some(sch), table)?;

    let meta = client
        .query_opt(
            "SELECT c.relkind::text, obj_description(c.oid, 'pg_class'), c.oid \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(e.to_string()))?
        .ok_or_else(|| AppError::NotFound(format!("Object not found: {sch}.{table}")))?;

    let relkind: String = meta.get(0);
    let table_comment: Option<String> = meta.get(1);

    if relkind == "v" || relkind == "m" {
        let def: String = client
            .query_one(
                "SELECT pg_get_viewdef(c.oid, true) \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relname = $2",
                &[&sch, &table],
            )
            .await
            .map_err(|e| AppError::Driver(e.to_string()))?
            .get(0);
        let kw = if relkind == "m" {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        return Ok(format!("CREATE {kw} {tbl_q} AS\n{def};"));
    }

    let cols = list_table_columns_on_client(client, Some(sch), table).await?;
    let mut lines = Vec::new();
    for c in &cols {
        let col_q = quote_double_ident(&c.name)?;
        let mut line = format!("  {col_q} {}", c.column_type);
        if let Some(ref d) = c.default_value {
            if !d.is_empty() {
                line.push_str(&format!(" DEFAULT {d}"));
            }
        }
        if !c.nullable {
            line.push_str(" NOT NULL");
        }
        lines.push(line);
    }

    let constraints = client
        .query(
            "SELECT con.conname, pg_get_constraintdef(con.oid) \
             FROM pg_constraint con \
             JOIN pg_class c ON c.oid = con.conrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND con.contype IN ('p', 'u', 'f', 'c') \
             ORDER BY CASE con.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'f' THEN 2 ELSE 3 END, con.conname",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(e.to_string()))?;

    for r in constraints {
        let cname: String = r.get(0);
        let cdef: String = r.get(1);
        lines.push(format!("  CONSTRAINT {} {cdef}", quote_double_ident(&cname)?));
    }

    let mut ddl = format!("CREATE TABLE {tbl_q} (\n{}\n);", lines.join(",\n"));

    let idx_rows = client
        .query(
            "SELECT pg_get_indexdef(ix.indexrelid) \
             FROM pg_index ix \
             JOIN pg_class tc ON tc.oid = ix.indrelid \
             JOIN pg_namespace n ON n.oid = tc.relnamespace \
             WHERE n.nspname = $1 AND tc.relname = $2 \
               AND NOT ix.indisprimary \
               AND NOT EXISTS (SELECT 1 FROM pg_constraint con WHERE con.conindid = ix.indexrelid) \
             ORDER BY ix.indexrelid",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(e.to_string()))?;
    for r in idx_rows {
        let def: String = r.get(0);
        ddl.push_str(&format!("\n{def};"));
    }

    if let Some(cmt) = table_comment.filter(|s| !s.is_empty()) {
        ddl.push_str(&format!(
            "\nCOMMENT ON TABLE {tbl_q} IS '{}';",
            cmt.replace('\'', "''")
        ));
    }
    for c in &cols {
        if !c.comment.is_empty() {
            ddl.push_str(&format!(
                "\nCOMMENT ON COLUMN {tbl_q}.{} IS '{}';",
                quote_double_ident(&c.name)?,
                c.comment.replace('\'', "''")
            ));
        }
    }

    Ok(ddl)
}

pub async fn get_table_ddl(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<String, AppError> {
    let client = handle.get_client(Some(database)).await?;
    get_table_ddl_on_client(&client, schema, table).await
}

pub async fn get_object_definition(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
    object_type: &str,
    name: &str,
) -> Result<String, AppError> {
    let kind = object_type.trim().to_ascii_lowercase();
    let client = handle.get_client(Some(database)).await?;
    let sch = normalize_schema(schema);

    match kind.as_str() {
        "table" => get_table_ddl_on_client(&client, Some(sch), name).await,
        "view" => {
            let tbl_q = quote_pg_table(Some(sch), name)?;
            let row = client
                .query_opt(
                    "SELECT c.relkind::text, pg_get_viewdef(c.oid, true) \
                     FROM pg_class c \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('v', 'm')",
                    &[&sch, &name],
                )
                .await
                .map_err(|e| AppError::Driver(format!("Failed to read view definition: {e}")))?
                .ok_or_else(|| AppError::NotFound(format!("View not found: {sch}.{name}")))?;
            let relkind: String = row.get(0);
            let def: String = row.get(1);
            let body = def.trim().trim_end_matches(';');
            if relkind == "m" {
                Ok(format!(
                    "DROP MATERIALIZED VIEW IF EXISTS {tbl_q};\nCREATE MATERIALIZED VIEW {tbl_q} AS\n{body};"
                ))
            } else {
                Ok(format!("CREATE OR REPLACE VIEW {tbl_q} AS\n{body};"))
            }
        }
        "procedure" | "function" => {
            let prokind = if kind == "procedure" { "p" } else { "f" };
            let rows = client
                .query(
                    "SELECT pg_get_functiondef(p.oid) \
                     FROM pg_proc p \
                     JOIN pg_namespace n ON n.oid = p.pronamespace \
                     WHERE n.nspname = $1 AND p.proname = $2 AND p.prokind::text = $3 \
                     ORDER BY p.oid",
                    &[&sch, &name, &prokind],
                )
                .await
                .map_err(|e| AppError::Driver(format!("Failed to read {kind} definition: {e}")))?;
            if rows.is_empty() {
                return Err(AppError::NotFound(format!(
                    "{kind} not found: {sch}.{name}"
                )));
            }
            let defs: Vec<String> = rows
                .into_iter()
                .map(|r| {
                    let s: String = r.get(0);
                    format!("{};", s.trim().trim_end_matches(';'))
                })
                .collect();
            Ok(defs.join("\n\n"))
        }
        "trigger" => {
            let rows = client
                .query(
                    "SELECT c.relname, pg_get_triggerdef(t.oid, true) \
                     FROM pg_trigger t \
                     JOIN pg_class c ON c.oid = t.tgrelid \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = $1 AND t.tgname = $2 AND NOT t.tgisinternal \
                     ORDER BY c.relname",
                    &[&sch, &name],
                )
                .await
                .map_err(|e| AppError::Driver(format!("Failed to read trigger definition: {e}")))?;
            if rows.is_empty() {
                return Err(AppError::NotFound(format!(
                    "Trigger not found: {sch}.{name}"
                )));
            }
            let name_q = quote_double_ident(name)?;
            let mut scripts = Vec::with_capacity(rows.len());
            for r in rows {
                let tbl: String = r.get(0);
                let def: String = r.get(1);
                let tbl_q = quote_pg_table(Some(sch), &tbl)?;
                let body = def.trim().trim_end_matches(';');
                scripts.push(format!("DROP TRIGGER IF EXISTS {name_q} ON {tbl_q};\n{body};"));
            }
            Ok(scripts.join("\n\n"))
        }
        other => Err(AppError::InvalidInput(format!(
            "Unsupported object type for definition lookup: {other}"
        ))),
    }
}

fn escape_like_value(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn is_safe_cast_type(col_type: &str) -> bool {
    crate::driver::ddl::validate_column_type(col_type).is_ok()
}

pub fn build_pg_filter_clause(
    filters: &[TableFilter],
    col_types: &HashMap<String, String>,
) -> Result<(String, Vec<String>), AppError> {
    if filters.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut clauses = Vec::with_capacity(filters.len());
    let mut params = Vec::new();
    for f in filters {
        let col = quote_double_ident(&f.column)?;
        let cast_suffix = col_types
            .get(&f.column)
            .filter(|t| is_safe_cast_type(t))
            .map(|t| format!("::{t}"));

        match f.op {
            FilterOp::IsNull => clauses.push(format!("{col} IS NULL")),
            FilterOp::IsNotNull => clauses.push(format!("{col} IS NOT NULL")),
            FilterOp::Eq | FilterOp::Neq | FilterOp::Gt | FilterOp::Gte | FilterOp::Lt | FilterOp::Lte => {
                let op = match f.op {
                    FilterOp::Eq => "=",
                    FilterOp::Neq => "<>",
                    FilterOp::Gt => ">",
                    FilterOp::Gte => ">=",
                    FilterOp::Lt => "<",
                    FilterOp::Lte => "<=",
                    _ => unreachable!(),
                };
                params.push(f.value.clone().unwrap_or_default());
                let idx = params.len();
                if let Some(ref cast) = cast_suffix {
                    clauses.push(format!("{col} {op} CAST(${idx}::text AS {})", &cast[2..]));
                } else {
                    clauses.push(format!("{col}::text {op} ${idx}::text"));
                }
            }
            FilterOp::Contains => {
                let escaped = escape_like_value(f.value.as_deref().unwrap_or(""));
                params.push(format!("%{escaped}%"));
                let idx = params.len();
                clauses.push(format!("{col}::text ILIKE ${idx} ESCAPE '\\'"));
            }
            FilterOp::StartsWith => {
                let escaped = escape_like_value(f.value.as_deref().unwrap_or(""));
                params.push(format!("{escaped}%"));
                let idx = params.len();
                clauses.push(format!("{col}::text ILIKE ${idx} ESCAPE '\\'"));
            }
        }
    }
    Ok((format!(" WHERE {}", clauses.join(" AND ")), params))
}

pub fn build_pg_order_clause(sort: Option<&TableSort>) -> Result<String, AppError> {
    let Some(s) = sort else {
        return Ok(String::new());
    };
    let col = quote_double_ident(&s.column)?;
    let dir = match s.direction {
        SortDirection::Asc => "ASC",
        SortDirection::Desc => "DESC",
    };
    Ok(format!(" ORDER BY {col} {dir}"))
}

#[allow(clippy::too_many_arguments)]
pub async fn browse_table(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
    page: u32,
    page_size: u32,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<TablePageResponse, AppError> {
    let client = handle.get_client(Some(database)).await?;
    let sch = normalize_schema(schema).to_string();
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, MAX_PAGE_SIZE);
    let offset = (safe_page as i64 - 1) * safe_size as i64;
    let limit_plus_one = safe_size as i64 + 1;

    let tbl_q = quote_pg_table(Some(&sch), table)?;
    let col_infos = list_table_columns_on_client(&client, Some(&sch), table).await?;
    let col_types: HashMap<String, String> = col_infos
        .iter()
        .map(|c| (c.name.clone(), c.column_type.clone()))
        .collect();
    let pk_cols = list_primary_keys_on_client(&client, Some(&sch), table)
        .await
        .unwrap_or_default();

    let (where_sql, filter_params) = build_pg_filter_clause(filters, &col_types)?;
    let order_sql = build_pg_order_clause(sort)?;

    let count_sql = format!("SELECT COUNT(*)::text FROM {tbl_q}{where_sql}");
    let filter_refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = filter_params
        .iter()
        .map(|s| s as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect();
    let total_rows: Option<String> = client
        .query_one(&count_sql, &filter_refs)
        .await
        .ok()
        .and_then(|r| r.get::<_, Option<String>>(0));

    let lim_idx = filter_params.len() + 1;
    let off_idx = filter_params.len() + 2;
    let data_sql =
        format!("SELECT * FROM {tbl_q}{where_sql}{order_sql} LIMIT ${lim_idx} OFFSET ${off_idx}");

    let mut all_params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = filter_refs;
    all_params.push(&limit_plus_one);
    all_params.push(&offset);

    let started = Instant::now();
    let raw_rows = client
        .query(&data_sql, &all_params)
        .await
        .map_err(|e| AppError::Driver(format!("PostgreSQL browse query failed: {e}")))?;

    let has_more = raw_rows.len() > safe_size as usize;
    let columns = if let Some(first) = raw_rows.first() {
        first
            .columns()
            .iter()
            .map(|c| ColumnMeta {
                name: c.name().to_string(),
                data_type: c.type_().name().to_string(),
                nullable: true,
                table: table.to_string(),
            })
            .collect()
    } else {
        col_infos
            .iter()
            .map(|c| ColumnMeta {
                name: c.name.clone(),
                data_type: c.data_type.clone(),
                nullable: c.nullable,
                table: table.to_string(),
            })
            .collect()
    };

    let mut rows = Vec::with_capacity(raw_rows.len().min(safe_size as usize));
    for r in raw_rows.into_iter().take(safe_size as usize) {
        let mut cells = Vec::with_capacity(r.len());
        for idx in 0..r.len() {
            let v: PgAnyValue = r
                .try_get(idx)
                .map_err(|e| AppError::Driver(format!("Failed to decode PG column {idx}: {e}")))?;
            cells.push(v.0);
        }
        rows.push(cells);
    }

    Ok(TablePageResponse {
        database: database.to_string(),
        schema: Some(sch),
        table: table.to_string(),
        page: safe_page,
        page_size: safe_size,
        has_more,
        total_rows,
        primary_key_columns: pk_cols,
        result: QueryResultSet {
            statement_index: 0,
            columns,
            rows,
            affected_rows: 0,
            last_insert_id: None,
            duration_ms: started.elapsed().as_millis() as u64,
            truncated: false,
        },
    })
}

fn format_sql_literal(v: &ColumnValueInput) -> String {
    if v.is_null {
        "NULL".into()
    } else {
        let s = v.value.as_deref().unwrap_or("");
        format!("'{}'", s.replace('\'', "''"))
    }
}

pub fn preview_mutations_sql(
    schema: Option<&str>,
    table: &str,
    mutations: &[TableMutation],
) -> Result<Vec<String>, AppError> {
    let tbl_q = quote_pg_table(schema, table)?;
    let mut out = Vec::with_capacity(mutations.len());

    for m in mutations {
        match m {
            TableMutation::Insert { values } => {
                if values.is_empty() {
                    out.push(format!("INSERT INTO {tbl_q} DEFAULT VALUES;"));
                } else {
                    let cols = values
                        .iter()
                        .map(|v| quote_double_ident(&v.column))
                        .collect::<Result<Vec<_>, _>>()?;
                    let vals: Vec<String> = values.iter().map(format_sql_literal).collect();
                    out.push(format!(
                        "INSERT INTO {tbl_q} ({}) VALUES ({});",
                        cols.join(", "),
                        vals.join(", ")
                    ));
                }
            }
            TableMutation::Update { pk, changes } => {
                let sets = changes
                    .iter()
                    .map(|c| {
                        Ok(format!(
                            "{} = {}",
                            quote_double_ident(&c.column)?,
                            format_sql_literal(c)
                        ))
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                let wheres = pk
                    .iter()
                    .map(|p| {
                        let col = quote_double_ident(&p.column)?;
                        if p.is_null {
                            Ok(format!("{col} IS NULL"))
                        } else {
                            Ok(format!("{col} = {}", format_sql_literal(p)))
                        }
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                out.push(format!(
                    "UPDATE {tbl_q} SET {} WHERE {};",
                    sets.join(", "),
                    wheres.join(" AND ")
                ));
            }
            TableMutation::Delete { pk } => {
                let wheres = pk
                    .iter()
                    .map(|p| {
                        let col = quote_double_ident(&p.column)?;
                        if p.is_null {
                            Ok(format!("{col} IS NULL"))
                        } else {
                            Ok(format!("{col} = {}", format_sql_literal(p)))
                        }
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                out.push(format!("DELETE FROM {tbl_q} WHERE {};", wheres.join(" AND ")));
            }
        }
    }
    Ok(out)
}

fn pg_param_expr(idx: usize, col: &str, col_types: &HashMap<String, String>) -> String {
    match col_types.get(col).filter(|t| is_safe_cast_type(t)) {
        Some(t) => format!("CAST(${idx}::text AS {t})"),
        None => format!("${idx}::text"),
    }
}

pub async fn apply_mutations(
    handle: &PostgresHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
    table: &str,
    mutations: &[TableMutation],
) -> Result<MutationResult, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; mutations are blocked".into(),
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

    let mut client = handle.connect_dedicated(Some(database)).await?;
    let sch = normalize_schema(schema);
    let tbl_q = quote_pg_table(Some(sch), table)?;
    let col_infos = list_table_columns_on_client(&client, Some(sch), table).await?;
    let col_types: HashMap<String, String> = col_infos
        .into_iter()
        .map(|c| (c.name, c.column_type))
        .collect();

    let started = Instant::now();
    let tx = client
        .transaction()
        .await
        .map_err(|e| AppError::Driver(format!("Failed to start PG transaction: {e}")))?;

    let mut inserted = 0usize;
    let mut updated = 0usize;
    let mut deleted = 0usize;

    for m in mutations {
        match m {
            TableMutation::Insert { values } => {
                if values.is_empty() {
                    tx.execute(&format!("INSERT INTO {tbl_q} DEFAULT VALUES"), &[])
                        .await
                        .map_err(|e| AppError::Driver(format!("PG insert failed: {e}")))?;
                } else {
                    let mut cols = Vec::with_capacity(values.len());
                    let mut exprs = Vec::with_capacity(values.len());
                    let mut owned: Vec<Option<String>> = Vec::with_capacity(values.len());
                    for v in values {
                        cols.push(quote_double_ident(&v.column)?);
                        owned.push(if v.is_null {
                            None
                        } else {
                            Some(v.value.clone().unwrap_or_default())
                        });
                        exprs.push(pg_param_expr(owned.len(), &v.column, &col_types));
                    }
                    let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = owned
                        .iter()
                        .map(|o| o as &(dyn tokio_postgres::types::ToSql + Sync))
                        .collect();
                    let sql = format!(
                        "INSERT INTO {tbl_q} ({}) VALUES ({})",
                        cols.join(", "),
                        exprs.join(", ")
                    );
                    tx.execute(&sql, &params)
                        .await
                        .map_err(|e| AppError::Driver(format!("PG insert failed: {e}")))?;
                }
                inserted += 1;
            }
            TableMutation::Update { pk, changes } => {
                if changes.is_empty() {
                    continue;
                }
                if pk.is_empty() {
                    return Err(AppError::InvalidInput(
                        "Primary key values are required for update".into(),
                    ));
                }
                let mut sets = Vec::with_capacity(changes.len());
                let mut owned: Vec<Option<String>> = Vec::new();
                for c in changes {
                    owned.push(if c.is_null {
                        None
                    } else {
                        Some(c.value.clone().unwrap_or_default())
                    });
                    sets.push(format!(
                        "{} = {}",
                        quote_double_ident(&c.column)?,
                        pg_param_expr(owned.len(), &c.column, &col_types)
                    ));
                }
                let mut wheres = Vec::with_capacity(pk.len());
                for p in pk {
                    let col_q = quote_double_ident(&p.column)?;
                    if p.is_null {
                        wheres.push(format!("{col_q} IS NULL"));
                    } else {
                        owned.push(Some(p.value.clone().unwrap_or_default()));
                        wheres.push(format!(
                            "{col_q} = {}",
                            pg_param_expr(owned.len(), &p.column, &col_types)
                        ));
                    }
                }
                let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = owned
                    .iter()
                    .map(|o| o as &(dyn tokio_postgres::types::ToSql + Sync))
                    .collect();
                let sql = format!(
                    "UPDATE {tbl_q} SET {} WHERE {}",
                    sets.join(", "),
                    wheres.join(" AND ")
                );
                tx.execute(&sql, &params)
                    .await
                    .map_err(|e| AppError::Driver(format!("PG update failed: {e}")))?;
                updated += 1;
            }
            TableMutation::Delete { pk } => {
                if pk.is_empty() {
                    return Err(AppError::InvalidInput(
                        "Primary key values are required for delete".into(),
                    ));
                }
                let mut owned: Vec<Option<String>> = Vec::new();
                let mut wheres = Vec::with_capacity(pk.len());
                for p in pk {
                    let col_q = quote_double_ident(&p.column)?;
                    if p.is_null {
                        wheres.push(format!("{col_q} IS NULL"));
                    } else {
                        owned.push(Some(p.value.clone().unwrap_or_default()));
                        wheres.push(format!(
                            "{col_q} = {}",
                            pg_param_expr(owned.len(), &p.column, &col_types)
                        ));
                    }
                }
                let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = owned
                    .iter()
                    .map(|o| o as &(dyn tokio_postgres::types::ToSql + Sync))
                    .collect();
                let sql = format!("DELETE FROM {tbl_q} WHERE {}", wheres.join(" AND "));
                tx.execute(&sql, &params)
                    .await
                    .map_err(|e| AppError::Driver(format!("PG delete failed: {e}")))?;
                deleted += 1;
            }
        }
    }

    tx.commit()
        .await
        .map_err(|e| AppError::Driver(format!("Failed to commit PG transaction: {e}")))?;

    Ok(MutationResult {
        inserted,
        updated,
        deleted,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn get_table_design(
    handle: &PostgresHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<TableDesignDraft, AppError> {
    let client = handle.get_client(Some(database)).await?;
    let sch = normalize_schema(schema);

    let table_comment: String = client
        .query_opt(
            "SELECT COALESCE(obj_description(c.oid, 'pg_class'), '') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2",
            &[&sch, &table],
        )
        .await
        .ok()
        .flatten()
        .map(|r| r.get(0))
        .unwrap_or_default();

    let col_infos = list_table_columns_on_client(&client, Some(sch), table).await?;
    let columns = col_infos
        .into_iter()
        .map(|c| ColumnDesign {
            original_name: Some(c.name.clone()),
            name: c.name,
            column_type: c.column_type,
            nullable: c.nullable,
            primary_key: c.column_key == "PRI",
            auto_increment: c.extra == "auto_increment",
            default_value: c.default_value,
            comment: c.comment,
        })
        .collect();

    let idx_rows = client
        .query(
            "SELECT ic.relname, ix.indisunique, am.amname, \
                ARRAY( \
                    SELECT a.attname \
                    FROM unnest(ix.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
                    LEFT JOIN pg_attribute a ON a.attrelid = tc.oid AND a.attnum = k.attnum \
                    WHERE k.attnum > 0 \
                    ORDER BY k.ord \
                ) \
             FROM pg_index ix \
             JOIN pg_class tc ON tc.oid = ix.indrelid \
             JOIN pg_class ic ON ic.oid = ix.indexrelid \
             JOIN pg_namespace n ON n.oid = tc.relnamespace \
             JOIN pg_am am ON am.oid = ic.relam \
             WHERE n.nspname = $1 AND tc.relname = $2 AND NOT ix.indisprimary \
             ORDER BY ic.relname",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(e.to_string()))?;

    let indexes = idx_rows
        .into_iter()
        .map(|r| {
            let name: String = r.get(0);
            IndexDesign {
                original_name: Some(name.clone()),
                name,
                unique: r.get(1),
                index_type: r.get::<_, String>(2).to_ascii_uppercase(),
                columns: r.get(3),
            }
        })
        .collect();

    let fk_rows = client
        .query(
            "SELECT con.conname, \
                    ARRAY(SELECT a.attname FROM unnest(con.conkey) WITH ORDINALITY k(attnum, ord) \
                          JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.attnum ORDER BY k.ord), \
                    rt.relname, \
                    ARRAY(SELECT a.attname FROM unnest(con.confkey) WITH ORDINALITY k(attnum, ord) \
                          JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.attnum ORDER BY k.ord), \
                    con.confdeltype::text, \
                    con.confupdtype::text \
             FROM pg_constraint con \
             JOIN pg_class tc ON tc.oid = con.conrelid \
             JOIN pg_class rt ON rt.oid = con.confrelid \
             JOIN pg_namespace n ON n.oid = tc.relnamespace \
             WHERE n.nspname = $1 AND tc.relname = $2 AND con.contype = 'f' \
             ORDER BY con.conname",
            &[&sch, &table],
        )
        .await
        .map_err(|e| AppError::Driver(e.to_string()))?;

    let map_fk_action = |code: &str| -> String {
        match code {
            "c" => "CASCADE",
            "r" => "RESTRICT",
            "n" => "SET NULL",
            "d" => "SET DEFAULT",
            _ => "NO ACTION",
        }
        .to_string()
    };

    let foreign_keys = fk_rows
        .into_iter()
        .map(|r| {
            let name: String = r.get(0);
            let del_code: String = r.get(4);
            let upd_code: String = r.get(5);
            ForeignKeyDesign {
                original_name: Some(name.clone()),
                name,
                columns: r.get(1),
                ref_table: r.get(2),
                ref_columns: r.get(3),
                on_delete: map_fk_action(&del_code),
                on_update: map_fk_action(&upd_code),
            }
        })
        .collect();

    Ok(TableDesignDraft {
        name: table.to_string(),
        engine: "PostgreSQL".into(),
        charset: "UTF8".into(),
        collation: "default".into(),
        comment: table_comment,
        columns,
        indexes,
        foreign_keys,
    })
}

fn validate_fk_rule(rule: &str) -> Result<&'static str, AppError> {
    match rule.trim().to_ascii_uppercase().as_str() {
        "CASCADE" => Ok("CASCADE"),
        "RESTRICT" => Ok("RESTRICT"),
        "SET NULL" => Ok("SET NULL"),
        "SET DEFAULT" => Ok("SET DEFAULT"),
        "NO ACTION" | "" => Ok("NO ACTION"),
        other => Err(AppError::InvalidInput(format!(
            "Unsupported foreign key rule: {other}"
        ))),
    }
}

fn has_balanced_quotes_and_parens(s: &str) -> bool {
    let mut in_single = false;
    let mut depth: i32 = 0;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                if chars.get(i + 1).copied() == Some('\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
        i += 1;
    }
    !in_single && depth == 0
}

fn format_pg_default_value(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.contains(';')
        || trimmed.contains("--")
        || trimmed.contains("/*")
        || trimmed.contains("*/")
        || trimmed.contains('\0')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
    {
        return Err(AppError::InvalidInput(format!(
            "Invalid default value '{trimmed}': contains disallowed characters"
        )));
    }
    let upper = trimmed.to_ascii_uppercase();
    let is_safe_keyword = matches!(
        upper.as_str(),
        "NULL"
            | "TRUE"
            | "FALSE"
            | "CURRENT_TIMESTAMP"
            | "CURRENT_DATE"
            | "CURRENT_TIME"
            | "NOW()"
            | "GEN_RANDOM_UUID()"
            | "UUID_GENERATE_V4()"
    );
    if is_safe_keyword {
        return Ok(trimmed.to_string());
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if let Ok(n) = trimmed.parse::<f64>() {
            if n.is_finite() {
                return Ok(trimmed.to_string());
            }
        }
    }
    if has_balanced_quotes_and_parens(trimmed) {
        if trimmed.starts_with('\'') && trimmed.ends_with('\'') {
            // Allow single-quoted literal or `'literal'::type` cast with no extra tokens
            let after_quote = &trimmed[1..];
            if let Some(close_idx) = after_quote.find('\'') {
                let tail = after_quote[close_idx + 1..].trim();
                if tail.is_empty()
                    || (tail.starts_with("::")
                        && tail[2..]
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ' ' | '[' | ']' | '.')))
                {
                    return Ok(trimmed.to_string());
                }
            }
        }
        if upper.starts_with("NEXTVAL(") && trimmed.ends_with(')') {
            let inner = &trimmed[8..trimmed.len() - 1];
            if inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.' | '"' | ':' | ' '))
            {
                return Ok(trimmed.to_string());
            }
        }
        if trimmed.starts_with('(') && trimmed.ends_with(')') {
            let inner = &trimmed[1..trimmed.len() - 1];
            if inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.' | ':' | ' ' | '-' | '+' | '*' | '/' | '(' | ')'))
            {
                return Ok(trimmed.to_string());
            }
        }
    }
    Ok(format!("'{}'", trimmed.replace('\'', "''")))
}

fn format_pg_col_def(col: &ColumnDesign) -> Result<String, AppError> {
    let col_q = quote_double_ident(col.name.trim())?;
    let col_type = col.column_type.trim();
    crate::driver::ddl::validate_column_type(col_type)?;
    let lower_type = col_type.to_ascii_lowercase();
    let is_serial = matches!(lower_type.as_str(), "serial" | "bigserial" | "smallserial");

    let mut def = format!("{col_q} {col_type}");
    if col.auto_increment && !is_serial {
        def.push_str(" GENERATED BY DEFAULT AS IDENTITY");
    }
    if !col.nullable || col.primary_key {
        def.push_str(" NOT NULL");
    }
    if let Some(ref dflt) = col.default_value {
        let trimmed = dflt.trim();
        if !trimmed.is_empty() && !col.auto_increment {
            def.push_str(&format!(" DEFAULT {}", format_pg_default_value(trimmed)?));
        }
    }
    Ok(def)
}

pub fn generate_create_table_sql(
    schema: Option<&str>,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if draft.columns.is_empty() {
        return Err(AppError::InvalidInput(
            "Table must have at least one column".into(),
        ));
    }
    let mut seen_cols = BTreeSet::new();
    for col in &draft.columns {
        let key = col.name.trim().to_ascii_lowercase();
        if !seen_cols.insert(key) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate column name: '{}'",
                col.name.trim()
            )));
        }
    }
    let sch = normalize_schema(schema);
    let tbl_q = quote_pg_table(Some(sch), draft.name.trim())?;

    let mut defs = Vec::new();
    for col in &draft.columns {
        defs.push(format_pg_col_def(col)?);
    }

    let pk_cols: Vec<&ColumnDesign> = draft.columns.iter().filter(|c| c.primary_key).collect();
    if !pk_cols.is_empty() {
        let pk_quoted = pk_cols
            .iter()
            .map(|c| quote_double_ident(c.name.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        defs.push(format!("PRIMARY KEY ({})", pk_quoted.join(", ")));
    }

    for fk in &draft.foreign_keys {
        let fk_name = quote_double_ident(fk.name.trim())?;
        let cols = fk
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let ref_tbl = quote_pg_table(Some(sch), fk.ref_table.trim())?;
        let ref_cols = fk
            .ref_columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let on_del = validate_fk_rule(&fk.on_delete)?;
        let on_upd = validate_fk_rule(&fk.on_update)?;
        defs.push(format!(
            "CONSTRAINT {fk_name} FOREIGN KEY ({}) REFERENCES {ref_tbl} ({}) ON DELETE {on_del} ON UPDATE {on_upd}",
            cols.join(", "),
            ref_cols.join(", ")
        ));
    }

    let mut stmts = vec![format!(
        "CREATE TABLE {tbl_q} (\n  {}\n);",
        defs.join(",\n  ")
    )];

    for idx in &draft.indexes {
        if idx.columns.is_empty() {
            continue;
        }
        let idx_q = quote_double_ident(idx.name.trim())?;
        let cols = idx
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let uniq = if idx.unique { "UNIQUE " } else { "" };
        stmts.push(format!(
            "CREATE {uniq}INDEX {idx_q} ON {tbl_q} ({});",
            cols.join(", ")
        ));
    }

    if !draft.comment.trim().is_empty() {
        stmts.push(format!(
            "COMMENT ON TABLE {tbl_q} IS '{}';",
            draft.comment.trim().replace('\'', "''")
        ));
    }
    for col in &draft.columns {
        if !col.comment.trim().is_empty() {
            stmts.push(format!(
                "COMMENT ON COLUMN {tbl_q}.{} IS '{}';",
                quote_double_ident(col.name.trim())?,
                col.comment.trim().replace('\'', "''")
            ));
        }
    }

    Ok(stmts)
}

pub fn generate_alter_table_sql(
    schema: Option<&str>,
    orig: &TableDesignDraft,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    let sch = normalize_schema(schema);
    let mut cur_name = orig.name.trim().to_string();
    let new_name = draft.name.trim().to_string();
    let mut stmts = Vec::new();

    if cur_name != new_name {
        let cur_q = quote_pg_table(Some(sch), &cur_name)?;
        let new_ident = quote_double_ident(&new_name)?;
        stmts.push(format!("ALTER TABLE {cur_q} RENAME TO {new_ident};"));
        cur_name = new_name;
    }

    let tbl_q = quote_pg_table(Some(sch), &cur_name)?;

    let orig_by_name: BTreeMap<&str, &ColumnDesign> = orig
        .columns
        .iter()
        .map(|c| (c.original_name.as_deref().unwrap_or(&c.name), c))
        .collect();
    let kept: BTreeSet<&str> = draft
        .columns
        .iter()
        .filter_map(|c| c.original_name.as_deref())
        .collect();

    for c in &orig.columns {
        let key = c.original_name.as_deref().unwrap_or(&c.name);
        if !kept.contains(key) {
            stmts.push(format!(
                "ALTER TABLE {tbl_q} DROP COLUMN {};",
                quote_double_ident(key)?
            ));
        }
    }

    for next in &draft.columns {
        match next.original_name.as_deref() {
            Some(orig_key) => {
                if let Some(prev) = orig_by_name.get(orig_key) {
                    if orig_key != next.name.trim() {
                        stmts.push(format!(
                            "ALTER TABLE {tbl_q} RENAME COLUMN {} TO {};",
                            quote_double_ident(orig_key)?,
                            quote_double_ident(next.name.trim())?
                        ));
                    }
                    let col_q = quote_double_ident(next.name.trim())?;
                    if !prev
                        .column_type
                        .trim()
                        .eq_ignore_ascii_case(next.column_type.trim())
                    {
                        let t = next.column_type.trim();
                        crate::driver::ddl::validate_column_type(t)?;
                        stmts.push(format!(
                            "ALTER TABLE {tbl_q} ALTER COLUMN {col_q} TYPE {t} USING {col_q}::{t};"
                        ));
                    }
                    if prev.nullable != next.nullable {
                        if next.nullable {
                            stmts.push(format!(
                                "ALTER TABLE {tbl_q} ALTER COLUMN {col_q} DROP NOT NULL;"
                            ));
                        } else {
                            stmts.push(format!(
                                "ALTER TABLE {tbl_q} ALTER COLUMN {col_q} SET NOT NULL;"
                            ));
                        }
                    }
                    let prev_d = prev.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty());
                    let next_d = next.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty());
                    if prev_d != next_d {
                        match next_d {
                            Some(d) => stmts.push(format!(
                                "ALTER TABLE {tbl_q} ALTER COLUMN {col_q} SET DEFAULT {};",
                                format_pg_default_value(d)?
                            )),
                            None => stmts.push(format!(
                                "ALTER TABLE {tbl_q} ALTER COLUMN {col_q} DROP DEFAULT;"
                            )),
                        }
                    }
                    if prev.comment.trim() != next.comment.trim() {
                        let cmt = if next.comment.trim().is_empty() {
                            "NULL".to_string()
                        } else {
                            format!("'{}'", next.comment.trim().replace('\'', "''"))
                        };
                        stmts.push(format!("COMMENT ON COLUMN {tbl_q}.{col_q} IS {cmt};"));
                    }
                }
            }
            None => {
                let col_def = format_pg_col_def(next)?;
                stmts.push(format!("ALTER TABLE {tbl_q} ADD COLUMN {col_def};"));
                if !next.comment.trim().is_empty() {
                    stmts.push(format!(
                        "COMMENT ON COLUMN {tbl_q}.{} IS '{}';",
                        quote_double_ident(next.name.trim())?,
                        next.comment.trim().replace('\'', "''")
                    ));
                }
            }
        }
    }

    if orig.comment.trim() != draft.comment.trim() {
        let cmt = if draft.comment.trim().is_empty() {
            "NULL".to_string()
        } else {
            format!("'{}'", draft.comment.trim().replace('\'', "''"))
        };
        stmts.push(format!("COMMENT ON TABLE {tbl_q} IS {cmt};"));
    }

    // Index diff
    let orig_idx_by_name: BTreeMap<&str, &IndexDesign> = orig
        .indexes
        .iter()
        .map(|i| (i.original_name.as_deref().unwrap_or(&i.name), i))
        .collect();
    let mut kept_idx = BTreeSet::new();
    for idx in &draft.indexes {
        if let Some(on) = idx.original_name.as_deref() {
            if let Some(prev) = orig_idx_by_name.get(on) {
                if prev.name == idx.name && prev.columns == idx.columns && prev.unique == idx.unique
                {
                    kept_idx.insert(on);
                }
            }
        }
    }
    let sch_q = quote_double_ident(sch)?;
    for old_idx in &orig.indexes {
        let key = old_idx.original_name.as_deref().unwrap_or(&old_idx.name);
        if !kept_idx.contains(key) {
            stmts.push(format!(
                "DROP INDEX IF EXISTS {sch_q}.{};",
                quote_double_ident(key)?
            ));
        }
    }
    for new_idx in &draft.indexes {
        if let Some(on) = new_idx.original_name.as_deref() {
            if kept_idx.contains(on) {
                continue;
            }
        }
        if new_idx.columns.is_empty() {
            continue;
        }
        let cols = new_idx
            .columns
            .iter()
            .map(|c| quote_double_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let uniq = if new_idx.unique { "UNIQUE " } else { "" };
        stmts.push(format!(
            "CREATE {uniq}INDEX {} ON {tbl_q} ({});",
            quote_double_ident(new_idx.name.trim())?,
            cols.join(", ")
        ));
    }

    Ok(stmts)
}

pub async fn apply_table_design(
    handle: &PostgresHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
    original: Option<&TableDesignDraft>,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; DDL changes are blocked".into(),
        ));
    }
    let stmts = match original {
        Some(orig) => generate_alter_table_sql(schema, orig, draft)?,
        None => generate_create_table_sql(schema, draft)?,
    };
    if stmts.is_empty() {
        return Ok(stmts);
    }

    let mut client = handle.connect_dedicated(Some(database)).await?;
    let tx = client
        .transaction()
        .await
        .map_err(|e| AppError::Driver(format!("Failed to start DDL transaction: {e}")))?;
    for s in &stmts {
        tx.batch_execute(s)
            .await
            .map_err(|e| AppError::Driver(format!("Failed to execute DDL: {e}")))?;
    }
    tx.commit()
        .await
        .map_err(|e| AppError::Driver(format!("Failed to commit DDL transaction: {e}")))?;

    Ok(stmts)
}

pub async fn table_maintenance(
    handle: &PostgresHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
    table: &str,
    action: &TableMaintenanceAction,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; maintenance operations are blocked".into(),
        ));
    }
    let client = handle.get_client(Some(database)).await?;
    let sch = normalize_schema(schema);
    let tbl_q = quote_pg_table(Some(sch), table)?;

    let sql = match action {
        TableMaintenanceAction::Truncate => {
            let s = format!("TRUNCATE TABLE {tbl_q};");
            client
                .batch_execute(&s)
                .await
                .map_err(|e| AppError::Driver(format!("Truncate failed: {e}")))?;
            s
        }
        TableMaintenanceAction::DropTable => {
            let s = format!("DROP TABLE {tbl_q};");
            client
                .batch_execute(&s)
                .await
                .map_err(|e| AppError::Driver(format!("Drop table failed: {e}")))?;
            s
        }
        TableMaintenanceAction::DropView => {
            let s = format!("DROP VIEW {tbl_q};");
            client
                .batch_execute(&s)
                .await
                .map_err(|e| AppError::Driver(format!("Drop view failed: {e}")))?;
            s
        }
        TableMaintenanceAction::Rename { new_name } => {
            let new_q = quote_double_ident(new_name.trim())?;
            let s = format!("ALTER TABLE {tbl_q} RENAME TO {new_q};");
            client
                .batch_execute(&s)
                .await
                .map_err(|e| AppError::Driver(format!("Rename failed: {e}")))?;
            s
        }
        TableMaintenanceAction::Duplicate {
            new_name,
            with_data,
        } => {
            let new_tbl_q = quote_pg_table(Some(sch), new_name.trim())?;
            let s = if *with_data {
                format!(
                    "CREATE TABLE {new_tbl_q} (LIKE {tbl_q} INCLUDING ALL);\n\
                     INSERT INTO {new_tbl_q} SELECT * FROM {tbl_q};"
                )
            } else {
                format!("CREATE TABLE {new_tbl_q} (LIKE {tbl_q} INCLUDING ALL);")
            };
            client
                .batch_execute(&s)
                .await
                .map_err(|e| AppError::Driver(format!("Duplicate failed: {e}")))?;
            s
        }
    };
    Ok(sql)
}

pub async fn execute_statements<F>(
    handle: &PostgresHandle,
    read_only: bool,
    database: Option<&str>,
    schema: Option<&str>,
    statements: &[String],
    max_rows: Option<usize>,
    on_cancel_token: F,
) -> Result<Vec<QueryResultSet>, AppError>
where
    F: FnOnce(tokio_postgres::CancelToken),
{
    if read_only {
        let lex = crate::driver::sql_split::SqlLexOptions::for_db_type(crate::driver::DbType::Postgres);
        for stmt in statements {
            if !crate::driver::sql_split::is_read_only_statement_with_opts(stmt, lex) {
                return Err(AppError::InvalidInput(format!(
                    "Connection is read-only; statement blocked: {}",
                    stmt.chars().take(60).collect::<String>()
                )));
            }
        }
    }

    let limit = max_rows.unwrap_or(DEFAULT_MAX_ROWS).clamp(1, HARD_MAX_ROWS);
    let client = handle.connect_dedicated(database).await?;
    on_cancel_token(client.cancel_token());

    if let Some(sch) = schema.map(str::trim).filter(|s| !s.is_empty()) {
        let sch_q = quote_double_ident(sch)?;
        client
            .batch_execute(&format!("SET search_path TO {sch_q}, public"))
            .await
            .map_err(|e| AppError::Driver(format!("Failed to set search_path: {e}")))?;
    }

    if read_only {
        client
            .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
            .await
            .map_err(|e| AppError::Driver(format!("Failed to enable read-only mode: {e}")))?;
    }

    let mut results = Vec::with_capacity(statements.len());
    for (idx, sql) in statements.iter().enumerate() {
        let started = Instant::now();
        let msgs = client
            .simple_query(sql)
            .await
            .map_err(|e| AppError::Driver(format!("PostgreSQL query error: {e}")))?;

        let mut columns = Vec::new();
        let mut rows = Vec::new();
        let mut affected_rows = 0u64;
        let mut truncated = false;

        for msg in msgs {
            match msg {
                SimpleQueryMessage::RowDescription(desc) => {
                    columns = desc
                        .iter()
                        .map(|c| ColumnMeta {
                            name: c.name().to_string(),
                            data_type: String::new(),
                            nullable: true,
                            table: String::new(),
                        })
                        .collect();
                }
                SimpleQueryMessage::Row(row) => {
                    if columns.is_empty() {
                        columns = row
                            .columns()
                            .iter()
                            .map(|c| ColumnMeta {
                                name: c.name().to_string(),
                                data_type: String::new(),
                                nullable: true,
                                table: String::new(),
                            })
                            .collect();
                    }
                    if rows.len() >= limit {
                        truncated = true;
                        continue;
                    }
                    let mut cells = Vec::with_capacity(row.len());
                    for c_idx in 0..row.len() {
                        let cell = match row.get(c_idx) {
                            None => CellValue::Null,
                            Some(txt) => CellValue::Text(txt.to_string()),
                        };
                        cells.push(cell);
                    }
                    rows.push(cells);
                }
                SimpleQueryMessage::CommandComplete(count) => {
                    affected_rows = count;
                }
                _ => {}
            }
        }

        results.push(QueryResultSet {
            statement_index: idx,
            columns,
            rows,
            affected_rows,
            last_insert_id: None,
            duration_ms: started.elapsed().as_millis() as u64,
            truncated,
        });
    }

    Ok(results)
}

pub async fn explain_query(
    handle: &PostgresHandle,
    read_only: bool,
    database: Option<&str>,
    schema: Option<&str>,
    sql: &str,
) -> Result<ExplainPlanResponse, AppError> {
    let trimmed = sql.trim().trim_end_matches(';');
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }
    let lex = crate::driver::sql_split::SqlLexOptions::for_db_type(crate::driver::DbType::Postgres);
    if read_only && !crate::driver::sql_split::is_read_only_statement_with_opts(trimmed, lex) {
        return Err(AppError::InvalidInput(
            "Connection is read-only; EXPLAIN blocked for non-read statement".into(),
        ));
    }

    let client = handle.connect_dedicated(database).await?;
    if let Some(sch) = schema.map(str::trim).filter(|s| !s.is_empty()) {
        let sch_q = quote_double_ident(sch)?;
        client
            .batch_execute(&format!("SET search_path TO {sch_q}, public"))
            .await
            .map_err(|e| AppError::Driver(format!("Failed to set search_path: {e}")))?;
    }
    if read_only {
        client
            .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
            .await
            .map_err(|e| AppError::Driver(format!("Failed to enable read-only mode: {e}")))?;
    }

    let started = Instant::now();
    let text_rows = client
        .query(&format!("EXPLAIN (FORMAT TEXT) {trimmed}"), &[])
        .await
        .map_err(|e| AppError::Driver(format!("PostgreSQL EXPLAIN failed: {e}")))?;

    let mut rows = Vec::with_capacity(text_rows.len());
    let mut warnings = Vec::new();
    for r in text_rows {
        let line: String = r.get(0);
        if line.contains("Seq Scan") {
            warnings.push(format!("Sequential scan: {}", line.trim()));
        }
        if line.contains("External Merge") || line.contains("Disk:") {
            warnings.push(format!("Disk sort detected: {}", line.trim()));
        }
        rows.push(vec![CellValue::Text(line)]);
    }

    let json_plan = client
        .query_one(&format!("EXPLAIN (FORMAT JSON) {trimmed}"), &[])
        .await
        .ok()
        .and_then(|r| r.try_get::<_, serde_json::Value>(0).ok())
        .and_then(|v| serde_json::to_string_pretty(&v).ok());

    Ok(ExplainPlanResponse {
        tabular: QueryResultSet {
            statement_index: 0,
            columns: vec![ColumnMeta {
                name: "QUERY PLAN".into(),
                data_type: "text".into(),
                nullable: false,
                table: String::new(),
            }],
            rows,
            affected_rows: 0,
            last_insert_id: None,
            duration_ms: started.elapsed().as_millis() as u64,
            truncated: false,
        },
        json_plan,
        warnings,
    })
}

pub async fn list_processlist(handle: &PostgresHandle) -> Result<Vec<ProcessInfo>, AppError> {
    let client = handle.get_client(None).await?;
    let rows = client
        .query(
            "SELECT \
                pid, \
                COALESCE(usename, ''), \
                COALESCE(host(client_addr), 'local'), \
                datname, \
                COALESCE(state, 'idle'), \
                COALESCE(EXTRACT(EPOCH FROM (clock_timestamp() - COALESCE(query_start, backend_start)))::bigint, 0), \
                wait_event, \
                query \
             FROM pg_stat_activity \
             ORDER BY pid",
            &[],
        )
        .await
        .map_err(|e| AppError::Driver(format!("Failed to list pg_stat_activity: {e}")))?;

    Ok(rows
        .into_iter()
        .map(|r| ProcessInfo {
            id: r.get::<_, i32>(0) as u64,
            user: r.get(1),
            host: r.get(2),
            db: r.get(3),
            command: r.get(4),
            time: r.get(5),
            state: r.get(6),
            info: r.get(7),
        })
        .collect())
}

pub async fn kill_session(
    handle: &PostgresHandle,
    read_only: bool,
    process_id: u64,
    query_only: bool,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; terminating sessions is blocked".into(),
        ));
    }
    let pid = i32::try_from(process_id)
        .map_err(|_| AppError::InvalidInput("Invalid PostgreSQL PID".into()))?;
    let client = handle.get_client(None).await?;
    let sql = if query_only {
        "SELECT pg_cancel_backend($1)"
    } else {
        "SELECT pg_terminate_backend($1)"
    };
    client
        .query_one(sql, &[&pid])
        .await
        .map_err(|e| AppError::Driver(format!("Failed to cancel/terminate backend: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ConnectionOptions, DbType};

    fn make_numeric(ndigits: u16, weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(8 + digits.len() * 2);
        buf.extend_from_slice(&ndigits.to_be_bytes());
        buf.extend_from_slice(&weight.to_be_bytes());
        buf.extend_from_slice(&sign.to_be_bytes());
        buf.extend_from_slice(&dscale.to_be_bytes());
        for d in digits {
            buf.extend_from_slice(&d.to_be_bytes());
        }
        buf
    }

    #[test]
    fn decodes_pg_numeric_accurately() {
        assert_eq!(decode_pg_numeric(&make_numeric(0, 0, 0x0000, 0, &[])).unwrap(), "0");
        assert_eq!(
            decode_pg_numeric(&make_numeric(0, 0, 0x0000, 2, &[])).unwrap(),
            "0.00"
        );
        assert_eq!(
            decode_pg_numeric(&make_numeric(1, -1, 0x4000, 4, &[50])).unwrap(),
            "-0.0050"
        );
        // 12345678901234567890.123456
        assert_eq!(
            decode_pg_numeric(&make_numeric(
                7,
                4,
                0x0000,
                6,
                &[1234, 5678, 9012, 3456, 7890, 1234, 5600]
            ))
            .unwrap(),
            "12345678901234567890.123456"
        );
        // 1000000 (weight = 1, single digit 100)
        assert_eq!(
            decode_pg_numeric(&make_numeric(1, 1, 0x0000, 0, &[100])).unwrap(),
            "1000000"
        );
        assert_eq!(
            decode_pg_numeric(&make_numeric(0, 0, 0xC000, 0, &[])).unwrap(),
            "NaN"
        );
        assert_eq!(
            decode_pg_numeric(&make_numeric(0, 0, 0xD000, 0, &[])).unwrap(),
            "Infinity"
        );
        assert_eq!(
            decode_pg_numeric(&make_numeric(0, 0, 0xF000, 0, &[])).unwrap(),
            "-Infinity"
        );
    }

    #[test]
    fn generates_pg_create_and_alter_ddl() {
        let draft = TableDesignDraft {
            name: "orders".into(),
            engine: "PostgreSQL".into(),
            charset: "UTF8".into(),
            collation: "default".into(),
            comment: "Order records".into(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    column_type: "bigint".into(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: true,
                    default_value: None,
                    comment: "PK".into(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "amount".into(),
                    column_type: "numeric(18,4)".into(),
                    nullable: false,
                    primary_key: false,
                    auto_increment: false,
                    default_value: Some("0".into()),
                    comment: String::new(),
                },
            ],
            indexes: vec![IndexDesign {
                original_name: None,
                name: "idx_orders_amount".into(),
                columns: vec!["amount".into()],
                unique: false,
                index_type: "BTREE".into(),
            }],
            foreign_keys: vec![],
        };
        let create_stmts = generate_create_table_sql(Some("sales"), &draft).unwrap();
        assert!(create_stmts[0].contains("CREATE TABLE \"sales\".\"orders\""));
        assert!(create_stmts[0].contains("GENERATED BY DEFAULT AS IDENTITY"));
        assert!(create_stmts.iter().any(|s| s.contains("COMMENT ON TABLE")));

        let mut altered = draft.clone();
        altered.columns[0].original_name = Some("id".into());
        altered.columns[1].original_name = Some("amount".into());
        altered.columns[1].nullable = true;
        altered.columns.push(ColumnDesign {
            original_name: None,
            name: "status".into(),
            column_type: "text".into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            default_value: Some("'pending'".into()),
            comment: String::new(),
        });
        let alter_stmts = generate_alter_table_sql(Some("sales"), &draft, &altered).unwrap();
        assert!(alter_stmts.iter().any(|s| s.contains("DROP NOT NULL")));
        assert!(alter_stmts.iter().any(|s| s.contains("ADD COLUMN \"status\" text")));
    }

    #[test]
    fn blocks_pg_ddl_injection_and_duplicate_columns() {
        let bad_type = TableDesignDraft {
            name: "t".into(),
            engine: "PostgreSQL".into(),
            charset: "UTF8".into(),
            collation: "default".into(),
            comment: String::new(),
            columns: vec![ColumnDesign {
                original_name: None,
                name: "a".into(),
                column_type: "text; DROP TABLE users--".into(),
                nullable: true,
                primary_key: false,
                auto_increment: false,
                default_value: None,
                comment: String::new(),
            }],
            indexes: vec![],
            foreign_keys: vec![],
        };
        assert!(generate_create_table_sql(Some("public"), &bad_type).is_err());

        let mut bad_default = bad_type.clone();
        bad_default.columns[0].column_type = "text".into();
        bad_default.columns[0].default_value = Some("'x'; DROP TABLE users".into());
        assert!(generate_create_table_sql(Some("public"), &bad_default).is_err());

        let mut dup_cols = bad_type.clone();
        dup_cols.columns[0].column_type = "text".into();
        dup_cols.columns.push(ColumnDesign {
            original_name: None,
            name: "A".into(),
            column_type: "integer".into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            default_value: None,
            comment: String::new(),
        });
        assert!(generate_create_table_sql(Some("public"), &dup_cols).is_err());

        // Safe expressions still pass
        assert_eq!(
            format_pg_default_value("gen_random_uuid()").unwrap(),
            "gen_random_uuid()"
        );
        assert_eq!(format_pg_default_value("pending").unwrap(), "'pending'");
    }

    #[tokio::test]
    #[ignore]
    async fn live_pg_e2e_suite() {
        let host = std::env::var("DBCAT_PG_HOST").expect("DBCAT_PG_HOST not set");
        let port: u16 = std::env::var("DBCAT_PG_PORT")
            .unwrap_or_else(|_| "5432".into())
            .parse()
            .expect("invalid DBCAT_PG_PORT");
        let user = std::env::var("DBCAT_PG_USER").expect("DBCAT_PG_USER not set");
        let pass = std::env::var("DBCAT_PG_PASS").expect("DBCAT_PG_PASS not set");

        let config = ConnectionConfig {
            id: "pg-e2e".into(),
            db_type: DbType::Postgres,
            host,
            port,
            username: user,
            password: Some(pass),
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: ConnectionOptions::default(),
        };

        let (handle, ping) = connect(&config, None).await.expect("PG connect failed");
        println!("Connected: {} ({}ms)", ping.server_version, ping.latency_ms);

        let dbs = list_databases(&handle).await.unwrap();
        assert!(!dbs.is_empty());
        let db = handle.default_db.clone();
        let schemas = list_schemas(&handle, &db).await.unwrap();
        assert!(schemas.iter().any(|s| s == "public"));

        let schema = format!("_dbcat_e2e_{}", uuid::Uuid::new_v4().simple());
        let sch_q = quote_double_ident(&schema).unwrap();
        let client = handle.get_client(Some(&db)).await.unwrap();
        client
            .batch_execute(&format!("CREATE SCHEMA {sch_q}"))
            .await
            .unwrap();

        let test_res = async {
            let draft = TableDesignDraft {
                name: "records".into(),
                engine: "PostgreSQL".into(),
                charset: "UTF8".into(),
                collation: "default".into(),
                comment: "E2E table".into(),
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
                        name: "name".into(),
                        column_type: "text".into(),
                        nullable: false,
                        primary_key: false,
                        auto_increment: false,
                        default_value: None,
                        comment: String::new(),
                    },
                    ColumnDesign {
                        original_name: None,
                        name: "amount".into(),
                        column_type: "numeric(24,6)".into(),
                        nullable: true,
                        primary_key: false,
                        auto_increment: false,
                        default_value: None,
                        comment: String::new(),
                    },
                    ColumnDesign {
                        original_name: None,
                        name: "meta".into(),
                        column_type: "jsonb".into(),
                        nullable: true,
                        primary_key: false,
                        auto_increment: false,
                        default_value: None,
                        comment: String::new(),
                    },
                    ColumnDesign {
                        original_name: None,
                        name: "uid".into(),
                        column_type: "uuid".into(),
                        nullable: true,
                        primary_key: false,
                        auto_increment: false,
                        default_value: None,
                        comment: String::new(),
                    },
                    ColumnDesign {
                        original_name: None,
                        name: "raw_data".into(),
                        column_type: "bytea".into(),
                        nullable: true,
                        primary_key: false,
                        auto_increment: false,
                        default_value: None,
                        comment: String::new(),
                    },
                ],
                indexes: vec![IndexDesign {
                    original_name: None,
                    name: "idx_records_name".into(),
                    columns: vec!["name".into()],
                    unique: false,
                    index_type: "BTREE".into(),
                }],
                foreign_keys: vec![],
            };

            apply_table_design(&handle, false, &db, Some(&schema), None, &draft)
                .await
                .unwrap();

            let objs = list_database_objects(&handle, &db, Some(&schema))
                .await
                .unwrap();
            assert_eq!(objs.tables.len(), 1);

            let cols = list_table_columns(&handle, &db, Some(&schema), "records")
                .await
                .unwrap();
            assert_eq!(cols.len(), 6);
            assert_eq!(cols[0].extra, "auto_increment");

            let idxs = list_table_indexes(&handle, &db, Some(&schema), "records")
                .await
                .unwrap();
            assert!(idxs.iter().any(|i| i.name == "idx_records_name"));

            let ddl = get_table_ddl(&handle, &db, Some(&schema), "records")
                .await
                .unwrap();
            assert!(ddl.contains("CREATE TABLE"));

            // Insert high-precision numeric, JSONB, UUID, BYTEA
            let uid = uuid::Uuid::new_v4().to_string();
            let mut_res = apply_mutations(
                &handle,
                false,
                &db,
                Some(&schema),
                "records",
                &[TableMutation::Insert {
                    values: vec![
                        ColumnValueInput {
                            column: "name".into(),
                            value: Some("Alpha".into()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "amount".into(),
                            value: Some("1234567890123456.123456".into()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "meta".into(),
                            value: Some(r#"{"ok":true}"#.into()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "uid".into(),
                            value: Some(uid.clone()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "raw_data".into(),
                            value: Some("\\xdeadbeef".into()),
                            is_null: false,
                        },
                    ],
                }],
            )
            .await
            .unwrap();
            assert_eq!(mut_res.inserted, 1);

            let page = browse_table(
                &handle,
                &db,
                Some(&schema),
                "records",
                1,
                10,
                &[TableFilter {
                    column: "name".into(),
                    op: FilterOp::Contains,
                    value: Some("alp".into()),
                }],
                Some(&TableSort {
                    column: "id".into(),
                    direction: SortDirection::Desc,
                }),
            )
            .await
            .unwrap();
            assert_eq!(page.result.rows.len(), 1);
            assert_eq!(
                page.result.rows[0][2],
                CellValue::Decimal("1234567890123456.123456".into())
            );
            assert_eq!(page.result.rows[0][4], CellValue::Text(uid));
            assert_eq!(page.result.rows[0][5], CellValue::Bytes("0xdeadbeef".into()));

            // Execute dollar-quoted PL/pgSQL & read-only check
            let exec_res = execute_statements(
                &handle,
                false,
                Some(&db),
                Some(&schema),
                &[
                    "DO $$ BEGIN PERFORM 1; END; $$".into(),
                    "SELECT name, amount FROM records".into(),
                ],
                None,
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(exec_res.len(), 2);
            assert_eq!(exec_res[1].rows.len(), 1);

            assert!(execute_statements(
                &handle,
                true,
                Some(&db),
                Some(&schema),
                &["DELETE FROM records".into()],
                None,
                |_| {},
            )
            .await
            .is_err());

            // EXPLAIN
            let exp = explain_query(
                &handle,
                true,
                Some(&db),
                Some(&schema),
                "SELECT * FROM records",
            )
            .await
            .unwrap();
            assert!(!exp.tabular.rows.is_empty());
            assert!(exp.json_plan.is_some());

            // Processlist
            let procs = list_processlist(&handle).await.unwrap();
            assert!(!procs.is_empty());

            // Maintenance
            table_maintenance(
                &handle,
                false,
                &db,
                Some(&schema),
                "records",
                &TableMaintenanceAction::Duplicate {
                    new_name: "records_copy".into(),
                    with_data: true,
                },
            )
            .await
            .unwrap();
            let copy_page = browse_table(
                &handle,
                &db,
                Some(&schema),
                "records_copy",
                1,
                10,
                &[],
                None,
            )
            .await
            .unwrap();
            assert_eq!(copy_page.total_rows.as_deref(), Some("1"));

            // Transfer round-trip: CSV export -> SQL export -> CSV re-import into records_copy
            let tmp_dir = std::env::temp_dir().join(format!("dbcat_pg_xfer_{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&tmp_dir).unwrap();
            let csv_path = tmp_dir.join("records.csv");
            let sql_path = tmp_dir.join("records.sql");
            let cancel_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let csv_opts = crate::driver::transfer::ExportOptions {
                format: crate::driver::transfer::ExportFormat::Csv,
                csv_delimiter: ",".into(),
                include_header: true,
                csv_bom: false,
                null_string: String::new(),
                include_ddl: true,
                include_data: true,
                drop_table: true,
                disable_fk_checks: false,
                batch_size: 100,
                json_pretty: true,
            };
            let csv_res = crate::driver::transfer_multi::export_table_pg(
                &handle,
                &db,
                Some(&schema),
                "records",
                &[],
                None,
                &csv_opts,
                &csv_path,
                "pg-csv",
                &cancel_flag,
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(csv_res.processed_rows, 1);

            let sql_opts = crate::driver::transfer::ExportOptions {
                format: crate::driver::transfer::ExportFormat::Sql,
                ..csv_opts.clone()
            };
            let sql_res = crate::driver::transfer_multi::export_table_pg(
                &handle,
                &db,
                Some(&schema),
                "records",
                &[],
                None,
                &sql_opts,
                &sql_path,
                "pg-sql",
                &cancel_flag,
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(sql_res.processed_rows, 1);
            let sql_text = std::fs::read_to_string(&sql_path).unwrap();
            assert!(sql_text.contains("CREATE TABLE"));
            assert!(sql_text.contains("INSERT INTO"));

            let preview = crate::driver::transfer::preview_import_file(
                &csv_path,
                crate::driver::transfer::ImportFormat::Csv,
                ",",
                true,
                None,
            )
            .unwrap();
            let mappings: Vec<crate::driver::transfer::ColumnMapping> = preview
                .columns
                .iter()
                .enumerate()
                .filter(|(_, c)| *c != "id")
                .map(|(i, c)| crate::driver::transfer::ColumnMapping {
                    source_index: i,
                    source_name: c.clone(),
                    target_column: c.clone(),
                })
                .collect();
            let imp_res = crate::driver::transfer_multi::import_table_data_pg(
                &handle,
                false,
                &db,
                Some(&schema),
                "records_copy",
                &crate::driver::transfer::ImportTableInput {
                    file_path: csv_path.to_string_lossy().into_owned(),
                    format: crate::driver::transfer::ImportFormat::Csv,
                    csv_delimiter: ",".into(),
                    has_header: true,
                    sheet_name: None,
                    column_mappings: mappings,
                    mode: crate::driver::transfer::ImportMode::Insert,
                    batch_size: 100,
                    empty_as_null: true,
                    truncate_before_import: true,
                    continue_on_error: false,
                },
                "pg-imp",
                &cancel_flag,
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(imp_res.inserted_rows, 1);
            assert_eq!(imp_res.failed_rows, 0);
            let _ = std::fs::remove_dir_all(&tmp_dir);
        }
        .await;

        // Always drop temporary schema
        let _ = client
            .batch_execute(&format!("DROP SCHEMA IF EXISTS {sch_q} CASCADE"))
            .await;
        handle.disconnect_all().await;
        test_res
    }

    #[test]
    fn builds_and_validates_pg_db_and_schema_ddl() {
        assert_eq!(
            build_create_database_sql("analytics", Some("UTF8")).unwrap(),
            "CREATE DATABASE \"analytics\" WITH ENCODING 'UTF8'"
        );
        assert_eq!(
            build_create_database_sql("app\"db", None).unwrap(),
            "CREATE DATABASE \"app\"\"db\""
        );
        assert!(build_create_database_sql("ok", Some("UTF8'; DROP DATABASE x;--")).is_err());
        assert!(build_create_database_sql("", None).is_err());
        assert!(build_drop_database_sql("postgres").is_err());
        assert!(build_drop_database_sql("template0").is_err());
        assert_eq!(
            build_drop_database_sql("staging").unwrap(),
            "DROP DATABASE \"staging\""
        );

        assert_eq!(
            build_create_schema_sql("reporting").unwrap(),
            "CREATE SCHEMA \"reporting\""
        );
        assert!(build_create_schema_sql("pg_custom").is_err());
        assert!(build_drop_schema_sql("public", false).is_err());
        assert!(build_drop_schema_sql("pg_catalog", true).is_err());
        assert_eq!(
            build_drop_schema_sql("reporting", false).unwrap(),
            "DROP SCHEMA \"reporting\" RESTRICT"
        );
        assert_eq!(
            build_drop_schema_sql("reporting", true).unwrap(),
            "DROP SCHEMA \"reporting\" CASCADE"
        );
    }
}
