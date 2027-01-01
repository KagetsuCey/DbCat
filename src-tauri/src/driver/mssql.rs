use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::driver::{
    CellValue, ColumnDesign, ColumnInfo, ColumnMeta, ColumnValueInput, ConnectionConfig,
    DatabaseObjects, ExplainPlanResponse, FilterOp, ForeignKeyDesign, IndexDesign, IndexInfo,
    MutationResult, PingResult, ProcessInfo, QueryResultSet, RoutineInfo, SortDirection,
    TableDesignDraft, TableFilter, TableInfo, TableMaintenanceAction, TableMutation,
    TablePageResponse, TableSort, TlsMode,
};
use crate::error::AppError;

// TDS packet types
const PKT_SQL_BATCH: u8 = 0x01;
const PKT_TABULAR_RESULT: u8 = 0x04;
const PKT_LOGIN7: u8 = 0x10;
const PKT_PRELOGIN: u8 = 0x12;

// TDS packet status flags
const STATUS_NORMAL: u8 = 0x00;
const STATUS_EOM: u8 = 0x01;

// TDS Pre-Login encryption values
const ENCRYPT_OFF: u8 = 0x00; // login-only encryption
const ENCRYPT_ON: u8 = 0x01; // full-session encryption
const ENCRYPT_NOT_SUP: u8 = 0x02; // plaintext
const ENCRYPT_REQ: u8 = 0x03; // server requires encryption

// TDS token types
const TOK_RETURNSTATUS: u8 = 0x79;
const TOK_COLMETADATA: u8 = 0x81;
const TOK_ORDER: u8 = 0xA9;
const TOK_ERROR: u8 = 0xAA;
const TOK_INFO: u8 = 0xAB;
const TOK_RETURNVALUE: u8 = 0xAC;
const TOK_LOGINACK: u8 = 0xAD;
const TOK_ROW: u8 = 0xD1;
const TOK_NBCROW: u8 = 0xD2;
const TOK_ENVCHANGE: u8 = 0xE3;
const TOK_DONE: u8 = 0xFD;
const TOK_DONEPROC: u8 = 0xFE;
const TOK_DONEINPROC: u8 = 0xFF;

const DEFAULT_PACKET_SIZE: usize = 4096;
const MAX_TOKEN_STREAM_BYTES: usize = 64 * 1024 * 1024;
const PROTECTED_MSSQL_DBS: &[&str] = &["master", "tempdb", "model", "msdb"];
const PROTECTED_MSSQL_SCHEMAS: &[&str] = &["dbo", "guest", "sys", "information_schema"];

// ---------------------------------------------------------------------------
// Identifier / literal / safety helpers
// ---------------------------------------------------------------------------

pub fn quote_mssql_ident(ident: &str) -> Result<String, AppError> {
    if ident.is_empty() || ident.contains('\0') {
        return Err(AppError::InvalidInput(
            "SQL Server identifier cannot be empty or contain NUL".into(),
        ));
    }
    Ok(format!("[{}]", ident.replace(']', "]]")))
}

fn quote_mssql_string(value: &str) -> String {
    format!("N'{}'", value.replace('\'', "''"))
}

pub fn escape_like_pattern(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_' | '[') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn is_protected_database(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    PROTECTED_MSSQL_DBS.contains(&lower.as_str())
}

pub fn is_protected_schema(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    PROTECTED_MSSQL_SCHEMAS.contains(&lower.as_str()) || lower.starts_with("db_")
}

fn normalize_schema(schema: Option<&str>) -> &str {
    match schema.map(str::trim) {
        Some(s) if !s.is_empty() => s,
        _ => "dbo",
    }
}

/// Checks whether a T-SQL statement is strictly read-only.
pub fn is_read_only_tsql(sql: &str) -> bool {
    let stripped = strip_sql_comments(sql);
    // Reject multi-statement batches inside a single statement check so `SELECT 1; DROP TABLE t`
    // can never bypass read-only mode.
    if has_semicolon_outside_quotes(&stripped) {
        return false;
    }
    let mut iter = stripped.split_whitespace();
    let Some(first) = iter.next() else {
        return true;
    };
    let head = first.to_ascii_uppercase();
    let upper = stripped.to_ascii_uppercase();
    match head.as_str() {
        "SELECT" | "WITH" | "DECLARE" => {
            for kw in [
                "INSERT",
                "UPDATE",
                "DELETE",
                "MERGE",
                "DROP",
                "ALTER",
                "CREATE",
                "TRUNCATE",
                "EXEC",
                "EXECUTE",
                "SP_EXECUTESQL",
                "XP_CMDSHELL",
                "INTO",
                "KILL",
                "DBCC",
                "BACKUP",
                "RESTORE",
                "SHUTDOWN",
                "RECONFIGURE",
                "GRANT",
                "REVOKE",
                "DENY",
                "BULK",
                "OPENROWSET",
                "OPENDATASOURCE",
                "OPENQUERY",
                "WAITFOR",
                "WRITETEXT",
                "UPDATETEXT",
                "READTEXT",
                "CHECKPOINT",
                "USE",
                "SET",
                "BEGIN",
                "COMMIT",
                "ROLLBACK",
                "SAVE",
                "PRINT",
                "RAISERROR",
                "THROW",
            ] {
                if kw == "INTO" {
                    if matches!(head.as_str(), "SELECT" | "WITH")
                        && has_keyword_outside_quotes(&stripped, "INTO")
                    {
                        return false;
                    }
                } else if upper.contains(kw) && has_keyword_outside_quotes(&stripped, kw) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

fn has_semicolon_outside_quotes(sql: &str) -> bool {
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_bracket = false;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if in_single {
            if ch == '\'' {
                if next == Some('\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                if next == Some('"') {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_bracket {
            if ch == ']' {
                if next == Some(']') {
                    i += 2;
                    continue;
                }
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '[' => in_bracket = true,
            ';' => {
                // Allow a single trailing semicolon with only whitespace after it.
                if chars[i + 1..].iter().any(|c| !c.is_whitespace()) {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn strip_sql_comments(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_bracket = false;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if in_single {
            out.push(ch);
            if ch == '\'' {
                if next == Some('\'') {
                    out.push('\'');
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            out.push(ch);
            if ch == '"' {
                if next == Some('"') {
                    out.push('"');
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_bracket {
            out.push(ch);
            if ch == ']' {
                if next == Some(']') {
                    out.push(']');
                    i += 2;
                    continue;
                }
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        if ch == '-' && next == Some('-') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if ch == '/' && next == Some('*') {
            i += 2;
            let mut depth = 1usize;
            while i < chars.len() && depth > 0 {
                let c = chars[i];
                let n = chars.get(i + 1).copied();
                if c == '/' && n == Some('*') {
                    depth += 1;
                    i += 2;
                } else if c == '*' && n == Some('/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
            continue;
        }
        if ch == '\'' {
            in_single = true;
        } else if ch == '"' {
            in_double = true;
        } else if ch == '[' {
            in_bracket = true;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn has_keyword_outside_quotes(sql: &str, keyword: &str) -> bool {
    let chars: Vec<char> = sql.chars().collect();
    let kw_chars: Vec<char> = keyword.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_bracket = false;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                if chars.get(i + 1) == Some(&'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_bracket {
            if ch == ']' {
                if chars.get(i + 1) == Some(&']') {
                    i += 2;
                    continue;
                }
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        if ch == '\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            i += 1;
            continue;
        }
        if ch == '[' {
            in_bracket = true;
            i += 1;
            continue;
        }
        if i + kw_chars.len() <= chars.len() {
            let prev_ok = i == 0 || !(chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_');
            let next_ok = i + kw_chars.len() == chars.len()
                || !(chars[i + kw_chars.len()].is_ascii_alphanumeric()
                    || chars[i + kw_chars.len()] == '_');
            if prev_ok
                && next_ok
                && chars[i..i + kw_chars.len()]
                    .iter()
                    .zip(kw_chars.iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Splits a T-SQL script on standalone `GO` lines outside strings and block comments.
pub fn split_tsql_batches(statements: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in statements {
        let mut current = Vec::new();
        let mut in_single = false;
        let mut block_depth: usize = 0;

        for line in stmt.lines() {
            if !in_single && block_depth == 0 && line.trim().eq_ignore_ascii_case("GO") {
                let joined = current.join("\n").trim().to_string();
                if !joined.is_empty() {
                    out.push(joined);
                }
                current.clear();
                continue;
            }
            // Update quote / nested block-comment state across the line.
            let chars: Vec<char> = line.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let c = chars[i];
                let n = chars.get(i + 1).copied();
                if block_depth > 0 {
                    if c == '/' && n == Some('*') {
                        block_depth += 1;
                        i += 2;
                    } else if c == '*' && n == Some('/') {
                        block_depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if in_single {
                    if c == '\'' {
                        if n == Some('\'') {
                            i += 2;
                            continue;
                        }
                        in_single = false;
                    }
                    i += 1;
                    continue;
                }
                if c == '-' && n == Some('-') {
                    break;
                }
                if c == '/' && n == Some('*') {
                    block_depth = 1;
                    i += 2;
                    continue;
                }
                if c == '\'' {
                    in_single = true;
                }
                i += 1;
            }
            current.push(line);
        }
        let joined = current.join("\n").trim().to_string();
        if !joined.is_empty() {
            out.push(joined);
        }
    }
    out
}

/// Obfuscates a UTF-16LE password for TDS LOGIN7: nibble-swap then XOR 0xA5.
pub fn obfuscate_tds_password(password: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(password.len() * 2);
    for unit in password.encode_utf16() {
        let [lo, hi] = unit.to_le_bytes();
        out.push(lo.rotate_right(4) ^ 0xA5);
        out.push(hi.rotate_right(4) ^ 0xA5);
    }
    out
}

// ---------------------------------------------------------------------------
// TLS helper (rustls + ring, custom CA, accept_invalid_certs, SNI override)
// ---------------------------------------------------------------------------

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
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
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
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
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

#[allow(deprecated)]
fn build_tls_connector(config: &ConnectionConfig) -> Result<TlsConnector, AppError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = if config.options.accept_invalid_certs {
        ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("MSSQL TLS init failed: {e}")))?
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
            .map_err(|e| AppError::Driver(format!("MSSQL TLS init failed: {e}")))?
            .with_root_certificates(root_store)
            .with_no_client_auth()
    };
    Ok(TlsConnector::from(Arc::new(tls_cfg)))
}

// ---------------------------------------------------------------------------
// TDS-in-PreLogin TLS adapter
// ---------------------------------------------------------------------------

struct TdsTlsAdapter<S> {
    inner: S,
    handshake: Arc<AtomicBool>,
    read_buf: Vec<u8>,
    read_pos: usize,
    pending_header: [u8; 8],
    header_filled: usize,
    remaining_pkt_bytes: usize,
    write_buf: Vec<u8>,
    write_pos: usize,
}

impl<S> TdsTlsAdapter<S> {
    fn new(inner: S, handshake: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            handshake,
            read_buf: Vec::new(),
            read_pos: 0,
            pending_header: [0u8; 8],
            header_filled: 0,
            remaining_pkt_bytes: 0,
            write_buf: Vec::new(),
            write_pos: 0,
        }
    }

    fn into_inner(self) -> S {
        self.inner
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for TdsTlsAdapter<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if !this.handshake.load(Ordering::Acquire) {
            // Drain any leftover bytes read during handshake before reading raw inner stream.
            if this.read_pos < this.read_buf.len() {
                let n = (this.read_buf.len() - this.read_pos).min(buf.remaining());
                buf.put_slice(&this.read_buf[this.read_pos..this.read_pos + n]);
                this.read_pos += n;
                if this.read_pos == this.read_buf.len() {
                    this.read_buf.clear();
                    this.read_pos = 0;
                }
                return Poll::Ready(Ok(()));
            }
            return Pin::new(&mut this.inner).poll_read(cx, buf);
        }

        loop {
            if this.read_pos < this.read_buf.len() {
                let n = (this.read_buf.len() - this.read_pos).min(buf.remaining());
                buf.put_slice(&this.read_buf[this.read_pos..this.read_pos + n]);
                this.read_pos += n;
                if this.read_pos == this.read_buf.len() {
                    this.read_buf.clear();
                    this.read_pos = 0;
                }
                return Poll::Ready(Ok(()));
            }

            if this.remaining_pkt_bytes == 0 {
                while this.header_filled < 8 {
                    let mut tmp = ReadBuf::new(&mut this.pending_header[this.header_filled..]);
                    match Pin::new(&mut this.inner).poll_read(cx, &mut tmp) {
                        Poll::Pending => return Poll::Pending,
                        Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                        Poll::Ready(Ok(())) => {
                            let n = tmp.filled().len();
                            if n == 0 {
                                return Poll::Ready(Ok(()));
                            }
                            this.header_filled += n;
                        }
                    }
                }
                let pkt_len =
                    u16::from_be_bytes([this.pending_header[2], this.pending_header[3]]) as usize;
                this.header_filled = 0;
                if pkt_len < 8 {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Invalid TDS TLS wrapper packet length: {pkt_len}"),
                    )));
                }
                this.remaining_pkt_bytes = pkt_len - 8;
                continue;
            }

            let to_read = this.remaining_pkt_bytes.min(buf.remaining());
            let mut chunk = vec![0u8; to_read];
            let mut tmp = ReadBuf::new(&mut chunk);
            match Pin::new(&mut this.inner).poll_read(cx, &mut tmp) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {
                    let n = tmp.filled().len();
                    if n == 0 {
                        return Poll::Ready(Ok(()));
                    }
                    this.remaining_pkt_bytes -= n;
                    buf.put_slice(&chunk[..n]);
                    return Poll::Ready(Ok(()));
                }
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TdsTlsAdapter<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if !this.handshake.load(Ordering::Acquire) {
            return Pin::new(&mut this.inner).poll_write(cx, data);
        }

        if this.write_pos < this.write_buf.len() {
            while this.write_pos < this.write_buf.len() {
                match Pin::new(&mut this.inner).poll_write(cx, &this.write_buf[this.write_pos..]) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Ready(Ok(0)) => {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "TDS TLS wrapper write returned 0",
                        )));
                    }
                    Poll::Ready(Ok(n)) => this.write_pos += n,
                }
            }
            this.write_buf.clear();
            this.write_pos = 0;
        }

        let chunk_len = data.len().min(DEFAULT_PACKET_SIZE - 8);
        let total_len = (chunk_len + 8) as u16;
        let status = if chunk_len == data.len() {
            STATUS_EOM
        } else {
            STATUS_NORMAL
        };
        let mut pkt = Vec::with_capacity(chunk_len + 8);
        pkt.push(PKT_PRELOGIN);
        pkt.push(status);
        pkt.extend_from_slice(&total_len.to_be_bytes());
        pkt.extend_from_slice(&[0x00, 0x00, 0x01, 0x00]);
        pkt.extend_from_slice(&data[..chunk_len]);

        let mut written = 0usize;
        while written < pkt.len() {
            match Pin::new(&mut this.inner).poll_write(cx, &pkt[written..]) {
                Poll::Pending => {
                    this.write_buf = pkt[written..].to_vec();
                    this.write_pos = 0;
                    return Poll::Ready(Ok(chunk_len));
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "TDS TLS wrapper write returned 0",
                    )));
                }
                Poll::Ready(Ok(n)) => written += n,
            }
        }
        Poll::Ready(Ok(chunk_len))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        while this.write_pos < this.write_buf.len() {
            match Pin::new(&mut this.inner).poll_write(cx, &this.write_buf[this.write_pos..]) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "TDS TLS wrapper flush returned 0",
                    )));
                }
                Poll::Ready(Ok(n)) => this.write_pos += n,
            }
        }
        this.write_buf.clear();
        this.write_pos = 0;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

enum TdsStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TdsTlsAdapter<TcpStream>>>),
}

impl TdsStream {
    async fn read_exact_bytes(&mut self, buf: &mut [u8]) -> Result<(), AppError> {
        match self {
            Self::Plain(s) => s
                .read_exact(buf)
                .await
                .map(|_| ())
                .map_err(|e| AppError::Driver(format!("MSSQL read failed: {e}"))),
            Self::Tls(s) => s
                .read_exact(buf)
                .await
                .map(|_| ())
                .map_err(|e| AppError::Driver(format!("MSSQL TLS read failed: {e}"))),
        }
    }

    async fn write_all_bytes(&mut self, buf: &[u8]) -> Result<(), AppError> {
        match self {
            Self::Plain(s) => {
                s.write_all(buf)
                    .await
                    .map_err(|e| AppError::Driver(format!("MSSQL write failed: {e}")))?;
                s.flush()
                    .await
                    .map_err(|e| AppError::Driver(format!("MSSQL flush failed: {e}")))
            }
            Self::Tls(s) => {
                s.write_all(buf)
                    .await
                    .map_err(|e| AppError::Driver(format!("MSSQL TLS write failed: {e}")))?;
                s.flush()
                    .await
                    .map_err(|e| AppError::Driver(format!("MSSQL TLS flush failed: {e}")))
            }
        }
    }

    async fn shutdown(&mut self) {
        match self {
            Self::Plain(s) => {
                let _ = s.shutdown().await;
            }
            Self::Tls(s) => {
                let _ = s.shutdown().await;
            }
        }
    }

    fn downgrade_login_only(self) -> Self {
        match self {
            Self::Tls(tls) => {
                let (adapter, _) = tls.into_inner();
                Self::Plain(adapter.into_inner())
            }
            other => other,
        }
    }
}

// ---------------------------------------------------------------------------
// Pre-Login & LOGIN7 encoding
// ---------------------------------------------------------------------------

pub fn encode_prelogin_packet(encryption: u8) -> Vec<u8> {
    // 5 options * 5 bytes + 1 terminator = 26 bytes option header
    let hdr_len = 26u16;
    let ver_off = hdr_len;
    let enc_off = ver_off + 6;
    let inst_off = enc_off + 1;
    let tid_off = inst_off + 1;
    let mars_off = tid_off + 4;

    let mut payload = Vec::with_capacity(40);
    // VERSION (0)
    payload.push(0x00);
    payload.extend_from_slice(&ver_off.to_be_bytes());
    payload.extend_from_slice(&6u16.to_be_bytes());
    // ENCRYPTION (1)
    payload.push(0x01);
    payload.extend_from_slice(&enc_off.to_be_bytes());
    payload.extend_from_slice(&1u16.to_be_bytes());
    // INSTOPT (2)
    payload.push(0x02);
    payload.extend_from_slice(&inst_off.to_be_bytes());
    payload.extend_from_slice(&1u16.to_be_bytes());
    // THREADID (3)
    payload.push(0x03);
    payload.extend_from_slice(&tid_off.to_be_bytes());
    payload.extend_from_slice(&4u16.to_be_bytes());
    // MARS (4)
    payload.push(0x04);
    payload.extend_from_slice(&mars_off.to_be_bytes());
    payload.extend_from_slice(&1u16.to_be_bytes());
    // TERMINATOR
    payload.push(0xFF);

    // Data
    payload.extend_from_slice(&[0x0F, 0x00, 0x00, 0x00, 0x00, 0x00]); // VERSION
    payload.push(encryption); // ENCRYPTION
    payload.push(0x00); // INSTOPT empty
    payload.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // THREADID
    payload.push(0x00); // MARS off

    payload
}

pub fn decode_prelogin_encryption(payload: &[u8]) -> Result<u8, AppError> {
    let mut pos = 0usize;
    while pos < payload.len() {
        let token = payload[pos];
        if token == 0xFF {
            return Ok(ENCRYPT_NOT_SUP);
        }
        if pos + 5 > payload.len() {
            return Err(AppError::Driver("Truncated MSSQL Pre-Login response".into()));
        }
        let offset = u16::from_be_bytes([payload[pos + 1], payload[pos + 2]]) as usize;
        let len = u16::from_be_bytes([payload[pos + 3], payload[pos + 4]]) as usize;
        if token == 0x01 {
            if len >= 1 && offset < payload.len() {
                return Ok(payload[offset]);
            }
            return Err(AppError::Driver(
                "Invalid ENCRYPTION token in MSSQL Pre-Login response".into(),
            ));
        }
        pos += 5;
    }
    Ok(ENCRYPT_NOT_SUP)
}

fn push_utf16le(buf: &mut Vec<u8>, s: &str) -> u16 {
    let mut count = 0u16;
    for unit in s.encode_utf16() {
        buf.extend_from_slice(&unit.to_le_bytes());
        count = count.saturating_add(1);
    }
    count
}

fn encode_login7(
    host: &str,
    username: &str,
    password: &str,
    database: Option<&str>,
) -> Vec<u8> {
    const HEADER_LEN: usize = 94;
    let mut payload = vec![0u8; HEADER_LEN];
    let mut var = Vec::new();

    let append_str = |buf: &mut Vec<u8>, s: &str| -> (u16, u16) {
        let off = (HEADER_LEN + buf.len()) as u16;
        let cch = push_utf16le(buf, s);
        (off, cch)
    };

    let (ib_host, cch_host) = append_str(&mut var, "DbCat");
    let (ib_user, cch_user) = append_str(&mut var, username);

    let ib_pw = (HEADER_LEN + var.len()) as u16;
    let mut obf_pw = obfuscate_tds_password(password);
    let cch_pw = (obf_pw.len() / 2) as u16;
    var.extend_from_slice(&obf_pw);
    obf_pw.zeroize();

    let (ib_app, cch_app) = append_str(&mut var, "DbCat");
    let (ib_srv, cch_srv) = append_str(&mut var, host);
    let (ib_clt, cch_clt) = append_str(&mut var, "DbCat");
    let db_name = database.unwrap_or("").trim();
    let (ib_db, cch_db) = append_str(&mut var, db_name);

    let total_len = (HEADER_LEN + var.len()) as u32;
    payload[0..4].copy_from_slice(&total_len.to_le_bytes());
    payload[4..8].copy_from_slice(&0x7400_0004u32.to_le_bytes()); // TDS 7.4
    payload[8..12].copy_from_slice(&(DEFAULT_PACKET_SIZE as u32).to_le_bytes());
    payload[12..16].copy_from_slice(&0x0100_0000u32.to_le_bytes()); // ClientProgVer
    payload[16..20].copy_from_slice(&std::process::id().to_le_bytes());
    payload[20..24].copy_from_slice(&0u32.to_le_bytes()); // ConnectionID

    // OptionFlags1: fUseDB (0x20) | fSetLang (0x80) | optional fDatabase fatal (0x40)
    payload[24] = if db_name.is_empty() { 0xA0 } else { 0xE0 };
    payload[25] = 0x00; // OptionFlags2: SQL Server authentication
    payload[26] = 0x00; // TypeFlags
    payload[27] = 0x00; // OptionFlags3
    payload[28..32].copy_from_slice(&0i32.to_le_bytes()); // ClientTimeZone
    payload[32..36].copy_from_slice(&0x0000_0409u32.to_le_bytes()); // en-US

    let put_pair = |buf: &mut [u8], pos: usize, off: u16, len: u16| {
        buf[pos..pos + 2].copy_from_slice(&off.to_le_bytes());
        buf[pos + 2..pos + 4].copy_from_slice(&len.to_le_bytes());
    };
    put_pair(&mut payload, 36, ib_host, cch_host);
    put_pair(&mut payload, 40, ib_user, cch_user);
    put_pair(&mut payload, 44, ib_pw, cch_pw);
    put_pair(&mut payload, 48, ib_app, cch_app);
    put_pair(&mut payload, 52, ib_srv, cch_srv);
    put_pair(&mut payload, 56, 0, 0); // Extension
    put_pair(&mut payload, 60, ib_clt, cch_clt);
    put_pair(&mut payload, 64, 0, 0); // Language
    put_pair(&mut payload, 68, ib_db, cch_db);
    // ClientID (72..78) left zero
    put_pair(&mut payload, 78, 0, 0); // SSPI
    put_pair(&mut payload, 82, 0, 0); // AtchDBFile
    put_pair(&mut payload, 86, 0, 0); // ChangePassword

    payload.extend_from_slice(&var);
    var.zeroize();
    payload
}

fn encode_sql_batch(sql: &str, txn_descriptor: u64) -> Vec<u8> {
    let mut payload = Vec::with_capacity(22 + sql.len() * 2);
    // ALL_HEADERS with Transaction Descriptor (TDS 7.2+)
    payload.extend_from_slice(&22u32.to_le_bytes()); // TotalLength
    payload.extend_from_slice(&18u32.to_le_bytes()); // HeaderLength
    payload.extend_from_slice(&0x0002u16.to_le_bytes()); // TransactionDescriptor header type
    payload.extend_from_slice(&txn_descriptor.to_le_bytes()); // TransactionDescriptor
    payload.extend_from_slice(&1u32.to_le_bytes()); // OutstandingRequestCount
    push_utf16le(&mut payload, sql);
    payload
}

// ---------------------------------------------------------------------------
// TDS Token Stream Decoder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum TdsType {
    Null,
    Int1,
    Bit,
    Int2,
    Int4,
    Int8,
    Flt4,
    Flt8,
    Money,
    Money4,
    DateTime,
    DateTime4,
    Guid,
    IntN(u8),
    BitN,
    FltN(u8),
    MoneyN(u8),
    DateTimeN(u8),
    DecimalN { precision: u8, scale: u8 },
    DateN,
    TimeN(u8),
    DateTime2N(u8),
    DateTimeOffsetN(u8),
    FixedChar,
    ByteLenVarChar,
    VarChar { is_plp: bool },
    FixedNChar,
    NVarChar { is_plp: bool },
    FixedBinary,
    ByteLenVarBinary,
    VarBinary { is_plp: bool },
    Xml,
    Text,
    NText,
    Image,
    SsVariant,
}

impl TdsType {
    fn display_name(&self) -> String {
        match self {
            Self::Null => "null".into(),
            Self::Int1 => "tinyint".into(),
            Self::Bit | Self::BitN => "bit".into(),
            Self::Int2 => "smallint".into(),
            Self::Int4 => "int".into(),
            Self::Int8 => "bigint".into(),
            Self::IntN(1) => "tinyint".into(),
            Self::IntN(2) => "smallint".into(),
            Self::IntN(4) => "int".into(),
            Self::IntN(8) => "bigint".into(),
            Self::IntN(_) => "int".into(),
            Self::Flt4 | Self::FltN(4) => "real".into(),
            Self::Flt8 | Self::FltN(_) => "float".into(),
            Self::Money | Self::MoneyN(8) => "money".into(),
            Self::Money4 | Self::MoneyN(_) => "smallmoney".into(),
            Self::DateTime | Self::DateTimeN(8) => "datetime".into(),
            Self::DateTime4 | Self::DateTimeN(_) => "smalldatetime".into(),
            Self::Guid => "uniqueidentifier".into(),
            Self::DecimalN { precision, scale, .. } => format!("decimal({precision},{scale})"),
            Self::DateN => "date".into(),
            Self::TimeN(s) => format!("time({s})"),
            Self::DateTime2N(s) => format!("datetime2({s})"),
            Self::DateTimeOffsetN(s) => format!("datetimeoffset({s})"),
            Self::FixedChar => "char".into(),
            Self::ByteLenVarChar | Self::VarChar { is_plp: false } => "varchar".into(),
            Self::VarChar { is_plp: true } => "varchar(max)".into(),
            Self::FixedNChar => "nchar".into(),
            Self::NVarChar { is_plp: true } => "nvarchar(max)".into(),
            Self::NVarChar { .. } => "nvarchar".into(),
            Self::FixedBinary => "binary".into(),
            Self::ByteLenVarBinary | Self::VarBinary { is_plp: false } => "varbinary".into(),
            Self::VarBinary { is_plp: true } => "varbinary(max)".into(),
            Self::Xml => "xml".into(),
            Self::Text => "text".into(),
            Self::NText => "ntext".into(),
            Self::Image => "image".into(),
            Self::SsVariant => "sql_variant".into(),
        }
    }
}

#[derive(Debug, Clone)]
struct ColDesc {
    name: String,
    nullable: bool,
    ty: TdsType,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Result<u8, AppError> {
        if self.pos >= self.data.len() {
            return Err(AppError::Driver("Unexpected EOF in TDS token stream".into()));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_u16_le(&mut self) -> Result<u16, AppError> {
        let s = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn read_u32_le(&mut self) -> Result<u32, AppError> {
        let s = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_i32_le(&mut self) -> Result<i32, AppError> {
        let s = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u64_le(&mut self) -> Result<u64, AppError> {
        let s = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_i64_le(&mut self) -> Result<i64, AppError> {
        Ok(self.read_u64_le()? as i64)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], AppError> {
        if self.pos + len > self.data.len() {
            return Err(AppError::Driver("Unexpected EOF in TDS token stream".into()));
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_b_varchar(&mut self) -> Result<String, AppError> {
        let cch = self.read_u8()? as usize;
        let bytes = self.read_bytes(cch * 2)?;
        Ok(decode_utf16le(bytes))
    }

    fn read_us_varchar(&mut self) -> Result<String, AppError> {
        let cch = self.read_u16_le()? as usize;
        let bytes = self.read_bytes(cch * 2)?;
        Ok(decode_utf16le(bytes))
    }

    fn read_plp(&mut self) -> Result<Option<Vec<u8>>, AppError> {
        let total = self.read_u64_le()?;
        if total == 0xFFFF_FFFF_FFFF_FFFF {
            return Ok(None);
        }
        let mut out = if total != 0xFFFF_FFFF_FFFF_FFFE && total < 16 * 1024 * 1024 {
            Vec::with_capacity(total as usize)
        } else {
            Vec::new()
        };
        loop {
            let chunk_len = self.read_u32_le()? as usize;
            if chunk_len == 0 {
                break;
            }
            let chunk = self.read_bytes(chunk_len)?;
            if out.len() + chunk.len() > MAX_TOKEN_STREAM_BYTES {
                return Err(AppError::Driver("MSSQL PLP value exceeds 64 MB limit".into()));
            }
            out.extend_from_slice(chunk);
        }
        Ok(Some(out))
    }
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn decode_decimal(raw: &[u8], scale: u8) -> Result<String, AppError> {
    if raw.is_empty() {
        return Err(AppError::Driver("Empty MSSQL decimal payload".into()));
    }
    let sign = if raw[0] == 0 { "-" } else { "" };
    let mut mag: u128 = 0;
    for (idx, &b) in raw[1..].iter().enumerate() {
        if idx >= 16 {
            break;
        }
        mag |= (b as u128) << (idx * 8);
    }
    let digits = mag.to_string();
    let sc = scale as usize;
    if sc == 0 {
        return Ok(if mag == 0 {
            "0".into()
        } else {
            format!("{sign}{digits}")
        });
    }
    let formatted = if digits.len() <= sc {
        let zeros = "0".repeat(sc - digits.len());
        format!("0.{zeros}{digits}")
    } else {
        let split = digits.len() - sc;
        format!("{}.{}", &digits[..split], &digits[split..])
    };
    if mag == 0 {
        Ok(formatted)
    } else {
        Ok(format!("{sign}{formatted}"))
    }
}

fn decode_guid(raw: &[u8]) -> String {
    if raw.len() != 16 {
        return hex::encode(raw);
    }
    let d1 = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let d2 = u16::from_le_bytes([raw[4], raw[5]]);
    let d3 = u16::from_le_bytes([raw[6], raw[7]]);
    let mut d4 = [0u8; 8];
    d4.copy_from_slice(&raw[8..16]);
    Uuid::from_fields(d1, d2, d3, &d4).to_string()
}

fn decode_date(raw: &[u8]) -> Option<NaiveDate> {
    if raw.len() < 3 {
        return None;
    }
    let days = u32::from_le_bytes([raw[0], raw[1], raw[2], 0]) as i64;
    let epoch = NaiveDate::from_ymd_opt(1, 1, 1)?;
    epoch.checked_add_signed(chrono::Duration::days(days))
}

fn decode_time(raw: &[u8], scale: u8) -> Option<String> {
    if raw.len() > 8 {
        return None;
    }
    let mut ticks: u64 = 0;
    for (idx, &b) in raw.iter().enumerate() {
        ticks |= (b as u64) << (idx * 8);
    }
    let pow = 10u64.checked_pow(scale as u32)?;
    let nanos_per_tick = 1_000_000_000u64 / pow;
    let total_nanos = ticks.checked_mul(nanos_per_tick)?;
    let secs = (total_nanos / 1_000_000_000) as u32;
    let nanos = (total_nanos % 1_000_000_000) as u32;
    let t = NaiveTime::from_num_seconds_from_midnight_opt(secs, nanos)?;
    Some(if scale == 0 {
        t.format("%H:%M:%S").to_string()
    } else {
        t.format("%H:%M:%S%.f").to_string()
    })
}

fn decode_datetime(days: i32, ticks_300: u32) -> String {
    let epoch = NaiveDate::from_ymd_opt(1900, 1, 1).unwrap();
    let date = epoch
        .checked_add_signed(chrono::Duration::days(days as i64))
        .unwrap_or(epoch);
    let ms = ((ticks_300 as u64) * 1000 + 150) / 300;
    let secs = (ms / 1000) as u32;
    let rem_ms = (ms % 1000) as u32;
    let time = NaiveTime::from_num_seconds_from_midnight_opt(secs.min(86_399), rem_ms * 1_000_000)
        .unwrap_or_default();
    NaiveDateTime::new(date, time)
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

fn decode_col_type(cur: &mut Cursor<'_>) -> Result<TdsType, AppError> {
    let tid = cur.read_u8()?;
    Ok(match tid {
        0x1F => TdsType::Null,
        0x30 => TdsType::Int1,
        0x32 => TdsType::Bit,
        0x34 => TdsType::Int2,
        0x38 => TdsType::Int4,
        0x3A => TdsType::DateTime4,
        0x3B => TdsType::Flt4,
        0x3C => TdsType::Money,
        0x3D => TdsType::DateTime,
        0x3E => TdsType::Flt8,
        0x7A => TdsType::Money4,
        0x7F => TdsType::Int8,
        0x24 => {
            let _ = cur.read_u8()?;
            TdsType::Guid
        }
        0x26 => TdsType::IntN(cur.read_u8()?),
        0x68 => {
            let _ = cur.read_u8()?;
            TdsType::BitN
        }
        0x6D => TdsType::FltN(cur.read_u8()?),
        0x6E => TdsType::MoneyN(cur.read_u8()?),
        0x6F => TdsType::DateTimeN(cur.read_u8()?),
        0x6A | 0x6C => {
            let _max_len = cur.read_u8()?;
            let precision = cur.read_u8()?;
            let scale = cur.read_u8()?;
            TdsType::DecimalN { precision, scale }
        }
        0x28 => TdsType::DateN,
        0x29 => TdsType::TimeN(cur.read_u8()?),
        0x2A => TdsType::DateTime2N(cur.read_u8()?),
        0x2B => TdsType::DateTimeOffsetN(cur.read_u8()?),
        0x2F | 0x27 => {
            let _max_len = cur.read_u8()?;
            TdsType::ByteLenVarChar
        }
        0x2D | 0x25 => {
            let _max_len = cur.read_u8()?;
            TdsType::ByteLenVarBinary
        }
        0xA5 => {
            let max_len = cur.read_u16_le()?;
            TdsType::VarBinary {
                is_plp: max_len == 0xFFFF,
            }
        }
        0xAD => {
            let _max_len = cur.read_u16_le()?;
            TdsType::FixedBinary
        }
        0xA7 => {
            let max_len = cur.read_u16_le()?;
            let _collation = cur.read_bytes(5)?;
            TdsType::VarChar {
                is_plp: max_len == 0xFFFF,
            }
        }
        0xAF => {
            let _max_len = cur.read_u16_le()?;
            let _collation = cur.read_bytes(5)?;
            TdsType::FixedChar
        }
        0xE7 => {
            let max_len = cur.read_u16_le()?;
            let _collation = cur.read_bytes(5)?;
            TdsType::NVarChar {
                is_plp: max_len == 0xFFFF,
            }
        }
        0xEF => {
            let _max_len = cur.read_u16_le()?;
            let _collation = cur.read_bytes(5)?;
            TdsType::FixedNChar
        }
        0xF1 => {
            let schema_present = cur.read_u8()?;
            if schema_present == 1 {
                let _db = cur.read_b_varchar()?;
                let _owner = cur.read_b_varchar()?;
                let _coll = cur.read_us_varchar()?;
            }
            TdsType::Xml
        }
        0x23 => {
            let _max_len = cur.read_u32_le()?;
            let _collation = cur.read_bytes(5)?;
            let parts = cur.read_u8()?;
            for _ in 0..parts {
                let _ = cur.read_us_varchar()?;
            }
            TdsType::Text
        }
        0x63 => {
            let _max_len = cur.read_u32_le()?;
            let _collation = cur.read_bytes(5)?;
            let parts = cur.read_u8()?;
            for _ in 0..parts {
                let _ = cur.read_us_varchar()?;
            }
            TdsType::NText
        }
        0x22 => {
            let _max_len = cur.read_u32_le()?;
            let parts = cur.read_u8()?;
            for _ in 0..parts {
                let _ = cur.read_us_varchar()?;
            }
            TdsType::Image
        }
        0x62 => {
            let _max_len = cur.read_u32_le()?;
            TdsType::SsVariant
        }
        other => {
            return Err(AppError::Driver(format!(
                "Unsupported TDS column type: 0x{other:02X}"
            )));
        }
    })
}

fn decode_value(cur: &mut Cursor<'_>, ty: &TdsType) -> Result<CellValue, AppError> {
    Ok(match ty {
        TdsType::Null => CellValue::Null,
        TdsType::Int1 => CellValue::Int(cur.read_u8()?.to_string()),
        TdsType::Bit => CellValue::Bool(cur.read_u8()? != 0),
        TdsType::Int2 => {
            let b = cur.read_bytes(2)?;
            CellValue::Int(i16::from_le_bytes([b[0], b[1]]).to_string())
        }
        TdsType::Int4 => CellValue::Int(cur.read_i32_le()?.to_string()),
        TdsType::Int8 => CellValue::Int(cur.read_i64_le()?.to_string()),
        TdsType::Flt4 => {
            let b = cur.read_bytes(4)?;
            CellValue::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
        }
        TdsType::Flt8 => {
            let b = cur.read_bytes(8)?;
            let mut arr = [0u8; 8];
            arr.copy_from_slice(b);
            CellValue::Float(f64::from_le_bytes(arr))
        }
        TdsType::Money4 => {
            let v = cur.read_i32_le()?;
            CellValue::Decimal(format_scaled_i128(v as i128, 4))
        }
        TdsType::Money => {
            let hi = cur.read_i32_le()? as i64;
            let lo = cur.read_u32_le()? as i64;
            let raw = (hi << 32) | lo;
            CellValue::Decimal(format_scaled_i128(raw as i128, 4))
        }
        TdsType::DateTime4 => {
            let b = cur.read_bytes(4)?;
            let days = u16::from_le_bytes([b[0], b[1]]) as i32;
            let mins = u16::from_le_bytes([b[2], b[3]]) as u32;
            let epoch = NaiveDate::from_ymd_opt(1900, 1, 1).unwrap();
            let date = epoch
                .checked_add_signed(chrono::Duration::days(days as i64))
                .unwrap_or(epoch);
            let time = NaiveTime::from_num_seconds_from_midnight_opt(mins * 60, 0)
                .unwrap_or_default();
            CellValue::DateTime(NaiveDateTime::new(date, time).format("%Y-%m-%d %H:%M:%S").to_string())
        }
        TdsType::DateTime => {
            let days = cur.read_i32_le()?;
            let ticks = cur.read_u32_le()?;
            CellValue::DateTime(decode_datetime(days, ticks))
        }
        TdsType::Guid => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Text(decode_guid(raw))
            }
        }
        TdsType::IntN(_) => {
            let len = cur.read_u8()? as usize;
            match len {
                0 => CellValue::Null,
                1 => CellValue::Int(cur.read_u8()?.to_string()),
                2 => {
                    let b = cur.read_bytes(2)?;
                    CellValue::Int(i16::from_le_bytes([b[0], b[1]]).to_string())
                }
                4 => CellValue::Int(cur.read_i32_le()?.to_string()),
                8 => CellValue::Int(cur.read_i64_le()?.to_string()),
                _ => {
                    let raw = cur.read_bytes(len)?;
                    CellValue::Bytes(hex::encode(raw))
                }
            }
        }
        TdsType::BitN => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                CellValue::Bool(cur.read_u8()? != 0)
            }
        }
        TdsType::FltN(_) => {
            let len = cur.read_u8()? as usize;
            match len {
                0 => CellValue::Null,
                4 => {
                    let b = cur.read_bytes(4)?;
                    CellValue::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
                }
                8 => {
                    let b = cur.read_bytes(8)?;
                    let mut arr = [0u8; 8];
                    arr.copy_from_slice(b);
                    CellValue::Float(f64::from_le_bytes(arr))
                }
                _ => {
                    let _ = cur.read_bytes(len)?;
                    CellValue::Null
                }
            }
        }
        TdsType::MoneyN(_) => {
            let len = cur.read_u8()? as usize;
            match len {
                0 => CellValue::Null,
                4 => CellValue::Decimal(format_scaled_i128(cur.read_i32_le()? as i128, 4)),
                8 => {
                    let hi = cur.read_i32_le()? as i64;
                    let lo = cur.read_u32_le()? as i64;
                    CellValue::Decimal(format_scaled_i128(((hi << 32) | lo) as i128, 4))
                }
                _ => {
                    let _ = cur.read_bytes(len)?;
                    CellValue::Null
                }
            }
        }
        TdsType::DateTimeN(_) => {
            let len = cur.read_u8()? as usize;
            match len {
                0 => CellValue::Null,
                4 => {
                    let b = cur.read_bytes(4)?;
                    let days = u16::from_le_bytes([b[0], b[1]]) as i32;
                    let mins = u16::from_le_bytes([b[2], b[3]]) as u32;
                    let epoch = NaiveDate::from_ymd_opt(1900, 1, 1).unwrap();
                    let date = epoch
                        .checked_add_signed(chrono::Duration::days(days as i64))
                        .unwrap_or(epoch);
                    let time = NaiveTime::from_num_seconds_from_midnight_opt(mins * 60, 0)
                        .unwrap_or_default();
                    CellValue::DateTime(
                        NaiveDateTime::new(date, time)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string(),
                    )
                }
                8 => {
                    let days = cur.read_i32_le()?;
                    let ticks = cur.read_u32_le()?;
                    CellValue::DateTime(decode_datetime(days, ticks))
                }
                _ => {
                    let _ = cur.read_bytes(len)?;
                    CellValue::Null
                }
            }
        }
        TdsType::DecimalN { scale, .. } => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Decimal(decode_decimal(raw, *scale)?)
            }
        }
        TdsType::DateN => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                match decode_date(raw) {
                    Some(d) => CellValue::DateTime(d.format("%Y-%m-%d").to_string()),
                    None => CellValue::Null,
                }
            }
        }
        TdsType::TimeN(scale) => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                match decode_time(raw, *scale) {
                    Some(t) => CellValue::DateTime(t),
                    None => CellValue::Null,
                }
            }
        }
        TdsType::DateTime2N(scale) => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                if raw.len() < 3 {
                    CellValue::Null
                } else {
                    let time_part = &raw[..raw.len() - 3];
                    let date_part = &raw[raw.len() - 3..];
                    let d = decode_date(date_part)
                        .map(|v| v.format("%Y-%m-%d").to_string())
                        .unwrap_or_default();
                    let t = decode_time(time_part, *scale).unwrap_or_default();
                    CellValue::DateTime(format!("{d} {t}"))
                }
            }
        }
        TdsType::DateTimeOffsetN(scale) => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                if raw.len() < 5 {
                    CellValue::Null
                } else {
                    let time_part = &raw[..raw.len() - 5];
                    let date_part = &raw[raw.len() - 5..raw.len() - 2];
                    let off_mins =
                        i16::from_le_bytes([raw[raw.len() - 2], raw[raw.len() - 1]]) as i32;
                    let d = decode_date(date_part).unwrap_or_else(|| NaiveDate::from_ymd_opt(1, 1, 1).unwrap());
                    let t_str = decode_time(time_part, *scale).unwrap_or_else(|| "00:00:00".into());
                    let t = NaiveTime::parse_from_str(&t_str, "%H:%M:%S%.f")
                        .or_else(|_| NaiveTime::parse_from_str(&t_str, "%H:%M:%S"))
                        .unwrap_or_default();
                    let offset = FixedOffset::east_opt(off_mins * 60)
                        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
                    let dt = DateTime::<FixedOffset>::from_naive_utc_and_offset(
                        NaiveDateTime::new(d, t),
                        offset,
                    );
                    CellValue::DateTime(dt.to_rfc3339())
                }
            }
        }
        TdsType::ByteLenVarChar => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Text(String::from_utf8_lossy(raw).into_owned())
            }
        }
        TdsType::ByteLenVarBinary => {
            let len = cur.read_u8()? as usize;
            if len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Bytes(hex::encode(raw))
            }
        }
        TdsType::FixedChar | TdsType::VarChar { is_plp: false } => {
            let len = cur.read_u16_le()? as usize;
            if len == 0xFFFF {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Text(String::from_utf8_lossy(raw).into_owned())
            }
        }
        TdsType::VarChar { is_plp: true } => match cur.read_plp()? {
            None => CellValue::Null,
            Some(bytes) => CellValue::Text(String::from_utf8_lossy(&bytes).into_owned()),
        },
        TdsType::FixedNChar | TdsType::NVarChar { is_plp: false } => {
            let len = cur.read_u16_le()? as usize;
            if len == 0xFFFF {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Text(decode_utf16le(raw))
            }
        }
        TdsType::NVarChar { is_plp: true } | TdsType::Xml => match cur.read_plp()? {
            None => CellValue::Null,
            Some(bytes) => CellValue::Text(decode_utf16le(&bytes)),
        },
        TdsType::FixedBinary | TdsType::VarBinary { is_plp: false } => {
            let len = cur.read_u16_le()? as usize;
            if len == 0xFFFF {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(len)?;
                CellValue::Bytes(hex::encode(raw))
            }
        }
        TdsType::VarBinary { is_plp: true } => match cur.read_plp()? {
            None => CellValue::Null,
            Some(bytes) => CellValue::Bytes(hex::encode(&bytes)),
        },
        TdsType::Text | TdsType::NText | TdsType::Image => {
            let ptr_len = cur.read_u8()? as usize;
            if ptr_len == 0 {
                CellValue::Null
            } else {
                let _text_ptr = cur.read_bytes(ptr_len)?;
                let _ts = cur.read_bytes(8)?;
                let data_len = cur.read_u32_le()? as usize;
                let raw = cur.read_bytes(data_len)?;
                match ty {
                    TdsType::NText => CellValue::Text(decode_utf16le(raw)),
                    TdsType::Text => CellValue::Text(String::from_utf8_lossy(raw).into_owned()),
                    _ => CellValue::Bytes(hex::encode(raw)),
                }
            }
        }
        TdsType::SsVariant => {
            let total_len = cur.read_u32_le()? as usize;
            if total_len == 0 {
                CellValue::Null
            } else {
                let raw = cur.read_bytes(total_len)?;
                decode_ssvariant(raw)
            }
        }
    })
}

fn decode_ssvariant(raw: &[u8]) -> CellValue {
    if raw.len() < 2 {
        return CellValue::Bytes(hex::encode(raw));
    }
    let tid = raw[0];
    let prop_bytes = raw[1] as usize;
    let val_start = 2 + prop_bytes;
    if val_start > raw.len() {
        return CellValue::Bytes(hex::encode(raw));
    }
    let val = &raw[val_start..];
    match tid {
        0x30 if !val.is_empty() => CellValue::Int(val[0].to_string()),
        0x32 if !val.is_empty() => CellValue::Bool(val[0] != 0),
        0x34 if val.len() >= 2 => CellValue::Int(i16::from_le_bytes([val[0], val[1]]).to_string()),
        0x38 if val.len() >= 4 => {
            CellValue::Int(i32::from_le_bytes([val[0], val[1], val[2], val[3]]).to_string())
        }
        0x7F if val.len() >= 8 => {
            let mut a = [0u8; 8];
            a.copy_from_slice(&val[..8]);
            CellValue::Int(i64::from_le_bytes(a).to_string())
        }
        0xE7 | 0xEF => CellValue::Text(decode_utf16le(val)),
        0xA7 | 0xAF => CellValue::Text(String::from_utf8_lossy(val).into_owned()),
        0x24 => CellValue::Text(decode_guid(val)),
        _ => CellValue::Bytes(hex::encode(val)),
    }
}

fn format_scaled_i128(value: i128, scale: usize) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let mag = value.unsigned_abs().to_string();
    if scale == 0 {
        return format!("{sign}{mag}");
    }
    if mag.len() <= scale {
        format!("{sign}0.{}{mag}", "0".repeat(scale - mag.len()))
    } else {
        let split = mag.len() - scale;
        format!("{sign}{}.{}", &mag[..split], &mag[split..])
    }
}

// ---------------------------------------------------------------------------
// TDS Client
// ---------------------------------------------------------------------------

struct RawResultSet {
    columns: Vec<ColumnMeta>,
    rows: Vec<Vec<CellValue>>,
    affected_rows: u64,
    truncated: bool,
}

struct TokenResponse {
    result_sets: Vec<RawResultSet>,
    errors: Vec<String>,
    env_packet_size: Option<usize>,
    env_database: Option<String>,
    env_txn_descriptor: Option<u64>,
}

struct TdsClient {
    stream: TdsStream,
    packet_size: usize,
    packet_id: u8,
    current_db: Option<String>,
    server_version: String,
    spid: i32,
    txn_descriptor: u64,
}

impl TdsClient {
    async fn send_packet(&mut self, pkt_type: u8, payload: &[u8]) -> Result<(), AppError> {
        let max_body = self.packet_size.max(512) - 8;
        let chunks: Vec<&[u8]> = if payload.is_empty() {
            vec![&[]]
        } else {
            payload.chunks(max_body).collect()
        };
        for (i, chunk) in chunks.iter().enumerate() {
            let status = if i + 1 == chunks.len() {
                STATUS_EOM
            } else {
                STATUS_NORMAL
            };
            let len = (chunk.len() + 8) as u16;
            self.packet_id = self.packet_id.wrapping_add(1);
            let mut pkt = Vec::with_capacity(chunk.len() + 8);
            pkt.push(pkt_type);
            pkt.push(status);
            pkt.extend_from_slice(&len.to_be_bytes());
            pkt.extend_from_slice(&[0x00, 0x00]); // spid
            pkt.push(self.packet_id);
            pkt.push(0x00); // window
            pkt.extend_from_slice(chunk);
            self.stream.write_all_bytes(&pkt).await?;
        }
        Ok(())
    }

    async fn read_message(&mut self) -> Result<(u8, Vec<u8>), AppError> {
        let mut msg_type;
        let mut out = Vec::new();
        loop {
            let mut hdr = [0u8; 8];
            self.stream.read_exact_bytes(&mut hdr).await?;
            msg_type = hdr[0];
            let status = hdr[1];
            let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
            if len < 8 {
                return Err(AppError::Driver(format!("Invalid TDS packet length: {len}")));
            }
            let body_len = len - 8;
            if out.len() + body_len > MAX_TOKEN_STREAM_BYTES {
                return Err(AppError::Driver("MSSQL response exceeds 64 MB limit".into()));
            }
            let start = out.len();
            out.resize(start + body_len, 0);
            if body_len > 0 {
                self.stream.read_exact_bytes(&mut out[start..]).await?;
            }
            if status & STATUS_EOM != 0 {
                break;
            }
        }
        Ok((msg_type, out))
    }

    fn parse_token_stream(
        &mut self,
        payload: &[u8],
        max_rows: Option<usize>,
    ) -> Result<TokenResponse, AppError> {
        let mut cur = Cursor::new(payload);
        let mut resp = TokenResponse {
            result_sets: Vec::new(),
            errors: Vec::new(),
            env_packet_size: None,
            env_database: None,
            env_txn_descriptor: None,
        };
        let mut active_cols: Option<Vec<ColDesc>> = None;
        let mut active_rows: Vec<Vec<CellValue>> = Vec::new();
        let mut active_truncated = false;
        let mut active_affected = 0u64;

        let flush_active = |active_cols: &mut Option<Vec<ColDesc>>,
                            active_rows: &mut Vec<Vec<CellValue>>,
                            active_truncated: &mut bool,
                            active_affected: &mut u64,
                            out: &mut Vec<RawResultSet>| {
            if let Some(cols) = active_cols.take() {
                out.push(RawResultSet {
                    columns: cols
                        .into_iter()
                        .map(|c| ColumnMeta {
                            name: c.name,
                            data_type: c.ty.display_name(),
                            nullable: c.nullable,
                            table: String::new(),
                        })
                        .collect(),
                    rows: std::mem::take(active_rows),
                    affected_rows: *active_affected,
                    truncated: *active_truncated,
                });
                *active_truncated = false;
                *active_affected = 0;
            }
        };

        while cur.remaining() > 0 {
            let tok = cur.read_u8()?;
            match tok {
                TOK_COLMETADATA => {
                    flush_active(
                        &mut active_cols,
                        &mut active_rows,
                        &mut active_truncated,
                        &mut active_affected,
                        &mut resp.result_sets,
                    );
                    let count = cur.read_u16_le()?;
                    if count == 0xFFFF {
                        continue;
                    }
                    let mut cols = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        let _user_type = cur.read_u32_le()?;
                        let flags = cur.read_u16_le()?;
                        let ty = decode_col_type(&mut cur)?;
                        let name = cur.read_b_varchar()?;
                        cols.push(ColDesc {
                            name,
                            nullable: flags & 0x01 != 0,
                            ty,
                        });
                    }
                    active_cols = Some(cols);
                }
                TOK_ROW => {
                    let Some(cols) = active_cols.as_ref() else {
                        return Err(AppError::Driver("TDS ROW without COLMETADATA".into()));
                    };
                    let mut row = Vec::with_capacity(cols.len());
                    for col in cols {
                        row.push(decode_value(&mut cur, &col.ty)?);
                    }
                    if max_rows.is_none_or(|m| active_rows.len() < m) {
                        active_rows.push(row);
                    } else {
                        active_truncated = true;
                    }
                }
                TOK_NBCROW => {
                    let Some(cols) = active_cols.as_ref() else {
                        return Err(AppError::Driver("TDS NBCROW without COLMETADATA".into()));
                    };
                    let bitmap_len = cols.len().div_ceil(8);
                    let bitmap = cur.read_bytes(bitmap_len)?.to_vec();
                    let mut row = Vec::with_capacity(cols.len());
                    for (idx, col) in cols.iter().enumerate() {
                        let is_null = (bitmap[idx / 8] & (1 << (idx % 8))) != 0;
                        if is_null {
                            row.push(CellValue::Null);
                        } else {
                            row.push(decode_value(&mut cur, &col.ty)?);
                        }
                    }
                    if max_rows.is_none_or(|m| active_rows.len() < m) {
                        active_rows.push(row);
                    } else {
                        active_truncated = true;
                    }
                }
                TOK_ERROR | TOK_INFO => {
                    let len = cur.read_u16_le()? as usize;
                    let start = cur.pos;
                    let end = (start + len).min(cur.data.len());
                    let number = cur.read_i32_le()?;
                    let _state = cur.read_u8()?;
                    let _class = cur.read_u8()?;
                    let msg = cur.read_us_varchar()?;
                    cur.pos = end;
                    if tok == TOK_ERROR {
                        resp.errors.push(format!("MSSQL error {number}: {msg}"));
                    }
                }
                TOK_LOGINACK => {
                    let len = cur.read_u16_le()? as usize;
                    let end = (cur.pos + len).min(cur.data.len());
                    let _interface = cur.read_u8()?;
                    let _tds_ver = cur.read_u32_le()?;
                    let prog_name = cur.read_b_varchar()?;
                    if cur.pos + 4 <= end {
                        let maj = cur.read_u8()?;
                        let min = cur.read_u8()?;
                        let build_hi = cur.read_u8()?;
                        let build_lo = cur.read_u8()?;
                        let build = u16::from_be_bytes([build_hi, build_lo]);
                        self.server_version = format!("{prog_name} {maj}.{min}.{build}");
                    }
                    cur.pos = end;
                }
                TOK_ENVCHANGE => {
                    let len = cur.read_u16_le()? as usize;
                    let end = (cur.pos + len).min(cur.data.len());
                    let env_type = cur.read_u8()?;
                    match env_type {
                        1 => {
                            // Database changed
                            let new_db = cur.read_b_varchar()?;
                            let _old_db = cur.read_b_varchar()?;
                            if !new_db.is_empty() {
                                resp.env_database = Some(new_db);
                            }
                        }
                        4 => {
                            // Packet size changed
                            let new_sz = cur.read_b_varchar()?;
                            let _old_sz = cur.read_b_varchar()?;
                            if let Ok(sz) = new_sz.parse::<usize>() {
                                resp.env_packet_size = Some(sz.clamp(512, 32_767));
                            }
                        }
                        8 => {
                            // BeginTransaction
                            let vlen = cur.read_u8()? as usize;
                            if vlen == 8 {
                                resp.env_txn_descriptor = Some(cur.read_u64_le()?);
                            }
                        }
                        9 | 10 | 17 => {
                            // Commit / Rollback / DefectTransaction
                            resp.env_txn_descriptor = Some(0);
                        }
                        _ => {}
                    }
                    cur.pos = end;
                }
                TOK_DONE | TOK_DONEPROC | TOK_DONEINPROC => {
                    let status = cur.read_u16_le()?;
                    let _cur_cmd = cur.read_u16_le()?;
                    let row_count = cur.read_u64_le()?;
                    if status & 0x0010 != 0 {
                        // DONE_COUNT
                        active_affected = row_count;
                    }
                    if status & 0x0001 == 0 {
                        // Final DONE or DONEPROC closes active resultset (or emits affected_rows for DML).
                        if tok != TOK_DONEINPROC || active_cols.is_some() {
                            if active_cols.is_some() {
                                flush_active(
                                    &mut active_cols,
                                    &mut active_rows,
                                    &mut active_truncated,
                                    &mut active_affected,
                                    &mut resp.result_sets,
                                );
                            } else if status & 0x0010 != 0 && active_affected > 0 {
                                resp.result_sets.push(RawResultSet {
                                    columns: Vec::new(),
                                    rows: Vec::new(),
                                    affected_rows: active_affected,
                                    truncated: false,
                                });
                                active_affected = 0;
                            }
                        }
                    }
                }
                TOK_RETURNSTATUS => {
                    let _ = cur.read_i32_le()?;
                }
                TOK_ORDER => {
                    let len = cur.read_u16_le()? as usize;
                    cur.pos = (cur.pos + len).min(cur.data.len());
                }
                TOK_RETURNVALUE => {
                    let _ordinal = cur.read_u16_le()?;
                    let _name = cur.read_b_varchar()?;
                    let _status = cur.read_u8()?;
                    let _user_type = cur.read_u32_le()?;
                    let _flags = cur.read_u16_le()?;
                    let ty = decode_col_type(&mut cur)?;
                    let _ = decode_value(&mut cur, &ty)?;
                }
                other => {
                    return Err(AppError::Driver(format!(
                        "Unsupported TDS response token: 0x{other:02X}"
                    )));
                }
            }
        }

        flush_active(
            &mut active_cols,
            &mut active_rows,
            &mut active_truncated,
            &mut active_affected,
            &mut resp.result_sets,
        );
        if let Some(sz) = resp.env_packet_size {
            self.packet_size = sz;
        }
        if let Some(ref db) = resp.env_database {
            self.current_db = Some(db.clone());
        }
        if let Some(desc) = resp.env_txn_descriptor {
            self.txn_descriptor = desc;
        }
        Ok(resp)
    }

    async fn query_raw(
        &mut self,
        sql: &str,
        max_rows: Option<usize>,
    ) -> Result<Vec<RawResultSet>, AppError> {
        let payload = encode_sql_batch(sql, self.txn_descriptor);
        self.send_packet(PKT_SQL_BATCH, &payload).await?;
        let (pkt_type, body) = self.read_message().await?;
        if pkt_type != PKT_TABULAR_RESULT {
            return Err(AppError::Driver(format!(
                "Unexpected TDS reply packet type: 0x{pkt_type:02X}"
            )));
        }
        let parsed = self.parse_token_stream(&body, max_rows)?;
        if !parsed.errors.is_empty() {
            return Err(AppError::Driver(parsed.errors.join("; ")));
        }
        Ok(parsed.result_sets)
    }

    async fn ensure_database(&mut self, database: &str) -> Result<(), AppError> {
        let trimmed = database.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        if self
            .current_db
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case(trimmed))
        {
            return Ok(());
        }
        let sql = format!("USE {}", quote_mssql_ident(trimmed)?);
        let _ = self.query_raw(&sql, Some(0)).await?;
        self.current_db = Some(trimmed.to_string());
        Ok(())
    }

    async fn close(&mut self) {
        self.stream.shutdown().await;
    }
}

async fn open_tds_client(
    config: &ConnectionConfig,
    local_port: Option<u16>,
    database_override: Option<&str>,
) -> Result<TdsClient, AppError> {
    let connect_host = if local_port.is_some() {
        "127.0.0.1"
    } else {
        config.host.trim()
    };
    let connect_port = local_port.unwrap_or(config.port);
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let tcp = tokio::time::timeout(timeout_dur, TcpStream::connect((connect_host, connect_port)))
        .await
        .map_err(|_| {
            AppError::Driver(format!(
                "MSSQL TCP connect timed out after {}s ({connect_host}:{connect_port})",
                timeout_dur.as_secs()
            ))
        })?
        .map_err(|e| {
            AppError::Driver(format!(
                "MSSQL TCP connect failed ({connect_host}:{connect_port}): {e}"
            ))
        })?;
    let _ = tcp.set_nodelay(true);

    let mut plain = TdsClient {
        stream: TdsStream::Plain(tcp),
        packet_size: DEFAULT_PACKET_SIZE,
        packet_id: 0,
        current_db: None,
        server_version: "SQL Server".into(),
        spid: 0,
        txn_descriptor: 0,
    };

    // 1. Pre-Login
    let req_enc = match config.options.tls_mode {
        TlsMode::Disabled => ENCRYPT_NOT_SUP,
        TlsMode::Preferred | TlsMode::Required => ENCRYPT_ON,
    };
    plain
        .send_packet(PKT_PRELOGIN, &encode_prelogin_packet(req_enc))
        .await?;
    let (_reply_type, reply_body) = plain.read_message().await?;
    let server_enc = decode_prelogin_encryption(&reply_body)?;

    let (need_tls, login_only) = match (config.options.tls_mode, server_enc) {
        (TlsMode::Disabled, ENCRYPT_ON | ENCRYPT_REQ) => {
            return Err(AppError::Driver(
                "SQL Server requires TLS encryption; enable TLS mode in connection settings".into(),
            ));
        }
        (TlsMode::Disabled, ENCRYPT_OFF) => (true, true),
        (TlsMode::Disabled, _) => (false, false),
        (TlsMode::Required, ENCRYPT_NOT_SUP | ENCRYPT_OFF) => {
            return Err(AppError::Driver(
                "SQL Server does not support full-session TLS encryption".into(),
            ));
        }
        (TlsMode::Preferred, ENCRYPT_NOT_SUP) => (false, false),
        (TlsMode::Preferred, ENCRYPT_OFF) => (true, true),
        (TlsMode::Preferred | TlsMode::Required, _) => (true, false),
    };

    let tcp = match plain.stream {
        TdsStream::Plain(s) => s,
        _ => unreachable!(),
    };

    let stream = if need_tls {
        let connector = build_tls_connector(config)?;
        let sni_host = config.host.trim();
        let server_name = ServerName::try_from(sni_host.to_string()).map_err(|_| {
            AppError::InvalidInput(format!("Invalid TLS server name: {sni_host}"))
        })?;
        let handshake = Arc::new(AtomicBool::new(true));
        let adapter = TdsTlsAdapter::new(tcp, handshake.clone());
        let tls = connector
            .connect(server_name, adapter)
            .await
            .map_err(|e| AppError::Driver(format!("MSSQL TLS handshake failed: {e}")))?;
        handshake.store(false, Ordering::Release);
        TdsStream::Tls(Box::new(tls))
    } else {
        TdsStream::Plain(tcp)
    };

    let mut client = TdsClient {
        stream,
        packet_size: DEFAULT_PACKET_SIZE,
        packet_id: 1,
        current_db: None,
        server_version: "SQL Server".into(),
        spid: 0,
        txn_descriptor: 0,
    };

    // 2. LOGIN7
    let target_db = database_override.or(config.database.as_deref());
    let pw = config.password.as_deref().unwrap_or("");
    let mut login_payload = encode_login7(config.host.trim(), &config.username, pw, target_db);
    let send_res = client.send_packet(PKT_LOGIN7, &login_payload).await;
    login_payload.zeroize();
    send_res?;

    let (msg_type, body) = client.read_message().await?;
    if msg_type != PKT_TABULAR_RESULT {
        return Err(AppError::Driver(format!(
            "Unexpected TDS login reply type: 0x{msg_type:02X}"
        )));
    }
    let parsed = client.parse_token_stream(&body, Some(0))?;
    if !parsed.errors.is_empty() {
        return Err(AppError::Driver(parsed.errors.join("; ")));
    }

    if login_only {
        client.stream = client.stream.downgrade_login_only();
    }

    // Capture SPID for cancellation
    if let Ok(rs) = client.query_raw("SELECT CAST(@@SPID AS INT) AS spid", Some(1)).await {
        if let Some(CellValue::Int(s)) = rs
            .first()
            .and_then(|r| r.rows.first())
            .and_then(|row| row.first())
        {
            client.spid = s.parse::<i32>().unwrap_or(0);
        }
    }

    Ok(client)
}

// ---------------------------------------------------------------------------
// Public Handle & Driver API
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct MssqlHandle {
    pub config: Arc<ConnectionConfig>,
    pub local_port: Option<u16>,
    clients: Arc<Mutex<HashMap<String, Arc<Mutex<TdsClient>>>>>,
}

impl MssqlHandle {
    async fn client_for_db(&self, database: Option<&str>) -> Result<Arc<Mutex<TdsClient>>, AppError> {
        let key = database
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("master")
            .to_ascii_lowercase();
        {
            let guard = self.clients.lock().await;
            if let Some(c) = guard.get(&key) {
                return Ok(c.clone());
            }
        }
        let fresh = open_tds_client(
            &self.config,
            self.local_port,
            database.filter(|s| !s.trim().is_empty()),
        )
        .await?;
        let arc = Arc::new(Mutex::new(fresh));
        let mut guard = self.clients.lock().await;
        Ok(guard.entry(key).or_insert_with(|| arc.clone()).clone())
    }

    async fn drop_cached_db(&self, database: &str) {
        let key = database.trim().to_ascii_lowercase();
        let removed = {
            let mut guard = self.clients.lock().await;
            guard.remove(&key)
        };
        if let Some(c) = removed {
            c.lock().await.close().await;
        }
    }

    #[allow(dead_code)]
    async fn query_db(
        &self,
        database: Option<&str>,
        sql: &str,
        max_rows: Option<usize>,
    ) -> Result<Vec<RawResultSet>, AppError> {
        let client = self.client_for_db(database).await?;
        let res = {
            let mut c = client.lock().await;
            if let Some(db) = database {
                c.ensure_database(db).await?;
            }
            c.query_raw(sql, max_rows).await
        };
        if let Err(ref err) = res {
            let msg = err.to_string();
            if msg.contains("MSSQL read failed")
                || msg.contains("MSSQL write failed")
                || msg.contains("MSSQL flush failed")
                || msg.contains("MSSQL TLS")
            {
                let key = database
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("master");
                self.drop_cached_db(key).await;
                let fresh = self.client_for_db(database).await?;
                let mut c = fresh.lock().await;
                if let Some(db) = database {
                    c.ensure_database(db).await?;
                }
                return c.query_raw(sql, max_rows).await;
            }
        }
        res
    }

    pub async fn disconnect_all(&self) {
        let all: Vec<Arc<Mutex<TdsClient>>> = {
            let mut guard = self.clients.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for c in all {
            c.lock().await.close().await;
        }
    }
}

pub async fn connect(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<(MssqlHandle, PingResult), AppError> {
    let started = Instant::now();
    let mut client = open_tds_client(config, local_port, config.database.as_deref()).await?;
    let ver_rs = client.query_raw("SELECT @@VERSION AS v", Some(1)).await?;
    let raw_ver = cell_to_string(
        ver_rs
            .first()
            .and_then(|r| r.rows.first())
            .and_then(|row| row.first()),
    );
    let server_version = raw_ver
        .lines()
        .next()
        .unwrap_or(&client.server_version)
        .trim()
        .to_string();
    let latency_ms = started.elapsed().as_millis() as u64;
    let init_key = config
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("master")
        .to_ascii_lowercase();
    let mut map = HashMap::new();
    map.insert(init_key, Arc::new(Mutex::new(client)));
    Ok((
        MssqlHandle {
            config: Arc::new(config.clone()),
            local_port,
            clients: Arc::new(Mutex::new(map)),
        },
        PingResult {
            server_version,
            latency_ms,
        },
    ))
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let tunnel = crate::driver::tunnel::start_forwarder(config).await?;
    let local_port = tunnel.as_ref().map(|h| h.local_port);
    let timeout_dur =
        std::time::Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let res = tokio::time::timeout(timeout_dur, connect(config, local_port)).await;
    match res {
        Ok(Ok((handle, ping))) => {
            handle.disconnect_all().await;
            if let Some(t) = tunnel {
                t.shutdown().await;
            }
            Ok(ping)
        }
        Ok(Err(err)) => {
            if let Some(t) = tunnel {
                let t_err = t.last_error().await;
                t.shutdown().await;
                if let Some(te) = t_err {
                    return Err(AppError::Driver(format!("{te} (underlying: {err})")));
                }
            }
            Err(err)
        }
        Err(_) => {
            if let Some(t) = tunnel {
                let t_err = t.last_error().await;
                t.shutdown().await;
                if let Some(te) = t_err {
                    return Err(AppError::Driver(format!(
                        "{te} (timed out after {}s)",
                        timeout_dur.as_secs()
                    )));
                }
            }
            Err(AppError::Driver(format!(
                "MSSQL connection timed out after {}s",
                timeout_dur.as_secs()
            )))
        }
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
        Some(CellValue::Float(f)) => f.to_string(),
        Some(CellValue::Bool(b)) => b.to_string(),
        Some(CellValue::Null) | None => String::new(),
    }
}

fn cell_to_opt_string(cell: Option<&CellValue>) -> Option<String> {
    match cell {
        Some(CellValue::Null) | None => None,
        other => Some(cell_to_string(other)),
    }
}

fn cell_to_bool(cell: Option<&CellValue>) -> bool {
    match cell {
        Some(CellValue::Bool(b)) => *b,
        Some(CellValue::Int(s)) => s != "0",
        Some(CellValue::Text(s)) => matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}

pub async fn list_databases(handle: &MssqlHandle) -> Result<Vec<String>, AppError> {
    let client = handle.client_for_db(Some("master")).await?;
    let mut c = client.lock().await;
    let rs = c
        .query_raw(
            "SELECT name FROM sys.databases WHERE state = 0 ORDER BY name",
            Some(5000),
        )
        .await?;
    Ok(rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| cell_to_string(row.first()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default())
}

pub async fn create_database(
    handle: &MssqlHandle,
    read_only: bool,
    name: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot create database in read-only mode".into(),
        ));
    }
    let trimmed = name.trim();
    let sql = format!("CREATE DATABASE {}", quote_mssql_ident(trimmed)?);
    let client = handle.client_for_db(Some("master")).await?;
    let _ = client.lock().await.query_raw(&sql, Some(0)).await?;
    Ok(())
}

pub async fn drop_database(
    handle: &MssqlHandle,
    read_only: bool,
    name: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot drop database in read-only mode".into(),
        ));
    }
    let trimmed = name.trim();
    if is_protected_database(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop system database: {trimmed}"
        )));
    }
    handle.drop_cached_db(trimmed).await;
    let q = quote_mssql_ident(trimmed)?;
    let sql = format!(
        "ALTER DATABASE {q} SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE {q};"
    );
    let client = handle.client_for_db(Some("master")).await?;
    let _ = client.lock().await.query_raw(&sql, Some(0)).await?;
    Ok(())
}

pub async fn list_schemas(handle: &MssqlHandle, database: &str) -> Result<Vec<String>, AppError> {
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let rs = c
        .query_raw(
            "SELECT name FROM sys.schemas \
             WHERE principal_id = 1 OR (schema_id BETWEEN 5 AND 16383 AND name NOT LIKE 'db_%') \
             ORDER BY CASE WHEN name = 'dbo' THEN 0 ELSE 1 END, name",
            Some(2000),
        )
        .await?;
    let mut out: Vec<String> = rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| cell_to_string(row.first()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !out.iter().any(|s| s.eq_ignore_ascii_case("dbo")) {
        out.insert(0, "dbo".into());
    }
    Ok(out)
}

pub async fn create_schema(
    handle: &MssqlHandle,
    read_only: bool,
    database: &str,
    schema: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot create schema in read-only mode".into(),
        ));
    }
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let sql = format!("CREATE SCHEMA {}", quote_mssql_ident(schema.trim())?);
    let _ = c.query_raw(&sql, Some(0)).await?;
    Ok(())
}

pub async fn drop_schema(
    handle: &MssqlHandle,
    read_only: bool,
    database: &str,
    schema: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot drop schema in read-only mode".into(),
        ));
    }
    let trimmed = schema.trim();
    if is_protected_schema(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop protected schema: {trimmed}"
        )));
    }
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let sql = format!("DROP SCHEMA {}", quote_mssql_ident(trimmed)?);
    let _ = c.query_raw(&sql, Some(0)).await?;
    Ok(())
}

pub async fn list_database_objects(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
) -> Result<DatabaseObjects, AppError> {
    let sch = normalize_schema(schema);
    let sch_lit = quote_mssql_string(sch);
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;

    let tables_sql = format!(
        "SELECT t.name, CAST(SUM(CASE WHEN p.index_id IN (0, 1) THEN p.rows ELSE 0 END) AS NVARCHAR(32)) AS row_cnt, \
                CAST(ep.value AS NVARCHAR(4000)) AS comment \
         FROM sys.tables t \
         JOIN sys.schemas s ON t.schema_id = s.schema_id \
         LEFT JOIN sys.partitions p ON t.object_id = p.object_id \
         LEFT JOIN sys.extended_properties ep ON ep.major_id = t.object_id AND ep.minor_id = 0 AND ep.name = N'MS_Description' \
         WHERE s.name = {sch_lit} \
         GROUP BY t.name, CAST(ep.value AS NVARCHAR(4000)) \
         ORDER BY t.name"
    );
    let views_sql = format!(
        "SELECT v.name FROM sys.views v \
         JOIN sys.schemas s ON v.schema_id = s.schema_id \
         WHERE s.name = {sch_lit} ORDER BY v.name"
    );
    let routines_sql = format!(
        "SELECT o.name, CASE o.type WHEN 'P' THEN 'PROCEDURE' WHEN 'TR' THEN 'TRIGGER' ELSE 'FUNCTION' END AS rtype \
         FROM sys.objects o \
         JOIN sys.schemas s ON o.schema_id = s.schema_id \
         WHERE s.name = {sch_lit} AND o.type IN ('P', 'FN', 'IF', 'TF', 'TR') \
         ORDER BY rtype, o.name"
    );

    let tables_rs = c.query_raw(&tables_sql, Some(10_000)).await?;
    let views_rs = c.query_raw(&views_sql, Some(10_000)).await?;
    let routines_rs = c.query_raw(&routines_sql, Some(10_000)).await?;

    let tables = tables_rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| TableInfo {
                    name: cell_to_string(row.first()),
                    table_type: "BASE TABLE".into(),
                    engine: Some("SQL Server".into()),
                    table_rows: cell_to_opt_string(row.get(1)),
                    comment: cell_to_opt_string(row.get(2)),
                })
                .collect()
        })
        .unwrap_or_default();

    let views = views_rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| TableInfo {
                    name: cell_to_string(row.first()),
                    table_type: "VIEW".into(),
                    engine: None,
                    table_rows: None,
                    comment: None,
                })
                .collect()
        })
        .unwrap_or_default();

    let routines = routines_rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| RoutineInfo {
                    name: cell_to_string(row.first()),
                    routine_type: cell_to_string(row.get(1)),
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(DatabaseObjects {
        tables,
        views,
        routines,
    })
}

pub async fn list_table_columns(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let sch = normalize_schema(schema);
    let obj_ref = quote_mssql_string(&format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?));
    let sql = format!(
        "SELECT c.name, ty.name AS data_type, c.max_length, c.precision, c.scale, c.is_nullable, \
                c.is_identity, dc.definition AS default_val, \
                CASE WHEN pk.column_id IS NOT NULL THEN 'PRI' ELSE '' END AS col_key, \
                CAST(ep.value AS NVARCHAR(4000)) AS comment \
         FROM sys.columns c \
         JOIN sys.types ty ON c.user_type_id = ty.user_type_id \
         LEFT JOIN sys.default_constraints dc ON c.default_object_id = dc.object_id \
         LEFT JOIN ( \
             SELECT ic.object_id, ic.column_id FROM sys.indexes i \
             JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
             WHERE i.is_primary_key = 1 \
         ) pk ON pk.object_id = c.object_id AND pk.column_id = c.column_id \
         LEFT JOIN sys.extended_properties ep ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.name = N'MS_Description' \
         WHERE c.object_id = OBJECT_ID({obj_ref}) \
         ORDER BY c.column_id"
    );
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let rs = c.query_raw(&sql, Some(2000)).await?;

    Ok(rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| {
                    let data_type = cell_to_string(row.get(1));
                    let max_len = cell_to_string(row.get(2)).parse::<i32>().unwrap_or(0);
                    let prec = cell_to_string(row.get(3)).parse::<u8>().unwrap_or(0);
                    let scale = cell_to_string(row.get(4)).parse::<u8>().unwrap_or(0);
                    let col_type = format_mssql_col_type(&data_type, max_len, prec, scale);
                    let is_identity = cell_to_bool(row.get(6));
                    ColumnInfo {
                        name: cell_to_string(row.first()),
                        data_type,
                        column_type: col_type,
                        nullable: cell_to_bool(row.get(5)),
                        column_key: cell_to_string(row.get(8)),
                        default_value: cell_to_opt_string(row.get(7)),
                        extra: if is_identity { "IDENTITY".into() } else { String::new() },
                        comment: cell_to_string(row.get(9)),
                    }
                })
                .collect()
        })
        .unwrap_or_default())
}

fn format_mssql_col_type(data_type: &str, max_len: i32, prec: u8, scale: u8) -> String {
    match data_type.to_ascii_lowercase().as_str() {
        "nvarchar" | "nchar" => {
            if max_len < 0 {
                format!("{data_type}(max)")
            } else {
                format!("{data_type}({})", max_len / 2)
            }
        }
        "varchar" | "char" | "varbinary" | "binary" => {
            if max_len < 0 {
                format!("{data_type}(max)")
            } else {
                format!("{data_type}({max_len})")
            }
        }
        "decimal" | "numeric" => format!("{data_type}({prec},{scale})"),
        "datetime2" | "datetimeoffset" | "time" => format!("{data_type}({scale})"),
        _ => data_type.to_string(),
    }
}

pub async fn list_table_indexes(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<IndexInfo>, AppError> {
    let sch = normalize_schema(schema);
    let obj_ref = quote_mssql_string(&format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?));
    let sql = format!(
        "SELECT i.name, i.type_desc, i.is_unique, c.name AS col_name, ic.key_ordinal \
         FROM sys.indexes i \
         JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
         JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
         WHERE i.object_id = OBJECT_ID({obj_ref}) AND i.name IS NOT NULL AND ic.is_included_column = 0 \
         ORDER BY i.index_id, ic.key_ordinal"
    );
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let rs = c.query_raw(&sql, Some(5000)).await?;

    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, IndexInfo> = HashMap::new();
    if let Some(r) = rs.first() {
        for row in &r.rows {
            let name = cell_to_string(row.first());
            let idx_type = cell_to_string(row.get(1));
            let is_unique = cell_to_bool(row.get(2));
            let col_name = cell_to_string(row.get(3));
            if !map.contains_key(&name) {
                order.push(name.clone());
                map.insert(
                    name.clone(),
                    IndexInfo {
                        name: name.clone(),
                        columns: Vec::new(),
                        non_unique: !is_unique,
                        index_type: idx_type,
                    },
                );
            }
            if let Some(entry) = map.get_mut(&name) {
                entry.columns.push(col_name);
            }
        }
    }
    Ok(order.into_iter().filter_map(|k| map.remove(&k)).collect())
}

pub async fn get_table_ddl(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<String, AppError> {
    let sch = normalize_schema(schema);
    let cols = list_table_columns(handle, database, Some(sch), table).await?;
    if cols.is_empty() {
        return Err(AppError::NotFound(format!("Table not found: {sch}.{table}")));
    }
    let pk_cols: Vec<String> = cols
        .iter()
        .filter(|c| c.column_key == "PRI")
        .map(|c| quote_mssql_ident(&c.name))
        .collect::<Result<Vec<_>, _>>()?;

    let mut lines = Vec::new();
    for c in &cols {
        let mut line = format!("    {} {}", quote_mssql_ident(&c.name)?, c.column_type);
        if c.extra == "IDENTITY" {
            line.push_str(" IDENTITY");
        }
        line.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
        if let Some(ref def) = c.default_value {
            line.push_str(&format!(" DEFAULT {def}"));
        }
        lines.push(line);
    }
    if !pk_cols.is_empty() {
        lines.push(format!("    PRIMARY KEY ({})", pk_cols.join(", ")));
    }
    Ok(format!(
        "CREATE TABLE {}.{} (\n{}\n);",
        quote_mssql_ident(sch)?,
        quote_mssql_ident(table)?,
        lines.join(",\n")
    ))
}

pub async fn get_object_definition(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    object_type: &str,
    name: &str,
) -> Result<String, AppError> {
    let sch = normalize_schema(schema);
    if object_type.eq_ignore_ascii_case("table") {
        return get_table_ddl(handle, database, Some(sch), name).await;
    }
    let obj_ref = quote_mssql_string(&format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(name)?));
    let sql = format!("SELECT OBJECT_DEFINITION(OBJECT_ID({obj_ref})) AS def_text");
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let rs = c.query_raw(&sql, Some(1)).await?;
    let def = cell_to_opt_string(
        rs.first()
            .and_then(|r| r.rows.first())
            .and_then(|row| row.first()),
    );
    def.filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AppError::NotFound(format!("Definition not found for {object_type} {sch}.{name}")))
}

#[allow(clippy::too_many_arguments)]
pub async fn browse_table(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
    page: u32,
    page_size: u32,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<TablePageResponse, AppError> {
    let sch = normalize_schema(schema);
    let qtable = format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?);
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, 5000);
    let offset = (safe_page as u64 - 1) * (safe_size as u64);

    let where_sql = build_where_clause(filters)?;
    let order_sql = if let Some(s) = sort {
        let dir = match s.direction {
            SortDirection::Asc => "ASC",
            SortDirection::Desc => "DESC",
        };
        format!("ORDER BY {} {dir}", quote_mssql_ident(&s.column)?)
    } else {
        "ORDER BY (SELECT NULL)".to_string()
    };

    let count_sql = format!("SELECT COUNT_BIG(*) AS cnt FROM {qtable}{where_sql}");
    let data_sql = format!(
        "SELECT * FROM {qtable}{where_sql} {order_sql} OFFSET {offset} ROWS FETCH NEXT {safe_size} ROWS ONLY"
    );

    let started = Instant::now();
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let count_rs = c.query_raw(&count_sql, Some(1)).await?;
    let total_rows = cell_to_string(
        count_rs
            .first()
            .and_then(|r| r.rows.first())
            .and_then(|row| row.first()),
    )
    .parse::<u64>()
    .unwrap_or(0);

    let data_rs = c.query_raw(&data_sql, Some(safe_size as usize)).await?;
    let duration_ms = started.elapsed().as_millis() as u64;
    let first = data_rs.into_iter().next().unwrap_or(RawResultSet {
        columns: Vec::new(),
        rows: Vec::new(),
        affected_rows: 0,
        truncated: false,
    });
    let columns_meta = list_table_columns_unlocked(&mut c, sch, table).await.unwrap_or_default();
    let primary_keys = columns_meta
        .into_iter()
        .filter(|col| col.column_key == "PRI")
        .map(|col| col.name)
        .collect();

    Ok(TablePageResponse {
        database: database.to_string(),
        schema: Some(sch.to_string()),
        table: table.to_string(),
        page: safe_page,
        page_size: safe_size,
        has_more: offset + (first.rows.len() as u64) < total_rows,
        total_rows: Some(total_rows.to_string()),
        primary_key_columns: primary_keys,
        result: QueryResultSet {
            statement_index: 0,
            columns: first.columns,
            rows: first.rows,
            affected_rows: first.affected_rows,
            last_insert_id: None,
            duration_ms,
            truncated: first.truncated,
        },
    })
}

async fn list_table_columns_unlocked(
    c: &mut TdsClient,
    sch: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let obj_ref = quote_mssql_string(&format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?));
    let sql = format!(
        "SELECT c.name, ty.name AS data_type, c.is_nullable, \
                CASE WHEN pk.column_id IS NOT NULL THEN 'PRI' ELSE '' END AS col_key \
         FROM sys.columns c \
         JOIN sys.types ty ON c.user_type_id = ty.user_type_id \
         LEFT JOIN ( \
             SELECT ic.object_id, ic.column_id FROM sys.indexes i \
             JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
             WHERE i.is_primary_key = 1 \
         ) pk ON pk.object_id = c.object_id AND pk.column_id = c.column_id \
         WHERE c.object_id = OBJECT_ID({obj_ref}) \
         ORDER BY c.column_id"
    );
    let rs = c.query_raw(&sql, Some(2000)).await?;
    Ok(rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| ColumnInfo {
                    name: cell_to_string(row.first()),
                    data_type: cell_to_string(row.get(1)),
                    column_type: cell_to_string(row.get(1)),
                    nullable: cell_to_bool(row.get(2)),
                    column_key: cell_to_string(row.get(3)),
                    default_value: None,
                    extra: String::new(),
                    comment: String::new(),
                })
                .collect()
        })
        .unwrap_or_default())
}

fn build_where_clause(filters: &[TableFilter]) -> Result<String, AppError> {
    if filters.is_empty() {
        return Ok(String::new());
    }
    let mut parts = Vec::new();
    for f in filters {
        let col = quote_mssql_ident(&f.column)?;
        let val = f.value.as_deref().unwrap_or("");
        let cond = match f.op {
            FilterOp::IsNull => format!("{col} IS NULL"),
            FilterOp::IsNotNull => format!("{col} IS NOT NULL"),
            FilterOp::Eq => format!("{col} = {}", quote_mssql_string(val)),
            FilterOp::Neq => format!("{col} <> {}", quote_mssql_string(val)),
            FilterOp::Gt => format!("{col} > {}", quote_mssql_string(val)),
            FilterOp::Gte => format!("{col} >= {}", quote_mssql_string(val)),
            FilterOp::Lt => format!("{col} < {}", quote_mssql_string(val)),
            FilterOp::Lte => format!("{col} <= {}", quote_mssql_string(val)),
            FilterOp::Contains => format!(
                "{col} LIKE {} ESCAPE '\\'",
                quote_mssql_string(&format!("%{}%", escape_like_pattern(val)))
            ),
            FilterOp::StartsWith => format!(
                "{col} LIKE {} ESCAPE '\\'",
                quote_mssql_string(&format!("{}%", escape_like_pattern(val)))
            ),
        };
        parts.push(cond);
    }
    Ok(format!(" WHERE {}", parts.join(" AND ")))
}

pub async fn execute_statements<F>(
    handle: &MssqlHandle,
    read_only: bool,
    database: Option<&str>,
    statements: &[String],
    max_rows: Option<usize>,
    on_spid: F,
) -> Result<Vec<QueryResultSet>, AppError>
where
    F: FnOnce(i32) + Send,
{
    let batches = split_tsql_batches(statements);
    if batches.is_empty() {
        return Err(AppError::InvalidInput("SQL statement is empty".into()));
    }
    if read_only {
        for b in &batches {
            if !is_read_only_tsql(b) {
                return Err(AppError::InvalidInput(
                    "Write or administrative SQL is blocked on read-only SQL Server connections"
                        .into(),
                ));
            }
        }
    }

    let mut client = open_tds_client(
        &handle.config,
        handle.local_port,
        database.filter(|s| !s.trim().is_empty()),
    )
    .await?;
    on_spid(client.spid);

    let limit = max_rows.map(|m| m.clamp(1, 50_000));
    let mut results = Vec::new();
    let mut stmt_idx = 0usize;
    let exec_res = async {
        for batch in &batches {
            let started = Instant::now();
            let raw_sets = client.query_raw(batch, limit).await?;
            let duration_ms = started.elapsed().as_millis() as u64;
            if raw_sets.is_empty() {
                results.push(QueryResultSet {
                    statement_index: stmt_idx,
                    columns: Vec::new(),
                    rows: Vec::new(),
                    affected_rows: 0,
                    last_insert_id: None,
                    duration_ms,
                    truncated: false,
                });
                stmt_idx += 1;
            } else {
                for rs in raw_sets {
                    results.push(QueryResultSet {
                        statement_index: stmt_idx,
                        columns: rs.columns,
                        rows: rs.rows,
                        affected_rows: rs.affected_rows,
                        last_insert_id: None,
                        duration_ms,
                        truncated: rs.truncated,
                    });
                    stmt_idx += 1;
                }
            }
        }
        Ok::<(), AppError>(())
    }
    .await;

    client.close().await;
    exec_res?;
    Ok(results)
}

pub async fn explain_query(
    handle: &MssqlHandle,
    read_only: bool,
    database: Option<&str>,
    sql: &str,
) -> Result<ExplainPlanResponse, AppError> {
    if read_only && !is_read_only_tsql(sql) {
        return Err(AppError::InvalidInput(
            "EXPLAIN on write statements is blocked in read-only mode".into(),
        ));
    }
    let started = Instant::now();
    let mut client = open_tds_client(
        &handle.config,
        handle.local_port,
        database.filter(|s| !s.trim().is_empty()),
    )
    .await?;

    let res = async {
        let _ = client.query_raw("SET SHOWPLAN_TEXT ON", Some(0)).await?;
        let plan_rs = client.query_raw(sql, Some(2000)).await;
        let _ = client.query_raw("SET SHOWPLAN_TEXT OFF", Some(0)).await;
        plan_rs
    }
    .await;
    client.close().await;

    let raw_sets = res?;
    let duration_ms = started.elapsed().as_millis() as u64;
    let first = raw_sets.into_iter().next().unwrap_or(RawResultSet {
        columns: vec![ColumnMeta {
            name: "StmtText".into(),
            data_type: "nvarchar".into(),
            nullable: true,
            table: String::new(),
        }],
        rows: Vec::new(),
        affected_rows: 0,
        truncated: false,
    });

    let mut warnings = Vec::new();
    for row in &first.rows {
        let txt = cell_to_string(row.first());
        let upper = txt.to_ascii_uppercase();
        if upper.contains("TABLE SCAN") {
            warnings.push("Full table scan detected (Table Scan)".into());
        } else if upper.contains("CLUSTERED INDEX SCAN") {
            warnings.push("Clustered index scan detected".into());
        } else if upper.contains("SORT(") {
            warnings.push("Explicit sort operator detected".into());
        }
    }
    warnings.sort();
    warnings.dedup();

    Ok(ExplainPlanResponse {
        tabular: QueryResultSet {
            statement_index: 0,
            columns: first.columns,
            rows: first.rows,
            affected_rows: 0,
            last_insert_id: None,
            duration_ms,
            truncated: first.truncated,
        },
        json_plan: None,
        warnings,
    })
}

pub async fn list_processlist(handle: &MssqlHandle) -> Result<Vec<ProcessInfo>, AppError> {
    let client = handle.client_for_db(Some("master")).await?;
    let mut c = client.lock().await;
    let sql = "SELECT s.session_id, s.login_name, ISNULL(s.host_name, ''), DB_NAME(s.database_id), \
                      ISNULL(r.command, s.status), ISNULL(r.total_elapsed_time / 1000, 0), \
                      s.status, t.text \
               FROM sys.dm_exec_sessions s \
               LEFT JOIN sys.dm_exec_requests r ON s.session_id = r.session_id \
               OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t \
               WHERE s.session_id > 50 \
               ORDER BY s.session_id";
    let rs = c.query_raw(sql, Some(500)).await?;
    Ok(rs
        .first()
        .map(|r| {
            r.rows
                .iter()
                .map(|row| ProcessInfo {
                    id: cell_to_string(row.first()).parse::<u64>().unwrap_or(0),
                    user: cell_to_string(row.get(1)),
                    host: cell_to_string(row.get(2)),
                    db: cell_to_opt_string(row.get(3)),
                    command: cell_to_string(row.get(4)),
                    time: cell_to_string(row.get(5)).parse::<i64>().unwrap_or(0),
                    state: cell_to_opt_string(row.get(6)),
                    info: cell_to_opt_string(row.get(7)),
                })
                .collect()
        })
        .unwrap_or_default())
}

pub async fn kill_session(
    handle: &MssqlHandle,
    read_only: bool,
    target_id: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot kill sessions on read-only SQL Server connections".into(),
        ));
    }
    let spid = target_id
        .trim()
        .parse::<i32>()
        .map_err(|_| AppError::InvalidInput(format!("Invalid SQL Server SPID: {target_id}")))?;
    if spid <= 50 {
        return Err(AppError::InvalidInput(
            "Refusing to kill SQL Server system session (SPID <= 50)".into(),
        ));
    }
    let mut client = open_tds_client(&handle.config, handle.local_port, Some("master")).await?;
    let res = client.query_raw(&format!("KILL {spid}"), Some(0)).await;
    client.close().await;
    res.map(|_| ())
}

pub async fn table_maintenance(
    handle: &MssqlHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
    table: &str,
    action: &TableMaintenanceAction,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Maintenance operations are blocked on read-only SQL Server connections".into(),
        ));
    }
    let sch = normalize_schema(schema);
    let qsch = quote_mssql_ident(sch)?;
    let qtbl = quote_mssql_ident(table)?;
    let fq = format!("{qsch}.{qtbl}");

    let sql = match action {
        TableMaintenanceAction::Truncate => format!("TRUNCATE TABLE {fq}"),
        TableMaintenanceAction::DropTable => format!("DROP TABLE {fq}"),
        TableMaintenanceAction::DropView => format!("DROP VIEW {fq}"),
        TableMaintenanceAction::Rename { new_name } => {
            let trimmed = new_name.trim();
            let _ = quote_mssql_ident(trimmed)?;
            format!(
                "EXEC sp_rename {}, {}",
                quote_mssql_string(&format!("{qsch}.{qtbl}")),
                quote_mssql_string(trimmed)
            )
        }
        TableMaintenanceAction::Duplicate { new_name, with_data } => {
            let qnew = format!("{qsch}.{}", quote_mssql_ident(new_name.trim())?);
            if *with_data {
                format!("SELECT * INTO {qnew} FROM {fq}")
            } else {
                format!("SELECT * INTO {qnew} FROM {fq} WHERE 1 = 0")
            }
        }
    };

    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let _ = c.query_raw(&sql, Some(0)).await?;
    Ok(sql)
}

fn format_mssql_mutation_val(input: &ColumnValueInput) -> Result<String, AppError> {
    if input.is_null {
        return Ok("NULL".into());
    }
    let raw = input.value.as_deref().unwrap_or("");
    if raw.contains('\0') {
        return Err(AppError::InvalidInput("Value contains NUL byte".into()));
    }
    Ok(quote_mssql_string(raw))
}

fn build_mssql_pk_where(pk: &[ColumnValueInput]) -> Result<String, AppError> {
    if pk.is_empty() {
        return Err(AppError::InvalidInput(
            "Primary key values are required for SQL Server update/delete".into(),
        ));
    }
    let mut parts = Vec::with_capacity(pk.len());
    for item in pk {
        let col = quote_mssql_ident(&item.column)?;
        if item.is_null {
            parts.push(format!("{col} IS NULL"));
        } else {
            parts.push(format!("{col} = {}", format_mssql_mutation_val(item)?));
        }
    }
    Ok(parts.join(" AND "))
}

pub fn preview_mutations_sql(
    schema: Option<&str>,
    table: &str,
    mutations: &[TableMutation],
) -> Result<Vec<String>, AppError> {
    let sch = normalize_schema(schema);
    let fq = format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?);
    let mut sqls = Vec::with_capacity(mutations.len());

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
                    .map(|v| quote_mssql_ident(&v.column))
                    .collect::<Result<Vec<_>, _>>()?;
                let vals: Vec<String> = values
                    .iter()
                    .map(format_mssql_mutation_val)
                    .collect::<Result<Vec<_>, _>>()?;
                sqls.push(format!(
                    "INSERT INTO {fq} ({}) VALUES ({});",
                    cols.join(", "),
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
                        quote_mssql_ident(&ch.column)?,
                        format_mssql_mutation_val(ch)?
                    ));
                }
                let where_clause = build_mssql_pk_where(pk)?;
                sqls.push(format!(
                    "UPDATE {fq} SET {} WHERE {where_clause};",
                    assignments.join(", ")
                ));
            }
            TableMutation::Delete { pk } => {
                let where_clause = build_mssql_pk_where(pk)?;
                sqls.push(format!("DELETE FROM {fq} WHERE {where_clause};"));
            }
        }
    }

    Ok(sqls)
}

pub async fn apply_mutations(
    handle: &MssqlHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
    table: &str,
    mutations: &[TableMutation],
) -> Result<MutationResult, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Row mutations are blocked on read-only SQL Server connections".into(),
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
    let sqls = preview_mutations_sql(schema, table, mutations)?;
    let started = Instant::now();
    let mut inserted = 0usize;
    let mut updated = 0usize;
    let mut deleted = 0usize;
    for mutation in mutations {
        match mutation {
            TableMutation::Insert { .. } => inserted += 1,
            TableMutation::Update { .. } => updated += 1,
            TableMutation::Delete { .. } => deleted += 1,
        }
    }

    let batch = format!(
        "SET XACT_ABORT ON;\nBEGIN TRY\n  BEGIN TRANSACTION;\n  {}\n  COMMIT TRANSACTION;\nEND TRY\nBEGIN CATCH\n  IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;\n  THROW;\nEND CATCH;",
        sqls.join("\n  ")
    );

    let mut client = open_tds_client(&handle.config, handle.local_port, Some(database)).await?;
    let res = client.query_raw(&batch, Some(0)).await;
    client.close().await;
    res?;

    Ok(MutationResult {
        inserted,
        updated,
        deleted,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn get_table_design(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
) -> Result<TableDesignDraft, AppError> {
    let sch = normalize_schema(schema);
    let cols = list_table_columns(handle, database, Some(sch), table).await?;
    let idxs = list_table_indexes(handle, database, Some(sch), table).await?;
    let obj_ref = quote_mssql_string(&format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?));

    let fk_sql = format!(
        "SELECT fk.name, pc.name AS col_name, rt.name AS ref_table, rc.name AS ref_col, \
                fk.delete_referential_action_desc, fk.update_referential_action_desc, fkc.constraint_column_id \
         FROM sys.foreign_keys fk \
         JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id \
         JOIN sys.columns pc ON fkc.parent_object_id = pc.object_id AND fkc.parent_column_id = pc.column_id \
         JOIN sys.tables rt ON fkc.referenced_object_id = rt.object_id \
         JOIN sys.columns rc ON fkc.referenced_object_id = rc.object_id AND fkc.referenced_column_id = rc.column_id \
         WHERE fk.parent_object_id = OBJECT_ID({obj_ref}) \
         ORDER BY fk.name, fkc.constraint_column_id"
    );
    let client = handle.client_for_db(Some(database)).await?;
    let mut c = client.lock().await;
    c.ensure_database(database).await?;
    let fk_rs = c.query_raw(&fk_sql, Some(2000)).await.unwrap_or_default();

    let mut fk_order: Vec<String> = Vec::new();
    let mut fk_map: HashMap<String, ForeignKeyDesign> = HashMap::new();
    if let Some(r) = fk_rs.first() {
        for row in &r.rows {
            let name = cell_to_string(row.first());
            let col = cell_to_string(row.get(1));
            let ref_table = cell_to_string(row.get(2));
            let ref_col = cell_to_string(row.get(3));
            let on_del = cell_to_string(row.get(4)).replace('_', " ");
            let on_upd = cell_to_string(row.get(5)).replace('_', " ");
            if !fk_map.contains_key(&name) {
                fk_order.push(name.clone());
                fk_map.insert(
                    name.clone(),
                    ForeignKeyDesign {
                        original_name: Some(name.clone()),
                        name: name.clone(),
                        columns: Vec::new(),
                        ref_table,
                        ref_columns: Vec::new(),
                        on_delete: if on_del.is_empty() { "NO ACTION".into() } else { on_del },
                        on_update: if on_upd.is_empty() { "NO ACTION".into() } else { on_upd },
                    },
                );
            }
            if let Some(entry) = fk_map.get_mut(&name) {
                entry.columns.push(col);
                entry.ref_columns.push(ref_col);
            }
        }
    }

    Ok(TableDesignDraft {
        name: table.to_string(),
        engine: "SQL Server".into(),
        charset: String::new(),
        collation: String::new(),
        comment: String::new(),
        columns: cols
            .into_iter()
            .map(|col| ColumnDesign {
                original_name: Some(col.name.clone()),
                name: col.name,
                column_type: col.column_type,
                nullable: col.nullable,
                primary_key: col.column_key == "PRI",
                auto_increment: col.extra == "IDENTITY",
                default_value: col.default_value,
                comment: col.comment,
            })
            .collect(),
        indexes: idxs
            .into_iter()
            .map(|idx| IndexDesign {
                original_name: Some(idx.name.clone()),
                name: idx.name,
                columns: idx.columns,
                unique: !idx.non_unique,
                index_type: idx.index_type,
            })
            .collect(),
        foreign_keys: fk_order.into_iter().filter_map(|k| fk_map.remove(&k)).collect(),
    })
}

fn has_ddl_injection_chars(s: &str) -> bool {
    s.contains('\0')
        || s.contains(';')
        || s.contains("--")
        || s.contains("/*")
        || s.contains("*/")
        || s.contains('\r')
        || s.contains('\n')
}

fn validate_mssql_column_type(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || has_ddl_injection_chars(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "Invalid SQL Server column type: {raw}"
        )));
    }
    let mut depth = 0i32;
    for ch in trimmed.chars() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth < 0 {
                return Err(AppError::InvalidInput(format!(
                    "Unbalanced parentheses in SQL Server column type: {raw}"
                )));
            }
        } else if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | ' ' | ',' | '.' | '-')) {
            return Err(AppError::InvalidInput(format!(
                "Disallowed character in SQL Server column type: {raw}"
            )));
        }
    }
    if depth != 0 {
        return Err(AppError::InvalidInput(format!(
            "Unbalanced parentheses in SQL Server column type: {raw}"
        )));
    }
    Ok(trimmed.to_string())
}

fn format_mssql_default_expr(raw: &str) -> Result<String, AppError> {
    let mut s = raw.trim();
    // Strip matching outer parentheses returned by SQL Server sys.default_constraints.
    while s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        let inner = &s[1..s.len() - 1];
        let mut depth = 0i32;
        let mut wraps = true;
        for ch in inner.chars() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth < 0 {
                    wraps = false;
                    break;
                }
            }
        }
        if wraps && depth == 0 {
            s = inner.trim();
        } else {
            break;
        }
    }
    if s.is_empty() || has_ddl_injection_chars(s) {
        return Err(AppError::InvalidInput(format!(
            "Invalid SQL Server DEFAULT expression: {raw}"
        )));
    }
    let upper = s.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "GETDATE()"
            | "GETUTCDATE()"
            | "SYSDATETIME()"
            | "SYSUTCDATETIME()"
            | "CURRENT_TIMESTAMP"
            | "NEWID()"
            | "NEWSEQUENTIALID()"
            | "NULL"
    ) {
        return Ok(s.to_string());
    }
    if s.parse::<i128>().is_ok() || s.parse::<f64>().is_ok_and(|f| f.is_finite()) {
        return Ok(s.to_string());
    }
    let inner = s
        .strip_prefix("N'")
        .or_else(|| s.strip_prefix("n'"))
        .or_else(|| s.strip_prefix('\''))
        .and_then(|v| v.strip_suffix('\''));
    if let Some(lit) = inner {
        return Ok(format!("N'{}'", lit.replace("''", "'").replace('\'', "''")));
    }
    Ok(quote_mssql_string(s))
}

fn validate_mssql_fk_rule(rule: &str) -> &'static str {
    match rule.trim().to_ascii_uppercase().as_str() {
        "CASCADE" => "CASCADE",
        "SET NULL" => "SET NULL",
        "SET DEFAULT" => "SET DEFAULT",
        _ => "NO ACTION",
    }
}

fn format_mssql_col_def(col: &ColumnDesign, include_default: bool, allow_identity: bool) -> Result<String, AppError> {
    let col_q = quote_mssql_ident(col.name.trim())?;
    let ty = validate_mssql_column_type(&col.column_type)?;
    let mut parts = vec![col_q, ty];
    if allow_identity && col.auto_increment {
        parts.push("IDENTITY(1,1)".into());
    }
    parts.push(if col.nullable && !col.primary_key {
        "NULL".into()
    } else {
        "NOT NULL".into()
    });
    if include_default {
        if let Some(def) = col.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(format!("DEFAULT {}", format_mssql_default_expr(def)?));
        }
    }
    Ok(parts.join(" "))
}

fn ensure_mssql_unique_columns(draft: &TableDesignDraft) -> Result<(), AppError> {
    if draft.name.trim().is_empty() {
        return Err(AppError::InvalidInput("Table name cannot be empty".into()));
    }
    let mut seen = std::collections::HashSet::new();
    for col in &draft.columns {
        let name = col.name.trim();
        if name.is_empty() {
            return Err(AppError::InvalidInput("Column name cannot be empty".into()));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate SQL Server column name: {name}"
            )));
        }
    }
    Ok(())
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
    ensure_mssql_unique_columns(draft)?;
    let sch = normalize_schema(schema);
    let sch_q = quote_mssql_ident(sch)?;
    let tbl_name = draft.name.trim();
    let tbl_q = quote_mssql_ident(tbl_name)?;
    let qualified = format!("{sch_q}.{tbl_q}");

    let mut items = Vec::new();
    let mut pk_cols = Vec::new();
    for col in &draft.columns {
        items.push(format_mssql_col_def(col, true, true)?);
        if col.primary_key {
            pk_cols.push(quote_mssql_ident(col.name.trim())?);
        }
    }
    if !pk_cols.is_empty() {
        let pk_name = quote_mssql_ident(&format!("PK_{tbl_name}"))?;
        items.push(format!("CONSTRAINT {pk_name} PRIMARY KEY ({})", pk_cols.join(", ")));
    }
    for fk in &draft.foreign_keys {
        if fk.columns.is_empty() || fk.ref_columns.is_empty() {
            continue;
        }
        let fk_q = quote_mssql_ident(fk.name.trim())?;
        let cols_q = fk
            .columns
            .iter()
            .map(|c| quote_mssql_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let ref_tbl_q = format!("{sch_q}.{}", quote_mssql_ident(fk.ref_table.trim())?);
        let ref_cols_q = fk
            .ref_columns
            .iter()
            .map(|c| quote_mssql_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let on_del = validate_mssql_fk_rule(&fk.on_delete);
        let on_upd = validate_mssql_fk_rule(&fk.on_update);
        items.push(format!(
            "CONSTRAINT {fk_q} FOREIGN KEY ({}) REFERENCES {ref_tbl_q} ({}) ON DELETE {on_del} ON UPDATE {on_upd}",
            cols_q.join(", "),
            ref_cols_q.join(", ")
        ));
    }

    let mut stmts = vec![format!("CREATE TABLE {qualified} ({});", items.join(", "))];
    for idx in &draft.indexes {
        if idx.columns.is_empty() || idx.name.trim().eq_ignore_ascii_case("PRIMARY") {
            continue;
        }
        let idx_q = quote_mssql_ident(idx.name.trim())?;
        let unique_kw = if idx.unique { "UNIQUE " } else { "" };
        let cols_q = idx
            .columns
            .iter()
            .map(|c| quote_mssql_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        stmts.push(format!(
            "CREATE {unique_kw}INDEX {idx_q} ON {qualified} ({});",
            cols_q.join(", ")
        ));
    }
    Ok(stmts)
}

pub fn generate_alter_table_sql(
    schema: Option<&str>,
    original: &TableDesignDraft,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    ensure_mssql_unique_columns(draft)?;
    let sch = normalize_schema(schema);
    let sch_q = quote_mssql_ident(sch)?;
    let old_name = original.name.trim();
    let new_name = draft.name.trim();
    let mut cur_name = old_name;
    let mut stmts = Vec::new();

    if !old_name.eq_ignore_ascii_case(new_name) {
        let old_ref = format!("{sch_q}.{}", quote_mssql_ident(old_name)?);
        stmts.push(format!(
            "EXEC sp_rename {}, {};",
            quote_mssql_string(&old_ref),
            quote_mssql_string(new_name)
        ));
        cur_name = new_name;
    }
    let qualified = format!("{sch_q}.{}", quote_mssql_ident(cur_name)?);

    // 1. Drop removed/changed FKs before altering columns.
    let kept_fks: std::collections::HashSet<&str> = draft
        .foreign_keys
        .iter()
        .filter_map(|fk| {
            let on = fk.original_name.as_deref()?;
            let prev = original.foreign_keys.iter().find(|p| p.name.eq_ignore_ascii_case(on))?;
            if prev.name.eq_ignore_ascii_case(&fk.name)
                && prev.columns == fk.columns
                && prev.ref_table.eq_ignore_ascii_case(&fk.ref_table)
                && prev.ref_columns == fk.ref_columns
                && prev.on_delete.eq_ignore_ascii_case(&fk.on_delete)
                && prev.on_update.eq_ignore_ascii_case(&fk.on_update)
            {
                Some(prev.name.as_str())
            } else {
                None
            }
        })
        .collect();
    for old_fk in &original.foreign_keys {
        if !kept_fks.contains(old_fk.name.as_str()) {
            stmts.push(format!(
                "ALTER TABLE {qualified} DROP CONSTRAINT {};",
                quote_mssql_ident(old_fk.name.trim())?
            ));
        }
    }

    // 2. Drop removed/changed non-PK indexes.
    let kept_idxs: std::collections::HashSet<&str> = draft
        .indexes
        .iter()
        .filter_map(|idx| {
            let on = idx.original_name.as_deref()?;
            let prev = original.indexes.iter().find(|p| p.name.eq_ignore_ascii_case(on))?;
            if prev.name.eq_ignore_ascii_case(&idx.name)
                && prev.columns == idx.columns
                && prev.unique == idx.unique
            {
                Some(prev.name.as_str())
            } else {
                None
            }
        })
        .collect();
    for old_idx in &original.indexes {
        if old_idx.name.trim().eq_ignore_ascii_case("PRIMARY")
            || old_idx.name.trim().to_ascii_uppercase().starts_with("PK_")
        {
            continue;
        }
        if !kept_idxs.contains(old_idx.name.as_str()) {
            stmts.push(format!(
                "DROP INDEX {} ON {qualified};",
                quote_mssql_ident(old_idx.name.trim())?
            ));
        }
    }

    // 3. Column drops, renames, alters, adds.
    let kept_orig_cols: std::collections::HashSet<&str> = draft
        .columns
        .iter()
        .filter_map(|c| c.original_name.as_deref())
        .collect();
    for old_col in &original.columns {
        if !kept_orig_cols.contains(old_col.name.as_str()) {
            stmts.push(format!(
                "ALTER TABLE {qualified} DROP COLUMN {};",
                quote_mssql_ident(old_col.name.trim())?
            ));
        }
    }

    for col in &draft.columns {
        if let Some(orig_name) = col.original_name.as_deref() {
            let Some(prev) = original.columns.iter().find(|c| c.name == orig_name) else {
                stmts.push(format!(
                    "ALTER TABLE {qualified} ADD {};",
                    format_mssql_col_def(col, true, true)?
                ));
                continue;
            };
            if !prev.name.eq_ignore_ascii_case(&col.name) {
                let col_ref = format!("{qualified}.{}", quote_mssql_ident(prev.name.trim())?);
                stmts.push(format!(
                    "EXEC sp_rename {}, {}, N'COLUMN';",
                    quote_mssql_string(&col_ref),
                    quote_mssql_string(col.name.trim())
                ));
            }
            if !prev.column_type.trim().eq_ignore_ascii_case(col.column_type.trim())
                || prev.nullable != col.nullable
            {
                stmts.push(format!(
                    "ALTER TABLE {qualified} ALTER COLUMN {};",
                    format_mssql_col_def(col, false, false)?
                ));
            }
        } else {
            stmts.push(format!(
                "ALTER TABLE {qualified} ADD {};",
                format_mssql_col_def(col, true, true)?
            ));
        }
    }

    // 4. Add new/modified indexes & FKs.
    for idx in &draft.indexes {
        if idx.columns.is_empty()
            || idx.name.trim().eq_ignore_ascii_case("PRIMARY")
            || idx.name.trim().to_ascii_uppercase().starts_with("PK_")
        {
            continue;
        }
        if let Some(on) = idx.original_name.as_deref() {
            if kept_idxs.contains(on) {
                continue;
            }
        }
        let unique_kw = if idx.unique { "UNIQUE " } else { "" };
        let cols_q = idx
            .columns
            .iter()
            .map(|c| quote_mssql_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        stmts.push(format!(
            "CREATE {unique_kw}INDEX {} ON {qualified} ({});",
            quote_mssql_ident(idx.name.trim())?,
            cols_q.join(", ")
        ));
    }

    for fk in &draft.foreign_keys {
        if fk.columns.is_empty() || fk.ref_columns.is_empty() {
            continue;
        }
        if let Some(on) = fk.original_name.as_deref() {
            if kept_fks.contains(on) {
                continue;
            }
        }
        let cols_q = fk
            .columns
            .iter()
            .map(|c| quote_mssql_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let ref_tbl_q = format!("{sch_q}.{}", quote_mssql_ident(fk.ref_table.trim())?);
        let ref_cols_q = fk
            .ref_columns
            .iter()
            .map(|c| quote_mssql_ident(c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        let on_del = validate_mssql_fk_rule(&fk.on_delete);
        let on_upd = validate_mssql_fk_rule(&fk.on_update);
        stmts.push(format!(
            "ALTER TABLE {qualified} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {ref_tbl_q} ({}) ON DELETE {on_del} ON UPDATE {on_upd};",
            quote_mssql_ident(fk.name.trim())?,
            cols_q.join(", "),
            ref_cols_q.join(", ")
        ));
    }

    Ok(stmts)
}

pub async fn apply_table_design(
    handle: &MssqlHandle,
    read_only: bool,
    database: &str,
    schema: Option<&str>,
    original: Option<&TableDesignDraft>,
    draft: &TableDesignDraft,
) -> Result<Vec<String>, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; table design DDL is blocked".into(),
        ));
    }
    let stmts = match original {
        Some(orig) => generate_alter_table_sql(schema, orig, draft)?,
        None => generate_create_table_sql(schema, draft)?,
    };
    if !stmts.is_empty() {
        execute_statements(handle, false, Some(database), &stmts, None, |_| {}).await?;
    }
    Ok(stmts)
}

pub async fn fetch_export_table_rows(
    handle: &MssqlHandle,
    database: &str,
    schema: Option<&str>,
    table: &str,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<(Vec<String>, Vec<Vec<CellValue>>), AppError> {
    let sch = normalize_schema(schema);
    let qtable = format!("{}.{}", quote_mssql_ident(sch)?, quote_mssql_ident(table)?);
    let where_sql = build_where_clause(filters)?;
    let order_sql = if let Some(s) = sort {
        let dir = match s.direction {
            SortDirection::Asc => "ASC",
            SortDirection::Desc => "DESC",
        };
        format!(" ORDER BY {} {dir}", quote_mssql_ident(&s.column)?)
    } else {
        String::new()
    };
    let sql = format!("SELECT * FROM {qtable}{where_sql}{order_sql}");
    let mut client = open_tds_client(&handle.config, handle.local_port, Some(database)).await?;
    let rs = client.query_raw(&sql, None).await;
    client.close().await;
    let first = rs?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Driver("SQL Server export returned no result set".into()))?;
    Ok((first.columns.into_iter().map(|c| c.name).collect(), first.rows))
}

pub async fn fetch_export_query_rows(
    handle: &MssqlHandle,
    read_only: bool,
    database: Option<&str>,
    sql: &str,
) -> Result<(Vec<String>, Vec<Vec<CellValue>>), AppError> {
    if read_only && !is_read_only_tsql(sql) {
        return Err(AppError::InvalidInput(
            "Write or administrative SQL export is blocked on read-only SQL Server connections"
                .into(),
        ));
    }
    let mut client = open_tds_client(
        &handle.config,
        handle.local_port,
        database.filter(|s| !s.trim().is_empty()),
    )
    .await?;
    let rs = client.query_raw(sql, None).await;
    client.close().await;
    let first = rs?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Driver("SQL Server query export returned no rows".into()))?;
    Ok((first.columns.into_iter().map(|c| c.name).collect(), first.rows))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn prelogin_round_trip_and_password_obfuscation() {
        let pkt = encode_prelogin_packet(ENCRYPT_ON);
        assert_eq!(decode_prelogin_encryption(&pkt).unwrap(), ENCRYPT_ON);
        let pkt2 = encode_prelogin_packet(ENCRYPT_NOT_SUP);
        assert_eq!(decode_prelogin_encryption(&pkt2).unwrap(), ENCRYPT_NOT_SUP);

        let obf = obfuscate_tds_password("abc");
        // 'a' = 0x61 -> nibble swap 0x16 -> ^ 0xA5 = 0xB3; high byte 0x00 -> 0xA5
        assert_eq!(obf, vec![0xB3, 0xA5, 0x83, 0xA5, 0x93, 0xA5]);
    }

    #[test]
    fn ident_like_protected_and_readonly_guards() {
        assert_eq!(quote_mssql_ident("my]tbl").unwrap(), "[my]]tbl]");
        assert!(quote_mssql_ident("").is_err());
        assert!(quote_mssql_ident("a\0b").is_err());
        assert_eq!(escape_like_pattern(r"a%b_c[d\e"), r"a\%b\_c\[d\\e");
        assert!(is_protected_database("master"));
        assert!(is_protected_database("TEMPDB"));
        assert!(!is_protected_database("app_db"));
        assert!(is_protected_schema("dbo"));
        assert!(is_protected_schema("db_owner"));
        assert!(!is_protected_schema("sales"));
        assert!(is_read_only_tsql("SELECT * FROM dbo.users"));
        assert!(is_read_only_tsql("WITH cte AS (SELECT 1) SELECT * FROM cte"));
        assert!(!is_read_only_tsql("SELECT * INTO tmp FROM users"));
        assert!(!is_read_only_tsql("DELETE FROM users"));
        assert!(!is_read_only_tsql("EXEC sp_who2"));
    }

    #[test]
    fn decodes_decimal_guid_date_and_datetime2() {
        // Decimal: positive 123456 with scale 2 -> 1234.56
        let mut raw = vec![1u8];
        raw.extend_from_slice(&123456u32.to_le_bytes());
        assert_eq!(decode_decimal(&raw, 2).unwrap(), "1234.56");

        // Negative 5 with scale 3 -> -0.005
        assert_eq!(decode_decimal(&[0u8, 5u8], 3).unwrap(), "-0.005");

        // GUID mixed endian
        let g = [
            0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
            0xEE, 0xFF,
        ];
        assert_eq!(decode_guid(&g), "00112233-4455-6677-8899-aabbccddeeff");

        // Date: 2027-01-01
        let d0 = NaiveDate::from_ymd_opt(1, 1, 1).unwrap();
        let target = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let days = (target - d0).num_days() as u32;
        let db = days.to_le_bytes();
        assert_eq!(decode_date(&db[..3]).unwrap(), target);
        assert_eq!(decode_time(&[0, 0, 0], 0).unwrap(), "00:00:00");
    }

    #[test]
    fn splits_go_batches() {
        let out = split_tsql_batches(&[
            "SELECT 1\nGO\n  select 2  \ngo\n".into(),
            "SELECT 'hello\nGO\nworld'\n/* \nGO\n/* nested */\nGO\n */\nGO\nSELECT 3".into(),
        ]);
        assert_eq!(
            out,
            vec![
                "SELECT 1",
                "select 2",
                "SELECT 'hello\nGO\nworld'\n/* \nGO\n/* nested */\nGO\n */",
                "SELECT 3"
            ]
        );
    }

    #[test]
    fn hardens_readonly_comments_quotes_and_sp_rename() {
        assert!(!is_read_only_tsql(
            "WITH cte AS (SELECT 1 AS x) SELECT * INTO evil FROM cte"
        ));
        assert!(!is_read_only_tsql(
            "SELECT /* outer /* inner */ still comment */ * INTO evil FROM t"
        ));
        assert!(!is_read_only_tsql("SELECT * FROM \"delete\"; DROP TABLE t"));
        assert!(is_read_only_tsql("SELECT \"drop\", [insert] FROM dbo.logs"));
        assert!(!is_read_only_tsql("SELECT 1; WAITFOR DELAY '00:00:05'"));
        assert!(!is_read_only_tsql("SELECT * FROM OPENROWSET('x','y','z')"));
        let rename_arg = format!("{}.{}", quote_mssql_ident("my.sch").unwrap(), quote_mssql_ident("my]tbl").unwrap());
        assert_eq!(rename_arg, "[my.sch].[my]]tbl]");
    }

    #[test]
    fn previews_mssql_insert_update_delete_and_guards() {
        let sqls = preview_mutations_sql(
            Some("app"),
            "items",
            &[
                TableMutation::Insert {
                    values: vec![
                        ColumnValueInput {
                            column: "id".into(),
                            value: Some("1".into()),
                            is_null: false,
                        },
                        ColumnValueInput {
                            column: "label".into(),
                            value: Some("o'brien".into()),
                            is_null: false,
                        },
                    ],
                },
                TableMutation::Update {
                    pk: vec![ColumnValueInput {
                        column: "id".into(),
                        value: Some("1".into()),
                        is_null: false,
                    }],
                    changes: vec![ColumnValueInput {
                        column: "label".into(),
                        value: None,
                        is_null: true,
                    }],
                },
                TableMutation::Delete {
                    pk: vec![ColumnValueInput {
                        column: "id".into(),
                        value: Some("1".into()),
                        is_null: false,
                    }],
                },
            ],
        )
        .unwrap();
        assert_eq!(sqls[0], "INSERT INTO [app].[items] ([id], [label]) VALUES (N'1', N'o''brien');");
        assert_eq!(sqls[1], "UPDATE [app].[items] SET [label] = NULL WHERE [id] = N'1';");
        assert_eq!(sqls[2], "DELETE FROM [app].[items] WHERE [id] = N'1';");
        assert!(preview_mutations_sql(
            Some("app"),
            "items",
            &[TableMutation::Delete { pk: vec![] }]
        )
        .is_err());
    }

    #[tokio::test]
    async fn mock_tds_server_handshake_and_query() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let read_pkt = async |s: &mut TcpStream| -> (u8, Vec<u8>) {
                let mut hdr = [0u8; 8];
                s.read_exact(&mut hdr).await.unwrap();
                let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
                let mut body = vec![0u8; len - 8];
                if !body.is_empty() {
                    s.read_exact(&mut body).await.unwrap();
                }
                (hdr[0], body)
            };
            let write_pkt = async |s: &mut TcpStream, t: u8, body: &[u8]| {
                let len = (body.len() + 8) as u16;
                let mut out = Vec::with_capacity(body.len() + 8);
                out.push(t);
                out.push(STATUS_EOM);
                out.extend_from_slice(&len.to_be_bytes());
                out.extend_from_slice(&[0, 0, 1, 0]);
                out.extend_from_slice(body);
                s.write_all(&out).await.unwrap();
            };

            // 1. Pre-login
            let (t, _) = read_pkt(&mut sock).await;
            assert_eq!(t, PKT_PRELOGIN);
            let pre_resp = encode_prelogin_packet(ENCRYPT_NOT_SUP);
            write_pkt(&mut sock, PKT_TABULAR_RESULT, &pre_resp).await;

            // 2. Login7
            let (t, _) = read_pkt(&mut sock).await;
            assert_eq!(t, PKT_LOGIN7);
            let mut ack = vec![TOK_LOGINACK, 10, 0, 1, 0x74, 0, 0, 4, 1, b'S', 0, 16, 0];
            let ack_len = (ack.len() - 3) as u16;
            ack[1..3].copy_from_slice(&ack_len.to_le_bytes());
            ack.extend_from_slice(&[TOK_DONE, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            write_pkt(&mut sock, PKT_TABULAR_RESULT, &ack).await;

            // 3. SPID query
            let (t, _) = read_pkt(&mut sock).await;
            assert_eq!(t, PKT_SQL_BATCH);
            let mut spid_resp = vec![TOK_COLMETADATA, 1, 0, 0, 0, 0, 0, 0, 0, 0x38, 1, b's', 0];
            spid_resp.push(TOK_ROW);
            spid_resp.extend_from_slice(&77i32.to_le_bytes());
            spid_resp.extend_from_slice(&[TOK_DONE, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            write_pkt(&mut sock, PKT_TABULAR_RESULT, &spid_resp).await;

            // 4. Version query
            let (t, _) = read_pkt(&mut sock).await;
            assert_eq!(t, PKT_SQL_BATCH);
            let ver_u16: Vec<u8> = "Microsoft SQL Server 2025"
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect();
            let mut ver_resp = vec![
                TOK_COLMETADATA, 1, 0, 0, 0, 0, 0, 0, 0, 0xE7, 0x00, 0x02, 0, 0, 0, 0, 0, 1, b'v',
                0, TOK_ROW,
            ];
            ver_resp.extend_from_slice(&(ver_u16.len() as u16).to_le_bytes());
            ver_resp.extend_from_slice(&ver_u16);
            ver_resp.extend_from_slice(&[TOK_DONE, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            write_pkt(&mut sock, PKT_TABULAR_RESULT, &ver_resp).await;
        });

        let cfg = ConnectionConfig {
            id: "mock-mssql".into(),
            db_type: crate::driver::DbType::Mssql,
            host: "127.0.0.1".into(),
            port,
            username: "sa".into(),
            password: Some("secret".into()),
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: crate::driver::ConnectionOptions::default(),
        };
        let (handle, ping) = connect(&cfg, None).await.unwrap();
        assert!(ping.server_version.contains("SQL Server"));
        handle.disconnect_all().await;
        server.await.unwrap();
    }

    #[tokio::test]
    #[ignore]
    async fn live_mssql_e2e_suite() {
        let host = std::env::var("DBCAT_MSSQL_HOST").expect("DBCAT_MSSQL_HOST required");
        let port: u16 = std::env::var("DBCAT_MSSQL_PORT")
            .unwrap_or_else(|_| "1433".into())
            .parse()
            .expect("invalid DBCAT_MSSQL_PORT");
        let username = std::env::var("DBCAT_MSSQL_USER").unwrap_or_else(|_| "sa".into());
        let password = std::env::var("DBCAT_MSSQL_PASS").expect("DBCAT_MSSQL_PASS required");

        // Connect using plaintext (TlsMode::Disabled -> ENCRYPT_NOT_SUP).
        // Note: SQL Server Docker default self-signed certificates use X.509 v1, which
        // rustls-webpki rejects with UnsupportedCertVersion during TLS signature verification.
        let opts = crate::driver::ConnectionOptions {
            tls_mode: TlsMode::Disabled,
            accept_invalid_certs: true,
            ..Default::default()
        };
        let cfg = ConnectionConfig {
            id: "live-mssql-e2e".into(),
            db_type: crate::driver::DbType::Mssql,
            host: host.clone(),
            port,
            username: username.clone(),
            password: Some(password.clone()),
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: opts,
        };
        let (handle, ping) = connect(&cfg, None).await.expect("connect mssql");
        assert!(ping.server_version.to_ascii_lowercase().contains("sql server"));

        let dbs = list_databases(&handle).await.expect("list_databases");
        assert!(dbs.iter().any(|d| d.eq_ignore_ascii_case("master")));

        let temp_db = format!(
            "dbcat_mssql_e2e_{}",
            &Uuid::new_v4().simple().to_string()[..12]
        );
        create_database(&handle, false, &temp_db)
            .await
            .expect("create_database");

        let suite_res: Result<(), AppError> = async {
            let schemas = list_schemas(&handle, &temp_db).await?;
            assert!(schemas.iter().any(|s| s.eq_ignore_ascii_case("dbo")));

            create_schema(&handle, false, &temp_db, "app").await?;
            execute_statements(
                &handle,
                false,
                Some(&temp_db),
                &[
                    "CREATE TABLE app.items (id BIGINT PRIMARY KEY, amount DECIMAL(18,4) NOT NULL, label NVARCHAR(100) NULL, created_at DATETIME2(3) NOT NULL);".into(),
                    "INSERT INTO app.items VALUES (9007199254740993, 1234.5678, N'alpha', '2027-01-01 12:34:56.789'), (2, -0.2500, N'beta', '2027-01-02 00:00:00.000');".into(),
                    "GO\nCREATE VIEW app.v_items AS SELECT id, label FROM app.items;".into(),
                ],
                Some(100),
                |_| {},
            )
            .await?;

            let objs = list_database_objects(&handle, &temp_db, Some("app")).await?;
            assert!(objs.tables.iter().any(|t| t.name == "items"));
            assert!(objs.views.iter().any(|v| v.name == "v_items"));

            let cols = list_table_columns(&handle, &temp_db, Some("app"), "items").await?;
            assert_eq!(cols.len(), 4);
            assert_eq!(cols[0].column_key, "PRI");

            let idxs = list_table_indexes(&handle, &temp_db, Some("app"), "items").await?;
            assert!(!idxs.is_empty());

            let ddl = get_table_ddl(&handle, &temp_db, Some("app"), "items").await?;
            assert!(ddl.contains("CREATE TABLE [app].[items]"));

            let vdef = get_object_definition(&handle, &temp_db, Some("app"), "view", "v_items").await?;
            assert!(vdef.to_ascii_uppercase().contains("CREATE VIEW"));

            let page = browse_table(
                &handle,
                &temp_db,
                Some("app"),
                "items",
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
            assert_eq!(page.result.rows[0][0], CellValue::Int("9007199254740993".into()));
            assert_eq!(page.result.rows[0][1], CellValue::Decimal("1234.5678".into()));

            // P3: table design (ER metadata) + transactional row mutations + export fetch
            let design = get_table_design(&handle, &temp_db, Some("app"), "items").await?;
            assert_eq!(design.columns.len(), 4);
            let mres = apply_mutations(
                &handle,
                false,
                &temp_db,
                Some("app"),
                "items",
                &[
                    TableMutation::Insert {
                        values: vec![
                            ColumnValueInput { column: "id".into(), value: Some("3".into()), is_null: false },
                            ColumnValueInput { column: "amount".into(), value: Some("9.99".into()), is_null: false },
                            ColumnValueInput { column: "label".into(), value: Some("gamma".into()), is_null: false },
                            ColumnValueInput { column: "created_at".into(), value: Some("2027-01-03 00:00:00".into()), is_null: false },
                        ],
                    },
                    TableMutation::Update {
                        pk: vec![ColumnValueInput { column: "id".into(), value: Some("3".into()), is_null: false }],
                        changes: vec![ColumnValueInput { column: "label".into(), value: Some("gamma2".into()), is_null: false }],
                    },
                    TableMutation::Delete {
                        pk: vec![ColumnValueInput { column: "id".into(), value: Some("3".into()), is_null: false }],
                    },
                ],
            )
            .await?;
            assert_eq!((mres.inserted, mres.updated, mres.deleted), (1, 1, 1));
            let (ecols, erows) = fetch_export_table_rows(&handle, &temp_db, Some("app"), "items", &[], None).await?;
            assert_eq!(ecols.len(), 4);
            assert_eq!(erows.len(), 2);

            // Read-only guard
            let ro_err = execute_statements(
                &handle,
                true,
                Some(&temp_db),
                &["DROP TABLE app.items".into()],
                Some(10),
                |_| {},
            )
            .await;
            assert!(ro_err.is_err());

            // Explain & processlist
            let plan = explain_query(&handle, true, Some(&temp_db), "SELECT * FROM app.items").await?;
            assert!(!plan.tabular.rows.is_empty());
            let procs = list_processlist(&handle).await?;
            assert!(!procs.is_empty());

            // Maintenance
            table_maintenance(
                &handle,
                false,
                &temp_db,
                Some("app"),
                "items",
                &TableMaintenanceAction::Duplicate {
                    new_name: "items_copy".into(),
                    with_data: true,
                },
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                Some("app"),
                "items_copy",
                &TableMaintenanceAction::Rename {
                    new_name: "items_renamed".into(),
                },
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                Some("app"),
                "items_renamed",
                &TableMaintenanceAction::Truncate,
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                Some("app"),
                "items_renamed",
                &TableMaintenanceAction::DropTable,
            )
            .await?;
            Ok(())
        }
        .await;

        let cleanup_res = drop_database(&handle, false, &temp_db).await;
        handle.disconnect_all().await;
        suite_res.expect("mssql live e2e suite failed");
        cleanup_res.expect("failed to drop temporary mssql e2e database");
    }

    #[test]
    fn generates_and_validates_mssql_table_design_ddl() {
        let draft = TableDesignDraft {
            name: "orders".into(),
            engine: "SQL Server".into(),
            charset: String::new(),
            collation: String::new(),
            comment: String::new(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    column_type: "INT".into(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: true,
                    default_value: None,
                    comment: String::new(),
                },
                ColumnDesign {
                    original_name: None,
                    name: "amount".into(),
                    column_type: "DECIMAL(10,2)".into(),
                    nullable: false,
                    primary_key: false,
                    auto_increment: false,
                    default_value: Some("0".into()),
                    comment: String::new(),
                },
            ],
            indexes: vec![IndexDesign {
                original_name: None,
                name: "ix_orders_amount".into(),
                columns: vec!["amount".into()],
                unique: false,
                index_type: "NONCLUSTERED".into(),
            }],
            foreign_keys: vec![],
        };
        let create_sql = generate_create_table_sql(Some("app"), &draft).unwrap();
        assert!(create_sql[0].contains("CREATE TABLE [app].[orders]"));
        assert!(create_sql[0].contains("IDENTITY(1,1)"));
        assert!(create_sql[1].contains("CREATE INDEX [ix_orders_amount] ON [app].[orders] ([amount])"));

        let mut modified = draft.clone();
        modified.columns[0].original_name = Some("id".into());
        modified.columns[1].original_name = Some("amount".into());
        modified.columns[1].column_type = "DECIMAL(18,4)".into();
        modified.indexes[0].original_name = Some("ix_orders_amount".into());
        let mut orig = draft.clone();
        orig.columns[0].original_name = Some("id".into());
        orig.columns[1].original_name = Some("amount".into());
        orig.indexes[0].original_name = Some("ix_orders_amount".into());
        let alter_sql = generate_alter_table_sql(Some("app"), &orig, &modified).unwrap();
        assert!(alter_sql.iter().any(|s| s.contains("ALTER COLUMN [amount] DECIMAL(18,4) NOT NULL")));

        let mut evil = draft.clone();
        evil.columns[1].column_type = "INT; DROP TABLE users--".into();
        assert!(generate_create_table_sql(Some("app"), &evil).is_err());

        let mut dup = draft;
        let mut c2 = dup.columns[0].clone();
        c2.name = "ID".into();
        dup.columns.push(c2);
        assert!(generate_create_table_sql(Some("app"), &dup).is_err());
    }
}
