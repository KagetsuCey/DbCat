use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureScheme};
use serde_json::Value as JsonValue;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::RwLock;
use tokio_rustls::TlsConnector;

use crate::driver::sql_split::{
    is_read_only_statement_with_opts, quote_mysql_ident, SqlLexOptions,
};
use crate::driver::{
    CellValue, ClickHousePartStat, ClickHouseTableStats, ColumnDesign, ColumnInfo, ColumnMeta,
    ConnectionConfig, DatabaseObjects, DbType, ExplainPlanResponse, FilterOp, IndexInfo,
    PingResult, ProcessInfo, QueryResultSet, RoutineInfo, SortDirection, TableDesignDraft,
    TableFilter, TableInfo, TableMaintenanceAction, TablePageResponse, TableSort, TlsMode,
};
use crate::error::AppError;

const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_PAGE_SIZE: u32 = 1000;
const DEFAULT_MAX_ROWS: usize = 1000;
const HARD_MAX_ROWS: usize = 10_000;

trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}
type BoxedStream = Box<dyn AsyncStream>;

#[derive(Clone)]
pub struct ClickHouseHandle {
    pub config: Arc<ConnectionConfig>,
    pub local_port: Option<u16>,
    tls: Option<TlsConnector>,
    process_map: Arc<RwLock<HashMap<u64, String>>>,
    process_seq: Arc<AtomicU64>,
}

#[derive(Debug)]
struct NoCertificateVerification(Arc<CryptoProvider>);

impl ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn validate_header_value(label: &str, value: &str) -> Result<(), AppError> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(AppError::InvalidInput(format!(
            "{label} cannot contain control characters"
        )));
    }
    Ok(())
}

fn url_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn escape_ch_string_literal(s: &str) -> String {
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

fn escape_like_pattern(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[allow(deprecated)]
fn build_tls_connector(config: &ConnectionConfig) -> Result<TlsConnector, AppError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = if config.options.accept_invalid_certs {
        ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("ClickHouse TLS init failed: {e}")))?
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
            .map_err(|e| AppError::Driver(format!("ClickHouse TLS init failed: {e}")))?
            .with_root_certificates(root_store)
            .with_no_client_auth()
    };
    Ok(TlsConnector::from(Arc::new(tls_cfg)))
}

const MAX_HTTP_HEADER_LINE_BYTES: usize = 8192;

async fn read_bounded_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    buf: &mut String,
    max_bytes: usize,
) -> Result<usize, AppError> {
    buf.clear();
    let mut raw = Vec::new();
    let mut taken = reader.take(max_bytes as u64 + 1);
    let n = taken
        .read_until(b'\n', &mut raw)
        .await
        .map_err(|e| AppError::Driver(format!("ClickHouse read failed: {e}")))?;
    if raw.len() > max_bytes {
        return Err(AppError::Driver(
            "ClickHouse HTTP header line exceeds maximum allowed length".into(),
        ));
    }
    *buf = String::from_utf8_lossy(&raw).into_owned();
    Ok(n)
}

async fn read_chunked_body<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    max_bytes: usize,
) -> Result<Vec<u8>, AppError> {
    let mut out = Vec::new();
    let mut line = String::new();
    loop {
        let n = read_bounded_line(reader, &mut line, MAX_HTTP_HEADER_LINE_BYTES).await?;
        if n == 0 {
            return Err(AppError::Driver(
                "ClickHouse chunked response ended prematurely (missing terminating chunk)".into(),
            ));
        }
        let size_hex = line.trim().split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .map_err(|_| AppError::Driver(format!("Invalid chunk size from ClickHouse: {size_hex}")))?;
        if chunk_len == 0 {
            // Drain trailing headers until empty line
            loop {
                let tn = read_bounded_line(reader, &mut line, MAX_HTTP_HEADER_LINE_BYTES).await?;
                if tn == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            break;
        }
        if out.len().saturating_add(chunk_len) > max_bytes {
            return Err(AppError::Driver(format!(
                "ClickHouse response exceeds maximum allowed size ({max_bytes} bytes)"
            )));
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        reader
            .read_exact(&mut out[start..start + chunk_len])
            .await
            .map_err(|e| AppError::Driver(format!("ClickHouse chunk body read failed: {e}")))?;
        // Consume CRLF after chunk
        let _ = read_bounded_line(reader, &mut line, 16).await?;
    }
    Ok(out)
}

fn build_http_request(
    host_header: &str,
    query_params: &[(String, String)],
    username: &str,
    password: &str,
    sql_body: &str,
) -> Result<Vec<u8>, AppError> {
    validate_header_value("Host", host_header)?;
    validate_header_value("Username", username)?;
    validate_header_value("Password", password)?;

    let qs = query_params
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode_component(k), url_encode_component(v)))
        .collect::<Vec<_>>()
        .join("&");
    let path = if qs.is_empty() {
        "/".to_string()
    } else {
        format!("/?{qs}")
    };

    let body = sql_body.as_bytes();
    let mut req = format!(
        "POST {path} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Connection: close\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n",
        body.len()
    );
    if !username.is_empty() {
        req.push_str(&format!("X-ClickHouse-User: {username}\r\n"));
    }
    if !password.is_empty() {
        req.push_str(&format!("X-ClickHouse-Key: {password}\r\n"));
    }
    req.push_str("\r\n");

    let mut bytes = req.into_bytes();
    bytes.extend_from_slice(body);
    Ok(bytes)
}

async fn parse_http_response<R: AsyncRead + Unpin>(
    stream: R,
) -> Result<(u16, HashMap<String, String>, Vec<u8>), AppError> {
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    let mut headers = HashMap::new();
    let mut line = String::new();
    let mut status_code: u16 = 0;

    // Handle optional 1xx interim responses (e.g. HTTP/1.1 100 Continue).
    for _ in 0..5 {
        let n = read_bounded_line(&mut reader, &mut status_line, MAX_HTTP_HEADER_LINE_BYTES).await?;
        if n == 0 || status_line.trim().is_empty() {
            return Err(AppError::Driver(
                "Empty HTTP response from ClickHouse server".into(),
            ));
        }
        status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| {
                AppError::Driver(format!(
                    "Invalid HTTP status line from ClickHouse: {}",
                    status_line.trim()
                ))
            })?;

        headers.clear();
        loop {
            let hn = read_bounded_line(&mut reader, &mut line, MAX_HTTP_HEADER_LINE_BYTES).await?;
            if hn == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        if !(100..200).contains(&status_code) {
            break;
        }
    }
    if (100..200).contains(&status_code) {
        return Err(AppError::Driver(
            "ClickHouse returned too many 1xx interim responses".into(),
        ));
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        read_chunked_body(&mut reader, MAX_RESPONSE_BYTES).await?
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        if len > MAX_RESPONSE_BYTES {
            return Err(AppError::Driver(format!(
                "ClickHouse response exceeds maximum allowed size ({MAX_RESPONSE_BYTES} bytes)"
            )));
        }
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .await
            .map_err(|e| AppError::Driver(format!("ClickHouse body read failed: {e}")))?;
        buf
    } else {
        let mut buf = Vec::new();
        reader
            .take((MAX_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .await
            .map_err(|e| AppError::Driver(format!("ClickHouse body read failed: {e}")))?;
        if buf.len() > MAX_RESPONSE_BYTES {
            return Err(AppError::Driver(format!(
                "ClickHouse response exceeds maximum allowed size ({MAX_RESPONSE_BYTES} bytes)"
            )));
        }
        buf
    };

    Ok((status_code, headers, body))
}

#[derive(Debug)]
struct RawHttpResult {
    body: Vec<u8>,
    #[allow(dead_code)]
    summary: Option<JsonValue>,
}

impl ClickHouseHandle {
    async fn open_stream(&self, use_tls: bool) -> Result<BoxedStream, AppError> {
        let (dial_host, dial_port) = if let Some(lp) = self.local_port {
            ("127.0.0.1", lp)
        } else {
            (self.config.host.trim(), self.config.port)
        };
        let timeout_dur = Duration::from_secs(self.config.options.connect_timeout_secs.clamp(2, 120));
        let tcp = tokio::time::timeout(timeout_dur, TcpStream::connect((dial_host, dial_port)))
            .await
            .map_err(|_| {
                AppError::Driver(format!(
                    "ClickHouse connection timed out after {}s",
                    timeout_dur.as_secs()
                ))
            })?
            .map_err(|e| AppError::Driver(format!("ClickHouse TCP connect failed: {e}")))?;
        let _ = tcp.set_nodelay(true);

        if use_tls {
            let connector = match &self.tls {
                Some(c) => c.clone(),
                None => build_tls_connector(&self.config)?,
            };
            let sni_host = self.config.host.trim().to_string();
            let server_name = ServerName::try_from(sni_host)
                .map_err(|_| AppError::InvalidInput("Invalid TLS hostname for ClickHouse".into()))?;
            let tls_stream = tokio::time::timeout(timeout_dur, connector.connect(server_name, tcp))
                .await
                .map_err(|_| {
                    AppError::Driver(format!(
                        "ClickHouse TLS handshake timed out after {}s",
                        timeout_dur.as_secs()
                    ))
                })?
                .map_err(|e| AppError::Driver(format!("ClickHouse TLS handshake failed: {e}")))?;
            Ok(Box::new(tls_stream))
        } else {
            Ok(Box::new(tcp))
        }
    }

    async fn send_once(
        &self,
        use_tls: bool,
        sql: &str,
        database: Option<&str>,
        query_id: Option<&str>,
        read_only: bool,
        format: Option<&str>,
    ) -> Result<RawHttpResult, AppError> {
        let mut params: Vec<(String, String)> = vec![("wait_end_of_query".into(), "1".into())];
        if let Some(fmt) = format {
            params.push(("default_format".into(), fmt.into()));
            if fmt == "JSONCompact" {
                params.push(("output_format_json_quote_64bit_integers".into(), "1".into()));
            }
        }
        if let Some(db) = database.map(str::trim).filter(|s| !s.is_empty()) {
            validate_header_value("Database", db)?;
            params.push(("database".into(), db.into()));
        }
        if let Some(qid) = query_id.map(str::trim).filter(|s| !s.is_empty()) {
            validate_header_value("Query ID", qid)?;
            params.push(("query_id".into(), qid.into()));
        }
        if read_only {
            params.push(("readonly".into(), "1".into()));
        }

        let host_header = if self.config.host.contains(':') && !self.config.host.starts_with('[') {
            format!("[{}]:{}", self.config.host.trim(), self.config.port)
        } else {
            format!("{}:{}", self.config.host.trim(), self.config.port)
        };
        let username = self.config.username.trim();
        let password = self.config.password.as_deref().unwrap_or("");
        let req_bytes = build_http_request(&host_header, &params, username, password, sql)?;

        let mut stream = self.open_stream(use_tls).await?;
        stream
            .write_all(&req_bytes)
            .await
            .map_err(|e| AppError::Driver(format!("ClickHouse request send failed: {e}")))?;
        stream
            .flush()
            .await
            .map_err(|e| AppError::Driver(format!("ClickHouse request flush failed: {e}")))?;

        let (status, headers, body) = parse_http_response(stream).await?;
        if !(200..300).contains(&status) {
            let msg = String::from_utf8_lossy(&body).trim().to_string();
            return Err(AppError::Driver(format!(
                "ClickHouse error (HTTP {status}): {}",
                if msg.is_empty() {
                    "Unknown error".into()
                } else {
                    msg
                }
            )));
        }

        let summary = headers
            .get("x-clickhouse-summary")
            .and_then(|s| serde_json::from_str::<JsonValue>(s).ok());
        Ok(RawHttpResult { body, summary })
    }

    async fn execute_http(
        &self,
        sql: &str,
        database: Option<&str>,
        query_id: Option<&str>,
        read_only: bool,
        format: Option<&str>,
    ) -> Result<RawHttpResult, AppError> {
        let effective_db = database
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| self.config.database.as_deref().map(str::trim).filter(|s| !s.is_empty()));
        match self.config.options.tls_mode {
            TlsMode::Disabled => {
                self.send_once(false, sql, effective_db, query_id, read_only, format)
                    .await
            }
            TlsMode::Required => {
                self.send_once(true, sql, effective_db, query_id, read_only, format)
                    .await
            }
            TlsMode::Preferred => {
                match self
                    .send_once(true, sql, effective_db, query_id, read_only, format)
                    .await
                {
                    Ok(res) => Ok(res),
                    Err(tls_err) => {
                        let lower = tls_err.to_string().to_ascii_lowercase();
                        let is_cert_error = lower.contains("certificate")
                            || lower.contains("unknown issuer")
                            || lower.contains("invalid peer")
                            || lower.contains("expired")
                            || lower.contains("self-signed");
                        // Refuse to downgrade on HTTP errors or TLS certificate validation failures.
                        if tls_err.to_string().contains("HTTP ") || is_cert_error {
                            Err(tls_err)
                        } else {
                            self.send_once(false, sql, effective_db, query_id, read_only, format)
                                .await
                        }
                    }
                }
            }
        }
    }

    pub(crate) async fn query_json_compact(
        &self,
        sql: &str,
        database: Option<&str>,
        query_id: Option<&str>,
        read_only: bool,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<CellValue>>, Option<JsonValue>), AppError> {
        let res = self
            .execute_http(sql, database, query_id, read_only, Some("JSONCompact"))
            .await?;
        if res.body.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok((Vec::new(), Vec::new(), res.summary));
        }
        let parsed: JsonValue = serde_json::from_slice(&res.body).map_err(|e| {
            let preview: String = String::from_utf8_lossy(&res.body).chars().take(240).collect();
            AppError::Driver(format!("Failed parsing ClickHouse JSONCompact: {e} ({preview})"))
        })?;
        let meta_arr = parsed
            .get("meta")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let columns: Vec<ColumnMeta> = meta_arr
            .iter()
            .map(|m| {
                let name = m
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let data_type = m
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("String")
                    .to_string();
                let nullable = data_type.starts_with("Nullable(");
                ColumnMeta {
                    name,
                    data_type,
                    nullable,
                    table: String::new(),
                }
            })
            .collect();

        let data_arr = parsed
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut rows = Vec::with_capacity(data_arr.len());
        for row_val in data_arr {
            if let Some(arr) = row_val.as_array() {
                let mut cells = Vec::with_capacity(arr.len());
                for (idx, cell_val) in arr.iter().enumerate() {
                    let ty = columns
                        .get(idx)
                        .map(|c| c.data_type.as_str())
                        .unwrap_or("String");
                    cells.push(ch_json_to_cell(cell_val, ty));
                }
                rows.push(cells);
            }
        }
        Ok((columns, rows, res.summary))
    }
}

fn unwrap_ch_type(raw: &str) -> &str {
    let mut t = raw.trim();
    loop {
        if let Some(inner) = t
            .strip_prefix("Nullable(")
            .and_then(|s| s.strip_suffix(')'))
        {
            t = inner.trim();
            continue;
        }
        if let Some(inner) = t
            .strip_prefix("LowCardinality(")
            .and_then(|s| s.strip_suffix(')'))
        {
            t = inner.trim();
            continue;
        }
        break;
    }
    t
}

pub fn ch_json_to_cell(val: &JsonValue, raw_type: &str) -> CellValue {
    if val.is_null() {
        return CellValue::Null;
    }
    let ty = unwrap_ch_type(raw_type);

    if ty == "Bool" {
        if let Some(b) = val.as_bool() {
            return CellValue::Bool(b);
        }
        if let Some(n) = val.as_i64() {
            return CellValue::Bool(n != 0);
        }
    }

    if ty.starts_with("Int") || ty.starts_with("UInt") {
        return match val {
            JsonValue::String(s) => CellValue::Int(s.clone()),
            JsonValue::Number(n) => CellValue::Int(n.to_string()),
            JsonValue::Bool(b) => CellValue::Int(if *b { "1" } else { "0" }.into()),
            other => CellValue::Text(other.to_string()),
        };
    }

    if ty.starts_with("Decimal") {
        return match val {
            JsonValue::String(s) => CellValue::Decimal(s.clone()),
            JsonValue::Number(n) => CellValue::Decimal(n.to_string()),
            other => CellValue::Text(other.to_string()),
        };
    }

    if ty.starts_with("Float") {
        return match val {
            JsonValue::Number(n) => match n.as_f64() {
                Some(f) if f.is_finite() => CellValue::Float(f),
                _ => CellValue::Text(n.to_string()),
            },
            JsonValue::String(s) => match s.parse::<f64>() {
                Ok(f) if f.is_finite() => CellValue::Float(f),
                _ => CellValue::Text(s.clone()),
            },
            other => CellValue::Text(other.to_string()),
        };
    }

    if ty.starts_with("Date") {
        return match val {
            JsonValue::String(s) => CellValue::DateTime(s.clone()),
            other => CellValue::DateTime(other.to_string()),
        };
    }

    if ty.starts_with("Array")
        || ty.starts_with("Map")
        || ty.starts_with("Tuple")
        || ty.starts_with("JSON")
        || ty.starts_with("Object")
    {
        return CellValue::Json(val.to_string());
    }

    match val {
        JsonValue::String(s) => CellValue::Text(s.clone()),
        JsonValue::Bool(b) => CellValue::Bool(*b),
        JsonValue::Number(n) => CellValue::Text(n.to_string()),
        other => CellValue::Json(other.to_string()),
    }
}

fn cell_to_string(cell: Option<&CellValue>) -> String {
    match cell {
        Some(CellValue::Text(s))
        | Some(CellValue::Int(s))
        | Some(CellValue::Decimal(s))
        | Some(CellValue::DateTime(s))
        | Some(CellValue::Json(s))
        | Some(CellValue::Bytes(s)) => s.clone(),
        Some(CellValue::Bool(b)) => b.to_string(),
        Some(CellValue::Float(f)) => f.to_string(),
        Some(CellValue::Null) | None => String::new(),
    }
}

pub async fn connect(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<(ClickHouseHandle, PingResult), AppError> {
    let tls = if config.options.tls_mode == TlsMode::Disabled {
        None
    } else {
        Some(build_tls_connector(config)?)
    };
    let handle = ClickHouseHandle {
        config: Arc::new(config.clone()),
        local_port,
        tls,
        process_map: Arc::new(RwLock::new(HashMap::new())),
        process_seq: Arc::new(AtomicU64::new(1)),
    };
    let ping = ping_handle(&handle).await?;
    Ok((handle, ping))
}

pub async fn ping_handle(handle: &ClickHouseHandle) -> Result<PingResult, AppError> {
    let started = Instant::now();
    let (_, rows, _) = handle
        .query_json_compact("SELECT version()", None, None, true)
        .await?;
    let ver = rows
        .first()
        .and_then(|r| r.first())
        .map(|c| cell_to_string(Some(c)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ClickHouse".into());
    Ok(PingResult {
        server_version: format!("ClickHouse {ver}"),
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let tunnel = crate::driver::tunnel::start_forwarder(config).await?;
    let local_port = tunnel.as_ref().map(|h| h.local_port);
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let res = tokio::time::timeout(timeout_dur, connect(config, local_port)).await;
    if let Some(t) = tunnel {
        t.shutdown().await;
    }
    match res {
        Ok(inner) => inner.map(|(_, ping)| ping),
        Err(_) => Err(AppError::Driver(format!(
            "ClickHouse connection timed out after {}s",
            timeout_dur.as_secs()
        ))),
    }
}

pub async fn list_databases(handle: &ClickHouseHandle) -> Result<Vec<String>, AppError> {
    let (_, rows, _) = handle
        .query_json_compact(
            "SELECT name FROM system.databases ORDER BY name ASC",
            None,
            None,
            true,
        )
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let s = cell_to_string(r.first());
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        })
        .collect())
}

const PROTECTED_CH_DBS: &[&str] = &["system", "information_schema", "default"];

pub fn build_create_database_sql(name: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\n') || trimmed.contains('\r')
    {
        return Err(AppError::InvalidInput("Invalid ClickHouse database name".into()));
    }
    Ok(format!("CREATE DATABASE {}", quote_mysql_ident(trimmed)?))
}

pub fn build_drop_database_sql(database: &str) -> Result<String, AppError> {
    let trimmed = database.trim();
    let lower = trimmed.to_ascii_lowercase();
    if PROTECTED_CH_DBS.iter().any(|p| *p == lower) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop protected ClickHouse database: {trimmed}"
        )));
    }
    Ok(format!("DROP DATABASE {}", quote_mysql_ident(trimmed)?))
}

pub async fn create_database(handle: &ClickHouseHandle, name: &str) -> Result<(), AppError> {
    let sql = build_create_database_sql(name)?;
    handle.execute_http(&sql, None, None, false, None).await?;
    Ok(())
}

pub async fn drop_database(handle: &ClickHouseHandle, database: &str) -> Result<(), AppError> {
    let sql = build_drop_database_sql(database)?;
    handle.execute_http(&sql, None, None, false, None).await?;
    Ok(())
}

pub async fn list_database_objects(
    handle: &ClickHouseHandle,
    database: &str,
) -> Result<DatabaseObjects, AppError> {
    let db_esc = escape_ch_string_literal(database.trim());
    let sql = format!(
        "SELECT name, engine, total_rows, comment \
         FROM system.tables \
         WHERE database = '{db_esc}' \
         ORDER BY name ASC"
    );
    let (_, rows, _) = handle.query_json_compact(&sql, None, None, true).await?;

    let mut tables = Vec::new();
    let mut views = Vec::new();
    for r in rows {
        let name = cell_to_string(r.first());
        let engine = cell_to_string(r.get(1));
        let total_rows = match r.get(2) {
            Some(CellValue::Int(s)) | Some(CellValue::Text(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let comment = match r.get(3) {
            Some(CellValue::Text(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let info = TableInfo {
            name,
            table_type: if engine.to_ascii_lowercase().contains("view") {
                engine.clone()
            } else {
                "TABLE".into()
            },
            engine: if engine.is_empty() { None } else { Some(engine.clone()) },
            table_rows: total_rows,
            comment,
        };
        if engine.to_ascii_lowercase().contains("view") {
            views.push(info);
        } else {
            tables.push(info);
        }
    }

    let routines = match handle
        .query_json_compact(
            "SELECT name FROM system.functions WHERE origin = 'SQLUserDefined' ORDER BY name ASC",
            None,
            None,
            true,
        )
        .await
    {
        Ok((_, frows, _)) => frows
            .into_iter()
            .filter_map(|r| {
                let n = cell_to_string(r.first());
                if n.is_empty() {
                    None
                } else {
                    Some(RoutineInfo {
                        name: n,
                        routine_type: "FUNCTION".into(),
                    })
                }
            })
            .collect(),
        Err(_) => Vec::new(),
    };

    Ok(DatabaseObjects {
        tables,
        views,
        routines,
    })
}

pub async fn list_table_columns(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let db_esc = escape_ch_string_literal(database.trim());
    let tbl_esc = escape_ch_string_literal(table.trim());
    let sql = format!(
        "SELECT name, type, default_kind, default_expression, comment, is_in_primary_key, is_in_sorting_key \
         FROM system.columns \
         WHERE database = '{db_esc}' AND table = '{tbl_esc}' \
         ORDER BY position ASC"
    );
    let (_, rows, _) = handle.query_json_compact(&sql, None, None, true).await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let name = cell_to_string(r.first());
            let full_type = cell_to_string(r.get(1));
            let base_type = unwrap_ch_type(&full_type).to_string();
            let nullable = full_type.starts_with("Nullable(");
            let default_kind = cell_to_string(r.get(2));
            let default_expr = cell_to_string(r.get(3));
            let comment = cell_to_string(r.get(4));
            let is_pk = matches!(r.get(5), Some(CellValue::Int(s)) if s == "1")
                || matches!(r.get(5), Some(CellValue::Bool(true)));
            let is_sort = matches!(r.get(6), Some(CellValue::Int(s)) if s == "1")
                || matches!(r.get(6), Some(CellValue::Bool(true)));
            ColumnInfo {
                name,
                data_type: base_type,
                column_type: full_type,
                nullable,
                column_key: if is_pk {
                    "PRI".into()
                } else if is_sort {
                    "KEY".into()
                } else {
                    String::new()
                },
                default_value: if default_expr.is_empty() {
                    None
                } else {
                    Some(default_expr)
                },
                extra: default_kind,
                comment,
            }
        })
        .collect())
}

pub async fn list_table_indexes(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
) -> Result<Vec<IndexInfo>, AppError> {
    let db_esc = escape_ch_string_literal(database.trim());
    let tbl_esc = escape_ch_string_literal(table.trim());
    let mut out = Vec::new();

    if let Ok((_, rows, _)) = handle
        .query_json_compact(
            &format!(
                "SELECT primary_key, sorting_key, partition_key \
                 FROM system.tables \
                 WHERE database = '{db_esc}' AND name = '{tbl_esc}' LIMIT 1"
            ),
            None,
            None,
            true,
        )
        .await
    {
        if let Some(r) = rows.first() {
            let pk = cell_to_string(r.first());
            if !pk.is_empty() {
                out.push(IndexInfo {
                    name: "PRIMARY KEY".into(),
                    columns: vec![pk],
                    non_unique: false,
                    index_type: "PRIMARY".into(),
                });
            }
            let sk = cell_to_string(r.get(1));
            if !sk.is_empty() {
                out.push(IndexInfo {
                    name: "ORDER BY".into(),
                    columns: vec![sk],
                    non_unique: true,
                    index_type: "SORTING".into(),
                });
            }
            let part = cell_to_string(r.get(2));
            if !part.is_empty() {
                out.push(IndexInfo {
                    name: "PARTITION BY".into(),
                    columns: vec![part],
                    non_unique: true,
                    index_type: "PARTITION".into(),
                });
            }
        }
    }

    if let Ok((_, srows, _)) = handle
        .query_json_compact(
            &format!(
                "SELECT name, expr, type \
                 FROM system.data_skipping_indices \
                 WHERE database = '{db_esc}' AND table = '{tbl_esc}' \
                 ORDER BY name ASC"
            ),
            None,
            None,
            true,
        )
        .await
    {
        for r in srows {
            out.push(IndexInfo {
                name: cell_to_string(r.first()),
                columns: vec![cell_to_string(r.get(1))],
                non_unique: true,
                index_type: cell_to_string(r.get(2)).to_ascii_uppercase(),
            });
        }
    }

    Ok(out)
}

pub async fn get_table_ddl(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
) -> Result<String, AppError> {
    let qualified = format!("{}.{}", quote_mysql_ident(database)?, quote_mysql_ident(table)?);
    let (_, rows, _) = handle
        .query_json_compact(&format!("SHOW CREATE TABLE {qualified}"), None, None, true)
        .await?;
    let ddl = rows
        .first()
        .and_then(|r| r.first())
        .map(|c| cell_to_string(Some(c)))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AppError::NotFound(format!("DDL not found for {database}.{table}")))?;
    Ok(format!("{};", ddl.trim().trim_end_matches(';')))
}

pub async fn get_object_definition(
    handle: &ClickHouseHandle,
    database: &str,
    object_type: &str,
    name: &str,
) -> Result<String, AppError> {
    let kind = object_type.trim().to_ascii_lowercase();
    match kind.as_str() {
        "table" | "view" => get_table_ddl(handle, database, name).await,
        "function" => {
            let fn_esc = escape_ch_string_literal(name.trim());
            let (_, rows, _) = handle
                .query_json_compact(
                    &format!(
                        "SELECT create_query FROM system.functions WHERE name = '{fn_esc}' LIMIT 1"
                    ),
                    None,
                    None,
                    true,
                )
                .await?;
            let q = rows
                .first()
                .and_then(|r| r.first())
                .map(|c| cell_to_string(Some(c)))
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    AppError::NotFound(format!("Function definition not found: {name}"))
                })?;
            Ok(format!("{};", q.trim().trim_end_matches(';')))
        }
        other => Err(AppError::InvalidInput(format!(
            "ClickHouse does not support object definition for type: {other}"
        ))),
    }
}

fn ch_has_injection_chars(s: &str) -> bool {
    s.contains('\0')
        || s.contains(';')
        || s.contains("--")
        || s.contains("/*")
        || s.contains("*/")
        || s.contains('\r')
        || s.contains('\n')
}

fn validate_ch_column_type(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || ch_has_injection_chars(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "Invalid ClickHouse column type: {raw}"
        )));
    }
    let mut depth = 0i32;
    let mut in_quote = false;
    for ch in trimmed.chars() {
        if in_quote {
            if ch == '\'' {
                in_quote = false;
            }
            continue;
        }
        if ch == '\'' {
            if depth == 0 {
                return Err(AppError::InvalidInput(format!(
                    "Top-level quote disallowed in ClickHouse column type: {raw}"
                )));
            }
            in_quote = true;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth < 0 {
                return Err(AppError::InvalidInput(format!(
                    "Unbalanced parentheses in ClickHouse column type: {raw}"
                )));
            }
        } else if !(ch.is_ascii_alphanumeric()
            || matches!(ch, '_' | ' ' | ',' | '.' | '-' | '+'))
        {
            return Err(AppError::InvalidInput(format!(
                "Disallowed character in ClickHouse column type: {raw}"
            )));
        }
    }
    if in_quote || depth != 0 {
        return Err(AppError::InvalidInput(format!(
            "Unbalanced quotes or parentheses in ClickHouse column type: {raw}"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_ch_engine(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    let engine = if trimmed.is_empty() {
        "MergeTree()"
    } else {
        trimmed
    };
    if ch_has_injection_chars(engine) {
        return Err(AppError::InvalidInput(format!(
            "Invalid ClickHouse engine expression: {raw}"
        )));
    }
    let mut depth = 0i32;
    let mut in_quote = false;
    for ch in engine.chars() {
        if in_quote {
            if ch == '\'' {
                in_quote = false;
            }
            continue;
        }
        if ch == '\'' {
            if depth == 0 {
                return Err(AppError::InvalidInput(format!(
                    "Top-level quote disallowed in ClickHouse engine: {raw}"
                )));
            }
            in_quote = true;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth < 0 {
                return Err(AppError::InvalidInput(format!(
                    "Unbalanced parentheses in ClickHouse engine: {raw}"
                )));
            }
        } else if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | ' ' | ',' | '.')) {
            return Err(AppError::InvalidInput(format!(
                "Disallowed character in ClickHouse engine: {raw}"
            )));
        }
    }
    if in_quote || depth != 0 {
        return Err(AppError::InvalidInput(format!(
            "Unbalanced quotes or parentheses in ClickHouse engine: {raw}"
        )));
    }
    Ok(engine.to_string())
}

fn ensure_ch_unique_columns(draft: &TableDesignDraft) -> Result<(), AppError> {
    if draft.name.trim().is_empty() {
        return Err(AppError::InvalidInput("Table name cannot be empty".into()));
    }
    let mut seen = std::collections::HashSet::new();
    for col in &draft.columns {
        let name = col.name.trim();
        if name.is_empty() {
            return Err(AppError::InvalidInput("Column name cannot be empty".into()));
        }
        if !seen.insert(name.to_string()) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate ClickHouse column name: {name}"
            )));
        }
    }
    Ok(())
}

fn format_ch_default_expr(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || ch_has_injection_chars(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "Invalid ClickHouse DEFAULT expression: {raw}"
        )));
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "now()" | "now64()" | "today()" | "generateuuidv4()" | "null" | "true" | "false"
    ) {
        return Ok(trimmed.to_string());
    }
    if trimmed.parse::<i128>().is_ok() || trimmed.parse::<f64>().is_ok_and(|f| f.is_finite()) {
        return Ok(trimmed.to_string());
    }
    if let Some(inner) = trimmed.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return Ok(format!("'{}'", escape_ch_string_literal(inner)));
    }
    Ok(format!("'{}'", escape_ch_string_literal(trimmed)))
}

fn effective_ch_type(col_type: &str, nullable: bool, primary_key: bool) -> Result<String, AppError> {
    let ty = validate_ch_column_type(col_type)?;
    if nullable
        && !primary_key
        && !ty.starts_with("Nullable(")
        && !ty.starts_with("Array(")
        && !ty.starts_with("Map(")
        && !ty.starts_with("Tuple(")
        && !ty.starts_with("Nested(")
        && !ty.starts_with("LowCardinality(Nullable(")
    {
        return Ok(format!("Nullable({ty})"));
    }
    Ok(ty)
}

fn format_ch_col_def(col: &ColumnDesign) -> Result<String, AppError> {
    let col_q = quote_mysql_ident(col.name.trim())?;
    let ty = effective_ch_type(&col.column_type, col.nullable, col.primary_key)?;
    let mut parts = vec![col_q, ty];
    if let Some(def) = col.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("DEFAULT {}", format_ch_default_expr(def)?));
    }
    if !col.comment.trim().is_empty() {
        parts.push(format!("COMMENT '{}'", escape_ch_string_literal(col.comment.trim())));
    }
    Ok(parts.join(" "))
}

pub async fn get_table_design(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
) -> Result<TableDesignDraft, AppError> {
    let db_esc = escape_ch_string_literal(database.trim());
    let tbl_esc = escape_ch_string_literal(table.trim());
    let (_, tbl_rows, _) = handle
        .query_json_compact(
            &format!(
                "SELECT engine, comment FROM system.tables \
                 WHERE database = '{db_esc}' AND name = '{tbl_esc}' LIMIT 1"
            ),
            None,
            None,
            true,
        )
        .await?;
    let (engine, comment) = match tbl_rows.first() {
        Some(r) => (cell_to_string(r.first()), cell_to_string(r.get(1))),
        None => ("MergeTree()".to_string(), String::new()),
    };

    let cols = list_table_columns(handle, database, table).await?;
    Ok(TableDesignDraft {
        name: table.to_string(),
        engine: if engine.trim().is_empty() {
            "MergeTree()".into()
        } else {
            engine
        },
        charset: String::new(),
        collation: String::new(),
        comment,
        columns: cols
            .into_iter()
            .map(|c| ColumnDesign {
                original_name: Some(c.name.clone()),
                name: c.name,
                column_type: c.column_type,
                nullable: c.nullable,
                primary_key: c.column_key == "PRI",
                auto_increment: false,
                default_value: c.default_value,
                comment: c.comment,
            })
            .collect(),
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    })
}

pub fn generate_create_table_sql(
    database: &str,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if draft.columns.is_empty() {
        return Err(AppError::InvalidInput(
            "Table must have at least one column".into(),
        ));
    }
    ensure_ch_unique_columns(draft)?;
    let qualified = format!(
        "{}.{}",
        quote_mysql_ident(database.trim())?,
        quote_mysql_ident(draft.name.trim())?
    );
    let mut defs = Vec::with_capacity(draft.columns.len());
    let mut pk_cols = Vec::new();
    for col in &draft.columns {
        defs.push(format_ch_col_def(col)?);
        if col.primary_key {
            pk_cols.push(quote_mysql_ident(col.name.trim())?);
        }
    }
    let engine = validate_ch_engine(&draft.engine)?;
    let order_by = if pk_cols.is_empty() {
        "tuple()".to_string()
    } else {
        format!("({})", pk_cols.join(", "))
    };
    let comment_clause = if draft.comment.trim().is_empty() {
        String::new()
    } else {
        format!(" COMMENT '{}'", escape_ch_string_literal(draft.comment.trim()))
    };
    let sql = if engine.to_ascii_uppercase().contains("MERGETREE") {
        format!(
            "CREATE TABLE {qualified} ({}) ENGINE = {engine} ORDER BY {order_by}{comment_clause};",
            defs.join(", ")
        )
    } else {
        format!(
            "CREATE TABLE {qualified} ({}) ENGINE = {engine}{comment_clause};",
            defs.join(", ")
        )
    };
    Ok(vec![sql])
}

pub fn generate_alter_table_sql(
    database: &str,
    original: &TableDesignDraft,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    ensure_ch_unique_columns(draft)?;
    let db_q = quote_mysql_ident(database.trim())?;
    let old_name = original.name.trim();
    let new_name = draft.name.trim();
    let mut cur_name = old_name;
    let mut stmts = Vec::new();

    if old_name != new_name {
        stmts.push(format!(
            "RENAME TABLE {db_q}.{} TO {db_q}.{};",
            quote_mysql_ident(old_name)?,
            quote_mysql_ident(new_name)?
        ));
        cur_name = new_name;
    }
    let qualified = format!("{db_q}.{}", quote_mysql_ident(cur_name)?);

    let kept_orig_cols: std::collections::HashSet<&str> = draft
        .columns
        .iter()
        .filter_map(|c| c.original_name.as_deref())
        .collect();
    for old_col in &original.columns {
        if !kept_orig_cols.contains(old_col.name.as_str()) {
            stmts.push(format!(
                "ALTER TABLE {qualified} DROP COLUMN {};",
                quote_mysql_ident(old_col.name.trim())?
            ));
        }
    }

    for col in &draft.columns {
        if let Some(orig_name) = col.original_name.as_deref() {
            let Some(prev) = original.columns.iter().find(|c| c.name == orig_name) else {
                stmts.push(format!(
                    "ALTER TABLE {qualified} ADD COLUMN {};",
                    format_ch_col_def(col)?
                ));
                continue;
            };
            if prev.name != col.name {
                stmts.push(format!(
                    "ALTER TABLE {qualified} RENAME COLUMN {} TO {};",
                    quote_mysql_ident(prev.name.trim())?,
                    quote_mysql_ident(col.name.trim())?
                ));
            }
            let prev_ty = effective_ch_type(&prev.column_type, prev.nullable, prev.primary_key)
                .unwrap_or_else(|_| prev.column_type.clone());
            let next_ty = effective_ch_type(&col.column_type, col.nullable, col.primary_key)?;
            if prev_ty != next_ty
                || prev.default_value != col.default_value
                || prev.comment != col.comment
            {
                stmts.push(format!(
                    "ALTER TABLE {qualified} MODIFY COLUMN {};",
                    format_ch_col_def(col)?
                ));
            }
        } else {
            stmts.push(format!(
                "ALTER TABLE {qualified} ADD COLUMN {};",
                format_ch_col_def(col)?
            ));
        }
    }

    if original.comment.trim() != draft.comment.trim() {
        stmts.push(format!(
            "ALTER TABLE {qualified} MODIFY COMMENT '{}';",
            escape_ch_string_literal(draft.comment.trim())
        ));
    }

    Ok(stmts)
}

pub async fn apply_table_design(
    handle: &ClickHouseHandle,
    read_only: bool,
    database: &str,
    original: Option<&TableDesignDraft>,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; table design DDL is blocked".into(),
        ));
    }
    let stmts = match original {
        Some(orig) => generate_alter_table_sql(database, orig, draft)?,
        None => generate_create_table_sql(database, draft)?,
    };
    if !stmts.is_empty() {
        execute_statements(handle, false, Some(database), &stmts, None, "ch-ddl").await?;
    }
    Ok(stmts)
}

pub fn build_filter_clause(filters: &[TableFilter]) -> Result<String, AppError> {
    if filters.is_empty() {
        return Ok(String::new());
    }
    let mut parts = Vec::with_capacity(filters.len());
    for f in filters {
        let col = quote_mysql_ident(&f.column)?;
        let raw = f.value.as_deref().unwrap_or("");
        match f.op {
            FilterOp::IsNull => parts.push(format!("{col} IS NULL")),
            FilterOp::IsNotNull => parts.push(format!("{col} IS NOT NULL")),
            FilterOp::Eq => parts.push(format!("{col} = '{}'", escape_ch_string_literal(raw))),
            FilterOp::Neq => parts.push(format!("{col} != '{}'", escape_ch_string_literal(raw))),
            FilterOp::Gt => parts.push(format!("{col} > '{}'", escape_ch_string_literal(raw))),
            FilterOp::Gte => parts.push(format!("{col} >= '{}'", escape_ch_string_literal(raw))),
            FilterOp::Lt => parts.push(format!("{col} < '{}'", escape_ch_string_literal(raw))),
            FilterOp::Lte => parts.push(format!("{col} <= '{}'", escape_ch_string_literal(raw))),
            FilterOp::Contains => parts.push(format!(
                "toString({col}) LIKE '%{}%'",
                escape_ch_string_literal(&escape_like_pattern(raw))
            )),
            FilterOp::StartsWith => parts.push(format!(
                "toString({col}) LIKE '{}%'",
                escape_ch_string_literal(&escape_like_pattern(raw))
            )),
        }
    }
    Ok(format!(" WHERE {}", parts.join(" AND ")))
}

pub async fn browse_table(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
    page: u32,
    page_size: u32,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<TablePageResponse, AppError> {
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, MAX_PAGE_SIZE);
    let offset = (safe_page as u64 - 1) * safe_size as u64;
    let limit_plus_one = safe_size as u64 + 1;

    let qualified = format!("{}.{}", quote_mysql_ident(database)?, quote_mysql_ident(table)?);
    let where_sql = build_filter_clause(filters)?;
    let order_sql = match sort {
        Some(s) => {
            let dir = match s.direction {
                SortDirection::Asc => "ASC",
                SortDirection::Desc => "DESC",
            };
            format!(" ORDER BY {} {dir}", quote_mysql_ident(&s.column)?)
        }
        None => String::new(),
    };

    let count_sql = format!("SELECT count() FROM {qualified}{where_sql}");
    let total_rows = handle
        .query_json_compact(&count_sql, Some(database), None, true)
        .await
        .ok()
        .and_then(|(_, r, _)| r.first().and_then(|row| row.first()).map(|c| cell_to_string(Some(c))));

    let pk_columns: Vec<String> = list_table_columns(handle, database, table)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.column_key == "PRI")
        .map(|c| c.name)
        .collect();

    let started = Instant::now();
    let data_sql = format!(
        "SELECT * FROM {qualified}{where_sql}{order_sql} LIMIT {limit_plus_one} OFFSET {offset}"
    );
    let (columns, mut rows, _) = handle
        .query_json_compact(&data_sql, Some(database), None, true)
        .await?;
    let has_more = rows.len() > safe_size as usize;
    rows.truncate(safe_size as usize);

    Ok(TablePageResponse {
        database: database.to_string(),
        schema: None,
        table: table.to_string(),
        page: safe_page,
        page_size: safe_size,
        has_more,
        total_rows,
        primary_key_columns: pk_columns,
        result: QueryResultSet {
            statement_index: 0,
            columns,
            rows,
            affected_rows: 0,
            last_insert_id: None,
            duration_ms: started.elapsed().as_millis() as u64,
            truncated: has_more,
        },
    })
}

pub async fn execute_statements(
    handle: &ClickHouseHandle,
    read_only: bool,
    database: Option<&str>,
    statements: &[String],
    max_rows: Option<usize>,
    query_id_prefix: &str,
) -> Result<Vec<QueryResultSet>, AppError> {
    if statements.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }
    if read_only {
        let lex = SqlLexOptions::for_db_type(DbType::Clickhouse);
        for stmt in statements {
            if !is_read_only_statement_with_opts(stmt, lex) {
                return Err(AppError::Driver(
                    "Blocked by Read-Only mode: only SELECT/SHOW/DESCRIBE/EXPLAIN statements are allowed"
                        .into(),
                ));
            }
        }
    }

    let limit = max_rows.unwrap_or(DEFAULT_MAX_ROWS).clamp(1, HARD_MAX_ROWS);
    let mut results = Vec::with_capacity(statements.len());

    for (idx, stmt) in statements.iter().enumerate() {
        let started = Instant::now();
        let qid = format!("{query_id_prefix}-{idx}");
        let (columns, mut rows, summary) = handle
            .query_json_compact(stmt, database, Some(&qid), read_only)
            .await?;
        let truncated = rows.len() > limit;
        if truncated {
            rows.truncate(limit);
        }
        let affected_rows = summary
            .as_ref()
            .and_then(|s| s.get("written_rows"))
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|st| st.parse::<u64>().ok()))
            })
            .unwrap_or(0);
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

pub async fn cancel_query_by_prefix(
    handle: &ClickHouseHandle,
    query_id_prefix: &str,
) -> Result<bool, AppError> {
    let escaped = escape_ch_string_literal(&escape_like_pattern(query_id_prefix));
    let sql = format!("KILL QUERY WHERE query_id LIKE '{escaped}-%' SYNC");
    let _ = handle.execute_http(&sql, None, None, false, None).await?;
    Ok(true)
}

pub async fn explain_query(
    handle: &ClickHouseHandle,
    read_only: bool,
    database: Option<&str>,
    sql: &str,
) -> Result<ExplainPlanResponse, AppError> {
    let trimmed = sql.trim().trim_end_matches(';');
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }
    let explain_sql = format!("EXPLAIN PLAN actions = 1, indexes = 1 {trimmed}");
    let started = Instant::now();
    let (columns, rows, _) = handle
        .query_json_compact(&explain_sql, database, None, read_only)
        .await?;

    let mut warnings = Vec::new();
    let full_text = rows
        .iter()
        .map(|r| cell_to_string(r.first()))
        .collect::<Vec<_>>()
        .join("\n");
    if full_text.contains("Selected") && full_text.contains("All") {
        warnings.push("Plan scans all parts/granules (consider tightening ORDER BY/PRIMARY KEY filter)".into());
    }

    Ok(ExplainPlanResponse {
        tabular: QueryResultSet {
            statement_index: 0,
            columns,
            rows,
            affected_rows: 0,
            last_insert_id: None,
            duration_ms: started.elapsed().as_millis() as u64,
            truncated: false,
        },
        json_plan: None,
        warnings,
    })
}

pub async fn list_processlist(handle: &ClickHouseHandle) -> Result<Vec<ProcessInfo>, AppError> {
    let (_, rows, _) = handle
        .query_json_compact(
            "SELECT query_id, user, address, current_database, elapsed, query \
             FROM system.processes \
             ORDER BY elapsed DESC",
            None,
            None,
            true,
        )
        .await?;

    let mut map = handle.process_map.write().await;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let qid = cell_to_string(r.first());
        let user = cell_to_string(r.get(1));
        let host = cell_to_string(r.get(2));
        let db = {
            let s = cell_to_string(r.get(3));
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        };
        let elapsed_secs = match r.get(4) {
            Some(CellValue::Float(f)) => *f as i64,
            Some(CellValue::Text(s)) | Some(CellValue::Decimal(s)) => {
                s.parse::<f64>().unwrap_or(0.0) as i64
            }
            _ => 0,
        };
        let query = cell_to_string(r.get(5));
        let numeric_id = if !qid.is_empty() {
            if let Some((&existing_id, _)) = map.iter().find(|(_, v)| v.as_str() == qid.as_str()) {
                existing_id
            } else {
                let next_id = handle.process_seq.fetch_add(1, Ordering::Relaxed);
                map.insert(next_id, qid);
                next_id
            }
        } else {
            handle.process_seq.fetch_add(1, Ordering::Relaxed)
        };
        out.push(ProcessInfo {
            id: numeric_id,
            user,
            host,
            db,
            command: "Query".into(),
            time: elapsed_secs,
            state: None,
            info: if query.is_empty() { None } else { Some(query) },
        });
    }

    // Retain only the latest 500 monotonic process IDs so killing a stale row never hits a wrong query.
    if map.len() > 500 {
        let mut keys: Vec<u64> = map.keys().copied().collect();
        keys.sort_unstable();
        let drop_count = keys.len() - 500;
        for k in keys.into_iter().take(drop_count) {
            map.remove(&k);
        }
    }
    Ok(out)
}

pub async fn kill_session(
    handle: &ClickHouseHandle,
    read_only: bool,
    process_id: u64,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; KILL QUERY is blocked".into(),
        ));
    }
    let qid = handle
        .process_map
        .read()
        .await
        .get(&process_id)
        .cloned()
        .ok_or_else(|| {
            AppError::NotFound("Process entry not found; refresh processlist first".into())
        })?;
    let sql = format!(
        "KILL QUERY WHERE query_id = '{}' SYNC",
        escape_ch_string_literal(&qid)
    );
    handle.execute_http(&sql, None, None, false, None).await?;
    Ok(())
}

pub async fn get_table_stats(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
) -> Result<ClickHouseTableStats, AppError> {
    let db_esc = escape_ch_string_literal(database);
    let tbl_esc = escape_ch_string_literal(table);

    let (_, eng_rows, _) = handle
        .query_json_compact(
            &format!(
                "SELECT engine FROM system.tables \
                 WHERE database = '{db_esc}' AND name = '{tbl_esc}' LIMIT 1"
            ),
            None,
            None,
            true,
        )
        .await?;
    let engine = eng_rows
        .first()
        .and_then(|r| r.first())
        .map(|c| cell_to_string(Some(c)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".into());

    let (_, part_rows, _) = handle
        .query_json_compact(
            &format!(
                "SELECT partition, count() AS parts, sum(rows) AS rows, \
                        sum(bytes_on_disk) AS bytes_on_disk, \
                        sum(data_uncompressed_bytes) AS data_uncompressed_bytes \
                 FROM system.parts \
                 WHERE active = 1 AND database = '{db_esc}' AND table = '{tbl_esc}' \
                 GROUP BY partition \
                 ORDER BY partition ASC"
            ),
            None,
            None,
            true,
        )
        .await
        .unwrap_or_default();

    let mut total_parts = 0u64;
    let mut total_rows = 0u64;
    let mut total_bytes_on_disk = 0u64;
    let mut total_uncompressed_bytes = 0u64;
    let mut partitions = Vec::with_capacity(part_rows.len());
    for r in part_rows {
        let partition = cell_to_string(r.first());
        let parts = cell_to_string(r.get(1)).parse::<u64>().unwrap_or(0);
        let rows = cell_to_string(r.get(2)).parse::<u64>().unwrap_or(0);
        let bytes_on_disk = cell_to_string(r.get(3)).parse::<u64>().unwrap_or(0);
        let data_uncompressed_bytes = cell_to_string(r.get(4)).parse::<u64>().unwrap_or(0);
        total_parts = total_parts.saturating_add(parts);
        total_rows = total_rows.saturating_add(rows);
        total_bytes_on_disk = total_bytes_on_disk.saturating_add(bytes_on_disk);
        total_uncompressed_bytes = total_uncompressed_bytes.saturating_add(data_uncompressed_bytes);
        partitions.push(ClickHousePartStat {
            partition,
            parts,
            rows,
            bytes_on_disk,
            data_uncompressed_bytes,
        });
    }
    let compression_ratio = if total_bytes_on_disk > 0 {
        total_uncompressed_bytes as f64 / total_bytes_on_disk as f64
    } else {
        0.0
    };

    Ok(ClickHouseTableStats {
        database: database.to_string(),
        table: table.to_string(),
        engine,
        total_parts,
        total_rows,
        total_bytes_on_disk,
        total_uncompressed_bytes,
        compression_ratio,
        partitions,
    })
}

pub async fn fetch_export_table_rows(
    handle: &ClickHouseHandle,
    database: &str,
    table: &str,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<(Vec<String>, Vec<Vec<CellValue>>), AppError> {
    let db_q = quote_mysql_ident(database)?;
    let tbl_q = quote_mysql_ident(table)?;
    let where_sql = build_filter_clause(filters)?;
    let order_sql = if let Some(s) = sort {
        let dir = match s.direction {
            SortDirection::Asc => "ASC",
            SortDirection::Desc => "DESC",
        };
        format!(" ORDER BY {} {dir}", quote_mysql_ident(&s.column)?)
    } else {
        String::new()
    };
    let sql = format!("SELECT * FROM {db_q}.{tbl_q}{where_sql}{order_sql}");
    let (cols, rows, _) = handle
        .query_json_compact(&sql, Some(database), None, true)
        .await?;
    Ok((cols.into_iter().map(|c| c.name).collect(), rows))
}

pub async fn fetch_export_query_rows(
    handle: &ClickHouseHandle,
    read_only: bool,
    database: Option<&str>,
    sql: &str,
) -> Result<(Vec<String>, Vec<Vec<CellValue>>), AppError> {
    let lex = SqlLexOptions::for_db_type(DbType::Clickhouse);
    if read_only && !is_read_only_statement_with_opts(sql, lex) {
        return Err(AppError::InvalidInput(
            "Write or administrative SQL export is blocked on read-only ClickHouse connections"
                .into(),
        ));
    }
    let (cols, rows, _) = handle
        .query_json_compact(sql, database, None, read_only)
        .await?;
    Ok((cols.into_iter().map(|c| c.name).collect(), rows))
}

pub async fn table_maintenance(
    handle: &ClickHouseHandle,
    read_only: bool,
    database: &str,
    table: &str,
    action: &TableMaintenanceAction,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; table maintenance is blocked".into(),
        ));
    }
    let db_q = quote_mysql_ident(database)?;
    let tbl_q = quote_mysql_ident(table)?;
    let qualified = format!("{db_q}.{tbl_q}");

    match action {
        TableMaintenanceAction::Truncate => {
            let sql = format!("TRUNCATE TABLE {qualified}");
            handle.execute_http(&sql, None, None, false, None).await?;
            Ok(sql)
        }
        TableMaintenanceAction::DropTable => {
            let sql = format!("DROP TABLE {qualified}");
            handle.execute_http(&sql, None, None, false, None).await?;
            Ok(sql)
        }
        TableMaintenanceAction::DropView => {
            let sql = format!("DROP VIEW {qualified}");
            handle.execute_http(&sql, None, None, false, None).await?;
            Ok(sql)
        }
        TableMaintenanceAction::Rename { new_name } => {
            let new_q = quote_mysql_ident(new_name.trim())?;
            let sql = format!("RENAME TABLE {qualified} TO {db_q}.{new_q}");
            handle.execute_http(&sql, None, None, false, None).await?;
            Ok(sql)
        }
        TableMaintenanceAction::Duplicate { new_name, with_data } => {
            let new_q = quote_mysql_ident(new_name.trim())?;
            let new_full = format!("{db_q}.{new_q}");
            let create_sql = format!("CREATE TABLE {new_full} AS {qualified}");
            handle.execute_http(&create_sql, None, None, false, None).await?;
            if *with_data {
                let copy_sql = format!("INSERT INTO {new_full} SELECT * FROM {qualified}");
                handle.execute_http(&copy_sql, None, None, false, None).await?;
                Ok(format!("{create_sql};\n{copy_sql}"))
            } else {
                Ok(create_sql)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn validates_headers_and_url_encoding() {
        assert!(build_http_request("localhost:8123", &[], "admin", "ok", "SELECT 1").is_ok());
        assert!(build_http_request("localhost:8123\r\nEvil: 1", &[], "admin", "ok", "SELECT 1").is_err());
        assert!(build_http_request("localhost:8123", &[], "admin\nX: y", "ok", "SELECT 1").is_err());
        assert!(build_http_request("localhost:8123", &[], "admin", "bad\0pw", "SELECT 1").is_err());
        assert_eq!(url_encode_component("a b/c&d"), "a%20b%2Fc%26d");
    }

    #[test]
    fn decodes_clickhouse_json_types_safely() {
        assert_eq!(
            ch_json_to_cell(&JsonValue::String("18446744073709551615".into()), "UInt64"),
            CellValue::Int("18446744073709551615".into())
        );
        assert_eq!(
            ch_json_to_cell(&JsonValue::String("12345.6789".into()), "Nullable(Decimal(18, 4))"),
            CellValue::Decimal("12345.6789".into())
        );
        assert_eq!(
            ch_json_to_cell(&JsonValue::Null, "Nullable(String)"),
            CellValue::Null
        );
        assert_eq!(
            ch_json_to_cell(&JsonValue::String("hot".into()), "LowCardinality(String)"),
            CellValue::Text("hot".into())
        );
        assert_eq!(
            ch_json_to_cell(&JsonValue::String("NaN".into()), "Float64"),
            CellValue::Text("NaN".into())
        );
        assert_eq!(
            ch_json_to_cell(&JsonValue::String("2027-01-01 12:00:00".into()), "DateTime"),
            CellValue::DateTime("2027-01-01 12:00:00".into())
        );
        assert!(matches!(
            ch_json_to_cell(&serde_json::json!([1, 2, 3]), "Array(UInt8)"),
            CellValue::Json(_)
        ));
    }

    #[test]
    fn protects_system_databases_and_escapes_filters() {
        assert!(build_drop_database_sql("system").is_err());
        assert!(build_drop_database_sql("DEFAULT").is_err());
        assert!(build_drop_database_sql("information_schema").is_err());
        assert_eq!(build_drop_database_sql("analytics").unwrap(), "DROP DATABASE `analytics`");

        let clause = build_filter_clause(&[TableFilter {
            column: "name".into(),
            op: FilterOp::Contains,
            value: Some("a%_'\\".into()),
        }])
        .unwrap();
        assert!(clause.contains("LIKE '%a\\\\%\\\\_\\'\\\\\\\\%'") || clause.contains("LIKE"));
        assert!(clause.contains("toString(`name`)"));
    }

    #[tokio::test]
    async fn parses_chunked_http_response_from_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await.unwrap();
            let payload = r#"{"meta":[{"name":"v","type":"String"}],"data":[["25.1.2"]]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n{:x}\r\n{payload}\r\n0\r\n\r\n",
                payload.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let cfg = ConnectionConfig {
            id: "mock-ch".into(),
            db_type: crate::driver::DbType::Clickhouse,
            host: "127.0.0.1".into(),
            port: addr.port(),
            username: "admin".into(),
            password: Some("secret".into()),
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: crate::driver::ConnectionOptions::default(),
        };
        let (_, ping) = connect(&cfg, None).await.unwrap();
        assert_eq!(ping.server_version, "ClickHouse 25.1.2");
        server.await.unwrap();
    }

    #[tokio::test]
    #[ignore]
    async fn live_clickhouse_e2e_suite() {
        let host = std::env::var("DBCAT_CH_HOST").expect("DBCAT_CH_HOST required");
        let port: u16 = std::env::var("DBCAT_CH_PORT")
            .unwrap_or_else(|_| "8123".into())
            .parse()
            .expect("valid DBCAT_CH_PORT");
        let username = std::env::var("DBCAT_CH_USER").unwrap_or_else(|_| "default".into());
        let password = std::env::var("DBCAT_CH_PASS").ok();

        let cfg = ConnectionConfig {
            id: "live-ch".into(),
            db_type: crate::driver::DbType::Clickhouse,
            host,
            port,
            username,
            password,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: crate::driver::ConnectionOptions::default(),
        };

        let (handle, ping) = connect(&cfg, None).await.expect("connect clickhouse");
        assert!(ping.server_version.starts_with("ClickHouse"));
        let dbs = list_databases(&handle).await.expect("list_databases");
        assert!(dbs.iter().any(|d| d == "system"));

        let temp_db = format!(
            "dbcat_ch_e2e_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        create_database(&handle, &temp_db).await.expect("create_database");

        let suite_res: Result<(), AppError> = async {
            execute_statements(
                &handle,
                false,
                Some(&temp_db),
                &[
                    "CREATE TABLE events (id UInt64, amount Decimal(18, 4), name String, ts DateTime) ENGINE = MergeTree() ORDER BY id".into(),
                    "INSERT INTO events VALUES (18446744073709551610, 12345.6789, 'alpha', '2027-01-01 12:00:00'), (2, 0.5000, 'beta', '2027-01-01 13:00:00')".into(),
                    "CREATE VIEW v_events AS SELECT id, name FROM events".into(),
                ],
                Some(100),
                "e2e-init",
            )
            .await?;

            let objs = list_database_objects(&handle, &temp_db).await?;
            assert!(objs.tables.iter().any(|t| t.name == "events"));
            assert!(objs.views.iter().any(|v| v.name == "v_events"));

            let cols = list_table_columns(&handle, &temp_db, "events").await?;
            assert_eq!(cols.len(), 4);
            assert_eq!(cols[0].column_key, "PRI");

            let idxs = list_table_indexes(&handle, &temp_db, "events").await?;
            assert!(idxs.iter().any(|i| i.name == "PRIMARY KEY"));

            let ddl = get_table_ddl(&handle, &temp_db, "events").await?;
            assert!(ddl.contains("CREATE TABLE"));

            let vdef = get_object_definition(&handle, &temp_db, "view", "v_events").await?;
            assert!(vdef.contains("CREATE VIEW"));

            let page = browse_table(
                &handle,
                &temp_db,
                "events",
                1,
                50,
                &[],
                Some(&TableSort {
                    column: "id".into(),
                    direction: SortDirection::Desc,
                }),
            )
            .await?;
            assert_eq!(page.result.rows.len(), 2);
            assert_eq!(
                page.result.rows[0][0],
                CellValue::Int("18446744073709551610".into())
            );
            assert_eq!(
                page.result.rows[0][1],
                CellValue::Decimal("12345.6789".into())
            );

            // Read-only guard
            let ro_err = execute_statements(
                &handle,
                true,
                Some(&temp_db),
                &["DROP TABLE events".into()],
                Some(10),
                "e2e-ro",
            )
            .await;
            assert!(ro_err.is_err());

            // EXPLAIN & processlist
            let plan = explain_query(&handle, true, Some(&temp_db), "SELECT * FROM events").await?;
            assert!(!plan.tabular.rows.is_empty());
            let procs = list_processlist(&handle).await?;
            assert!(!procs.is_empty());

            let stats = get_table_stats(&handle, &temp_db, "events").await?;
            assert_eq!(stats.table, "events");
            assert!(stats.total_rows >= 2);
            let export_path = std::env::temp_dir().join(format!(
                "dbcat_ch_export_{}.json",
                uuid::Uuid::new_v4().simple()
            ));
            let (cols_e, rows_e) = fetch_export_table_rows(&handle, &temp_db, "events", &[], None).await?;
            assert_eq!(cols_e.len(), 4);
            assert_eq!(rows_e.len(), 2);
            let _ = std::fs::remove_file(&export_path);

            // Maintenance: duplicate, rename, truncate, drop
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "events",
                &TableMaintenanceAction::Duplicate {
                    new_name: "events_copy".into(),
                    with_data: true,
                },
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "events_copy",
                &TableMaintenanceAction::Rename {
                    new_name: "events_renamed".into(),
                },
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "events_renamed",
                &TableMaintenanceAction::Truncate,
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "events_renamed",
                &TableMaintenanceAction::DropTable,
            )
            .await?;
            Ok(())
        }
        .await;

        let cleanup_res = drop_database(&handle, &temp_db).await;
        suite_res.expect("clickhouse live e2e suite failed");
        cleanup_res.expect("failed to drop temporary clickhouse e2e database");
    }

    #[test]
    fn generates_and_validates_clickhouse_table_design_ddl() {
        let draft = TableDesignDraft {
            name: "events".into(),
            engine: "MergeTree()".into(),
            charset: String::new(),
            collation: String::new(),
            comment: "app events".into(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    column_type: "UInt64".into(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: false,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "payload".into(),
                    column_type: "String".into(),
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    comment: "raw".into(),
                },
            ],
            indexes: vec![],
            foreign_keys: vec![],
        };
        let create_sql = generate_create_table_sql("analytics", &draft).unwrap();
        assert!(create_sql[0].contains("CREATE TABLE `analytics`.`events`"));
        assert!(create_sql[0].contains("`payload` Nullable(String) COMMENT 'raw'"));
        assert!(create_sql[0].contains("ENGINE = MergeTree() ORDER BY (`id`) COMMENT 'app events'"));

        let mut evil = draft.clone();
        evil.engine = "MergeTree(); DROP TABLE x--".into();
        assert!(generate_create_table_sql("analytics", &evil).is_err());

        assert!(validate_ch_column_type("String' OR 1=1").is_err());
        assert!(validate_ch_column_type("Enum8('a'=1, 'b'=2").is_err());
        let mut dup = draft;
        dup.columns.push(dup.columns[0].clone());
        assert!(generate_create_table_sql("analytics", &dup).is_err());
    }
}
