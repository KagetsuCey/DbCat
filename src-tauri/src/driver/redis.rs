use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::TlsConnector;

use crate::driver::proxy::{BoxedStream, NoCertificateVerification};
use crate::driver::{ConnectionConfig, PingResult, ProcessInfo, TlsMode};
use crate::error::AppError;

const MAX_RESP_DEPTH: usize = 32;
const MAX_RESP_BULK_BYTES: usize = 64 * 1024 * 1024;
const MAX_RESP_ARRAY_LEN: usize = 1_000_000;
const DEFAULT_DETAIL_LIMIT: usize = 500;
const MAX_DETAIL_LIMIT: usize = 5000;

#[derive(Debug, Clone, PartialEq)]
pub enum RespValue {
    SimpleString(String),
    Error(String),
    Integer(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<RespValue>>),
}

impl RespValue {
    pub fn as_string_lossy(&self) -> Option<String> {
        match self {
            Self::SimpleString(s) | Self::Error(s) => Some(s.clone()),
            Self::Integer(i) => Some(i.to_string()),
            Self::Bulk(Some(b)) => Some(String::from_utf8_lossy(b).into_owned()),
            Self::Bulk(None) | Self::Array(None) => None,
            Self::Array(Some(_)) => Some(self.format_cli()),
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bulk(Some(b)) => Some(b.as_slice()),
            Self::SimpleString(s) => Some(s.as_bytes()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(i) => Some(*i),
            Self::SimpleString(s) => s.trim().parse().ok(),
            Self::Bulk(Some(b)) => std::str::from_utf8(b).ok()?.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Self::SimpleString(_) => "simple_string",
            Self::Error(_) => "error",
            Self::Integer(_) => "integer",
            Self::Bulk(_) => "bulk_string",
            Self::Array(_) => "array",
        }
    }

    pub fn format_cli(&self) -> String {
        self.format_cli_indent(0)
    }

    fn format_cli_indent(&self, indent: usize) -> String {
        match self {
            Self::SimpleString(s) => s.clone(),
            Self::Error(e) => format!("(error) {e}"),
            Self::Integer(i) => format!("(integer) {i}"),
            Self::Bulk(None) => "(nil)".into(),
            Self::Bulk(Some(b)) => match std::str::from_utf8(b) {
                Ok(s) => s.to_string(),
                Err(_) => format!("(binary {} bytes) 0x{}", b.len(), hex::encode(b)),
            },
            Self::Array(None) => "(empty array)".into(),
            Self::Array(Some(items)) if items.is_empty() => "(empty array)".into(),
            Self::Array(Some(items)) => {
                let pad = " ".repeat(indent);
                let mut lines = Vec::with_capacity(items.len());
                for (idx, item) in items.iter().enumerate() {
                    let prefix = format!("{pad}{}) ", idx + 1);
                    let body = item.format_cli_indent(indent + prefix.len().min(6));
                    lines.push(format!("{prefix}{body}"));
                }
                lines.join("\n")
            }
        }
    }
}

pub fn encode_command(args: &[&[u8]]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(args.len() * 16 + 8);
    buf.extend_from_slice(format!("*{}\r\n", args.len()).as_bytes());
    for arg in args {
        buf.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
        buf.extend_from_slice(arg);
        buf.extend_from_slice(b"\r\n");
    }
    buf
}

const MAX_RESP_LINE_BYTES: usize = 64 * 1024;

async fn read_crlf_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<String, AppError> {
    let mut line = Vec::new();
    let mut taken = reader.take(MAX_RESP_LINE_BYTES as u64 + 1);
    let n = taken
        .read_until(b'\n', &mut line)
        .await
        .map_err(|e| AppError::Driver(format!("Redis read error: {e}")))?;
    if n == 0 {
        return Err(AppError::Driver("Redis connection closed by server".into()));
    }
    if line.len() > MAX_RESP_LINE_BYTES {
        return Err(AppError::Driver("Redis response line exceeds 64 KB limit".into()));
    }
    while line.ends_with(b"\n") || line.ends_with(b"\r") {
        line.pop();
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

pub async fn read_resp_value<R: AsyncBufRead + Unpin + Send>(
    reader: &mut R,
) -> Result<RespValue, AppError> {
    read_resp_value_depth(reader, 0).await
}

fn read_resp_value_depth<'a, R: AsyncBufRead + Unpin + Send>(
    reader: &'a mut R,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<RespValue, AppError>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_RESP_DEPTH {
            return Err(AppError::Driver(
                "Redis RESP nesting depth exceeded safety limit".into(),
            ));
        }

        let line = read_crlf_line(reader).await?;
        let Some((prefix, rest)) = line.split_at_checked(1) else {
            return Err(AppError::Driver("Empty Redis RESP frame".into()));
        };

        match prefix {
            "+" => Ok(RespValue::SimpleString(rest.to_string())),
            "-" => Ok(RespValue::Error(rest.to_string())),
            ":" => {
                let n = rest
                    .trim()
                    .parse::<i64>()
                    .map_err(|e| AppError::Driver(format!("Invalid Redis integer '{rest}': {e}")))?;
                Ok(RespValue::Integer(n))
            }
            "$" => {
                let len = rest
                    .trim()
                    .parse::<isize>()
                    .map_err(|e| AppError::Driver(format!("Invalid Redis bulk length '{rest}': {e}")))?;
                if len < 0 {
                    return Ok(RespValue::Bulk(None));
                }
                let ulen = len as usize;
                if ulen > MAX_RESP_BULK_BYTES {
                    return Err(AppError::Driver(format!(
                        "Redis bulk payload exceeds 64 MB limit ({ulen} bytes)"
                    )));
                }
                let mut data = vec![0u8; ulen];
                reader
                    .read_exact(&mut data)
                    .await
                    .map_err(|e| AppError::Driver(format!("Redis bulk read error: {e}")))?;
                let mut crlf = [0u8; 2];
                reader
                    .read_exact(&mut crlf)
                    .await
                    .map_err(|e| AppError::Driver(format!("Redis CRLF read error: {e}")))?;
                if crlf != *b"\r\n" {
                    return Err(AppError::Driver("Malformed Redis bulk frame terminator".into()));
                }
                Ok(RespValue::Bulk(Some(data)))
            }
            "*" => {
                let count = rest.trim().parse::<isize>().map_err(|e| {
                    AppError::Driver(format!("Invalid Redis array length '{rest}': {e}"))
                })?;
                if count < 0 {
                    return Ok(RespValue::Array(None));
                }
                let ucount = count as usize;
                if ucount > MAX_RESP_ARRAY_LEN {
                    return Err(AppError::Driver(format!(
                        "Redis array exceeds safety limit ({ucount} elements)"
                    )));
                }
                let mut items = Vec::with_capacity(ucount.min(1024));
                for _ in 0..ucount {
                    items.push(read_resp_value_depth(reader, depth + 1).await?);
                }
                Ok(RespValue::Array(Some(items)))
            }
            other => Err(AppError::Driver(format!(
                "Unsupported Redis RESP frame prefix: '{other}'"
            ))),
        }
    })
}

/// Shell-like Redis CLI command tokenizer supporting single/double quotes and `\xNN` escapes.
pub fn split_redis_command_line(input: &str) -> Result<Vec<Vec<u8>>, AppError> {
    let mut args = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }

        let mut token: Vec<u8> = Vec::new();
        let mut in_single = false;
        let mut in_double = false;

        while i < chars.len() {
            let ch = chars[i];
            if in_single {
                if ch == '\\' && i + 1 < chars.len() && (chars[i + 1] == '\'' || chars[i + 1] == '\\')
                {
                    let mut buf = [0u8; 4];
                    token.extend_from_slice(chars[i + 1].encode_utf8(&mut buf).as_bytes());
                    i += 2;
                    continue;
                }
                if ch == '\'' {
                    in_single = false;
                    i += 1;
                    continue;
                }
                let mut buf = [0u8; 4];
                token.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                i += 1;
                continue;
            }

            if in_double {
                if ch == '\\' && i + 1 < chars.len() {
                    match chars[i + 1] {
                        'n' => {
                            token.push(b'\n');
                            i += 2;
                        }
                        'r' => {
                            token.push(b'\r');
                            i += 2;
                        }
                        't' => {
                            token.push(b'\t');
                            i += 2;
                        }
                        'b' => {
                            token.push(0x08);
                            i += 2;
                        }
                        'a' => {
                            token.push(0x07);
                            i += 2;
                        }
                        '"' => {
                            token.push(b'"');
                            i += 2;
                        }
                        '\\' => {
                            token.push(b'\\');
                            i += 2;
                        }
                        'x' if i + 3 < chars.len() => {
                            let hex_pair: String = chars[i + 2..i + 4].iter().collect();
                            if let Ok(byte) = u8::from_str_radix(&hex_pair, 16) {
                                token.push(byte);
                                i += 4;
                            } else {
                                token.push(b'x');
                                i += 2;
                            }
                        }
                        other => {
                            let mut buf = [0u8; 4];
                            token.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                            i += 2;
                        }
                    }
                    continue;
                }
                if ch == '"' {
                    in_double = false;
                    i += 1;
                    continue;
                }
                let mut buf = [0u8; 4];
                token.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                i += 1;
                continue;
            }

            if ch.is_whitespace() {
                break;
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
            let mut buf = [0u8; 4];
            token.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            i += 1;
        }

        if in_single || in_double {
            return Err(AppError::InvalidInput(
                "Unclosed quote in Redis command".into(),
            ));
        }
        args.push(token);
    }

    Ok(args)
}

pub fn is_read_only_redis_command(args: &[Vec<u8>]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    let cmd = String::from_utf8_lossy(first).to_ascii_uppercase();
    let sub = args
        .get(1)
        .map(|s| String::from_utf8_lossy(s).to_ascii_uppercase());

    match cmd.as_str() {
        "PING" | "ECHO" | "INFO" | "DBSIZE" | "SELECT" | "SCAN" | "TYPE" | "TTL" | "PTTL"
        | "EXISTS" | "GET" | "MGET" | "STRLEN" | "GETRANGE" | "HGET" | "HGETALL" | "HKEYS"
        | "HVALS" | "HLEN" | "HSCAN" | "HEXISTS" | "HMGET" | "LRANGE" | "LLEN" | "LINDEX"
        | "SMEMBERS" | "SCARD" | "SISMEMBER" | "SMISMEMBER" | "SSCAN" | "ZRANGE" | "ZREVRANGE"
        | "ZRANGEBYSCORE" | "ZREVRANGEBYSCORE" | "ZCARD" | "ZSCORE" | "ZRANK" | "ZREVRANK"
        | "ZSCAN" | "ZCOUNT" | "XLEN" | "XRANGE" | "XREVRANGE" | "TIME" | "KEYS" | "COMMAND"
        | "ROLE" | "LASTSAVE" => true,
        "CLIENT" => matches!(
            sub.as_deref(),
            Some("LIST" | "INFO" | "ID" | "GETNAME")
        ),
        "SLOWLOG" => matches!(sub.as_deref(), Some("GET" | "LEN")),
        "MEMORY" => matches!(sub.as_deref(), Some("USAGE" | "STATS" | "DOCTOR")),
        "OBJECT" => matches!(sub.as_deref(), Some("ENCODING" | "IDLETIME" | "FREQ" | "REFCOUNT")),
        "CONFIG" => matches!(sub.as_deref(), Some("GET")),
        "CLUSTER" => matches!(sub.as_deref(), Some("INFO" | "NODES" | "SLOTS" | "SHARDS")),
        "XINFO" => matches!(sub.as_deref(), Some("STREAM" | "GROUPS" | "CONSUMERS")),
        _ => false,
    }
}

pub fn is_streaming_redis_command(args: &[Vec<u8>]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    let cmd = String::from_utf8_lossy(first).to_ascii_uppercase();
    matches!(
        cmd.as_str(),
        "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "MONITOR" | "SYNC" | "PSYNC"
    )
}

pub fn is_destructive_redis_command(args: &[Vec<u8>]) -> Option<&'static str> {
    let first = args.first()?;
    let cmd = String::from_utf8_lossy(first).to_ascii_uppercase();
    let sub = args
        .get(1)
        .map(|s| String::from_utf8_lossy(s).to_ascii_uppercase());

    match cmd.as_str() {
        "FLUSHDB" => Some("flush_db"),
        "FLUSHALL" => Some("flush_all"),
        "SHUTDOWN" => Some("shutdown"),
        "SWAPDB" => Some("swap_db"),
        "DEL" | "UNLINK" => Some("delete_keys"),
        "DEBUG" => Some("debug"),
        "SLAVEOF" => Some("replication_change"),
        "REPLICAOF" => Some("replication_change"),
        "CONFIG" if sub.as_deref() == Some("SET") => Some("config_set"),
        "SCRIPT" if sub.as_deref() == Some("FLUSH") => Some("script_flush"),
        "ACL" => Some("acl_change"),
        _ => None,
    }
}

// ---------- DTOs ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisDbInfo {
    pub index: u32,
    pub name: String,
    pub keys: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisKeyEntry {
    pub key: String,
    pub key_type: String,
    pub ttl: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisScanResult {
    pub cursor: String,
    pub keys: Vec<RedisKeyEntry>,
    pub db_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisHashField {
    pub field: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisZSetMember {
    pub member: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisStreamEntry {
    pub id: String,
    pub fields: Vec<RedisHashField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RedisKeyValue {
    String {
        value: String,
        is_binary: bool,
        hex: Option<String>,
        byte_len: usize,
    },
    Hash {
        entries: Vec<RedisHashField>,
        total: u64,
    },
    List {
        items: Vec<String>,
        total: u64,
    },
    Set {
        members: Vec<String>,
        total: u64,
    },
    ZSet {
        members: Vec<RedisZSetMember>,
        total: u64,
    },
    Stream {
        entries: Vec<RedisStreamEntry>,
        total: u64,
    },
    Unsupported {
        raw_type: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisKeyDetail {
    pub key: String,
    pub key_type: String,
    pub ttl: i64,
    pub encoding: Option<String>,
    pub memory_bytes: Option<i64>,
    pub value: RedisKeyValue,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RedisCreateKeyInput {
    pub key: String,
    pub key_type: String,
    #[serde(default)]
    pub string_value: Option<String>,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub ttl_secs: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RedisCollectionMutation {
    HashSet { field: String, value: String },
    HashDelete { field: String },
    ListPush { value: String, left: bool },
    ListSet { index: i64, value: String },
    ListRemove { value: String },
    SetAdd { member: String },
    SetRemove { member: String },
    ZSetAdd { member: String, score: f64 },
    ZSetRemove { member: String },
    StreamAdd { fields: Vec<RedisHashField> },
    StreamDelete { id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisCommandOutput {
    pub command: String,
    pub result_type: String,
    pub formatted: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisServerInfo {
    pub version: String,
    pub mode: String,
    pub os: String,
    pub uptime_secs: u64,
    pub connected_clients: u64,
    pub used_memory_human: String,
    pub used_memory_peak_human: String,
    pub total_commands_processed: u64,
    pub instantaneous_ops_per_sec: u64,
    pub role: String,
    pub databases: Vec<RedisDbInfo>,
    pub raw_sections: BTreeMap<String, Vec<(String, String)>>,
}

// ---------- Transport & Handle ----------

#[allow(deprecated)]
fn build_redis_tls_connector(config: &ConnectionConfig) -> Result<TlsConnector, AppError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_config = if config.options.accept_invalid_certs {
        ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("Redis TLS init failed: {e}")))?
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
            .map_err(|e| AppError::Driver(format!("Redis TLS init failed: {e}")))?
            .with_root_certificates(root_store)
            .with_no_client_auth()
    };
    Ok(TlsConnector::from(Arc::new(tls_config)))
}

struct RedisConn {
    reader: BufReader<BoxedStream>,
    current_db: u32,
}

impl RedisConn {
    async fn send_raw(&mut self, args: &[&[u8]]) -> Result<RespValue, AppError> {
        let encoded = encode_command(args);
        self.reader
            .get_mut()
            .write_all(&encoded)
            .await
            .map_err(|e| AppError::Driver(format!("Redis write error: {e}")))?;
        self.reader
            .get_mut()
            .flush()
            .await
            .map_err(|e| AppError::Driver(format!("Redis flush error: {e}")))?;
        read_resp_value(&mut self.reader).await
    }

    async fn pipeline_raw(&mut self, commands: &[Vec<&[u8]>]) -> Result<Vec<RespValue>, AppError> {
        let mut batch = Vec::new();
        for cmd in commands {
            batch.extend_from_slice(&encode_command(cmd));
        }
        self.reader
            .get_mut()
            .write_all(&batch)
            .await
            .map_err(|e| AppError::Driver(format!("Redis pipeline write error: {e}")))?;
        self.reader
            .get_mut()
            .flush()
            .await
            .map_err(|e| AppError::Driver(format!("Redis pipeline flush error: {e}")))?;

        let mut results = Vec::with_capacity(commands.len());
        for _ in 0..commands.len() {
            results.push(read_resp_value(&mut self.reader).await?);
        }
        Ok(results)
    }
}

fn parse_db_index(raw: Option<&str>) -> u32 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    let lower = s.to_ascii_lowercase();
    let num_part = lower.strip_prefix("db").unwrap_or(&lower);
    num_part.parse::<u32>().unwrap_or(0)
}

async fn dial_stream(
    config: &ConnectionConfig,
    local_port: Option<u16>,
    use_tls: bool,
) -> Result<BoxedStream, AppError> {
    let (target_host, target_port) = match local_port {
        Some(p) => ("127.0.0.1", p),
        None => (config.host.trim(), config.port),
    };
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let tcp = tokio::time::timeout(timeout_dur, TcpStream::connect((target_host, target_port)))
        .await
        .map_err(|_| {
            AppError::Driver(format!(
                "Redis connection timed out after {}s",
                timeout_dur.as_secs()
            ))
        })?
        .map_err(|e| AppError::Driver(format!("Redis TCP connect failed: {e}")))?;
    let _ = tcp.set_nodelay(true);

    if !use_tls {
        return Ok(Box::new(tcp));
    }

    let connector = build_redis_tls_connector(config)?;
    let sni_name = ServerName::try_from(config.host.trim().to_string())
        .map_err(|e| AppError::InvalidInput(format!("Invalid Redis TLS server name: {e}")))?;
    let tls_stream = tokio::time::timeout(timeout_dur, connector.connect(sni_name, tcp))
        .await
        .map_err(|_| {
            AppError::Driver(format!(
                "Redis TLS handshake timed out after {}s",
                timeout_dur.as_secs()
            ))
        })?
        .map_err(|e| AppError::Driver(format!("Redis TLS handshake failed: {e}")))?;
    Ok(Box::new(tls_stream))
}

async fn open_redis_conn(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<RedisConn, AppError> {
    let stream = match config.options.tls_mode {
        TlsMode::Disabled => dial_stream(config, local_port, false).await?,
        TlsMode::Required => dial_stream(config, local_port, true).await?,
        TlsMode::Preferred => match dial_stream(config, local_port, true).await {
            Ok(s) => s,
            Err(tls_err) => {
                let lower = tls_err.to_string().to_ascii_lowercase();
                if lower.contains("certificate")
                    || lower.contains("unknown issuer")
                    || lower.contains("invalid peer")
                    || lower.contains("expired")
                    || lower.contains("self-signed")
                {
                    return Err(tls_err);
                }
                dial_stream(config, local_port, false).await?
            }
        },
    };

    let mut conn = RedisConn {
        reader: BufReader::new(stream),
        current_db: 0,
    };

    if let Some(pw) = config.password.as_deref().filter(|p| !p.is_empty()) {
        let user = config.username.trim();
        let auth_resp = if !user.is_empty() {
            match conn.send_raw(&[b"AUTH", user.as_bytes(), pw.as_bytes()]).await? {
                RespValue::Error(msg)
                    if msg.to_ascii_lowercase().contains("wrong number of arguments") =>
                {
                    conn.send_raw(&[b"AUTH", pw.as_bytes()]).await?
                }
                other => other,
            }
        } else {
            conn.send_raw(&[b"AUTH", pw.as_bytes()]).await?
        };
        if let RespValue::Error(msg) = auth_resp {
            return Err(AppError::Driver(format!("Redis AUTH failed: {msg}")));
        }
    }

    let initial_db = parse_db_index(config.database.as_deref());
    if initial_db > 0 {
        let db_str = initial_db.to_string();
        let resp = conn.send_raw(&[b"SELECT", db_str.as_bytes()]).await?;
        if let RespValue::Error(msg) = resp {
            return Err(AppError::Driver(format!("Redis SELECT failed: {msg}")));
        }
        conn.current_db = initial_db;
    }

    Ok(conn)
}

#[derive(Clone)]
pub struct RedisHandle {
    pub config: Arc<ConnectionConfig>,
    pub local_port: Option<u16>,
    pub default_db: u32,
    conn: Arc<Mutex<Option<RedisConn>>>,
}

impl RedisHandle {
    pub async fn disconnect(&self) {
        let mut guard = self.conn.lock().await;
        *guard = None;
    }

    async fn with_conn_retry<F, T>(&self, db: u32, allow_retry: bool, args: &[&[u8]], map: F) -> Result<T, AppError>
    where
        F: FnOnce(RespValue) -> Result<T, AppError>,
    {
        let mut guard = self.conn.lock().await;
        if guard.is_none() {
            *guard = Some(open_redis_conn(&self.config, self.local_port).await?);
        }
        let res = Self::exec_inner(guard.as_mut().unwrap(), db, args).await;
        match res {
            Ok(val) => map(val),
            Err(err) if allow_retry && !matches!(err, AppError::InvalidInput(_)) => {
                // Reconnect once for idempotent read commands when idle TCP drops.
                *guard = None;
                let fresh = open_redis_conn(&self.config, self.local_port).await?;
                *guard = Some(fresh);
                let val = Self::exec_inner(guard.as_mut().unwrap(), db, args).await?;
                map(val)
            }
            Err(err) => {
                if matches!(err, AppError::Driver(_)) {
                    *guard = None;
                }
                Err(err)
            }
        }
    }

    async fn exec_inner(
        conn: &mut RedisConn,
        db: u32,
        args: &[&[u8]],
    ) -> Result<RespValue, AppError> {
        if conn.current_db != db {
            let db_str = db.to_string();
            let sel = conn.send_raw(&[b"SELECT", db_str.as_bytes()]).await?;
            if let RespValue::Error(msg) = sel {
                return Err(AppError::Driver(format!("Redis SELECT {db} failed: {msg}")));
            }
            conn.current_db = db;
        }
        let resp = conn.send_raw(args).await?;
        if let (Some(cmd), Some(arg), RespValue::SimpleString(status)) =
            (args.first(), args.get(1), &resp)
        {
            if cmd.eq_ignore_ascii_case(b"SELECT") && status.eq_ignore_ascii_case("OK") {
                if let Ok(Ok(parsed)) = std::str::from_utf8(arg).map(|s| s.parse::<u32>()) {
                    conn.current_db = parsed;
                }
            }
        }
        Ok(resp)
    }

    pub async fn exec(&self, db: u32, args: &[&[u8]], retry_safe: bool) -> Result<RespValue, AppError> {
        let timeout_dur = Duration::from_secs(
            self.config.options.connect_timeout_secs.clamp(5, 120),
        );
        match tokio::time::timeout(
            timeout_dur,
            self.with_conn_retry(db, retry_safe, args, Ok),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => {
                let mut guard = self.conn.lock().await;
                *guard = None;
                Err(AppError::Driver(format!(
                    "Redis command timed out after {}s",
                    timeout_dur.as_secs()
                )))
            }
        }
    }

    pub async fn pipeline(&self, db: u32, commands: &[Vec<&[u8]>]) -> Result<Vec<RespValue>, AppError> {
        if commands.is_empty() {
            return Ok(Vec::new());
        }
        let timeout_dur = Duration::from_secs(
            self.config.options.connect_timeout_secs.clamp(5, 120),
        );
        let fut = async {
            let mut guard = self.conn.lock().await;
            if guard.is_none() {
                *guard = Some(open_redis_conn(&self.config, self.local_port).await?);
            }
            let c = guard.as_mut().unwrap();
            if c.current_db != db {
                let db_str = db.to_string();
                let sel = c.send_raw(&[b"SELECT", db_str.as_bytes()]).await?;
                if let RespValue::Error(msg) = sel {
                    return Err(AppError::Driver(format!("Redis SELECT {db} failed: {msg}")));
                }
                c.current_db = db;
            }
            match c.pipeline_raw(commands).await {
                Ok(res) => Ok(res),
                Err(_err) => {
                    // Retry once on a fresh connection when a pooled idle socket dropped.
                    *guard = None;
                    let mut fresh = open_redis_conn(&self.config, self.local_port).await?;
                    if fresh.current_db != db {
                        let db_str = db.to_string();
                        let sel = fresh.send_raw(&[b"SELECT", db_str.as_bytes()]).await?;
                        if let RespValue::Error(msg) = sel {
                            return Err(AppError::Driver(format!("Redis SELECT {db} failed: {msg}")));
                        }
                        fresh.current_db = db;
                    }
                    let retry = fresh.pipeline_raw(commands).await;
                    if retry.is_ok() {
                        *guard = Some(fresh);
                    }
                    retry
                }
            }
        };
        match tokio::time::timeout(timeout_dur, fut).await {
            Ok(res) => res,
            Err(_) => {
                let mut guard = self.conn.lock().await;
                *guard = None;
                Err(AppError::Driver(format!(
                    "Redis pipeline timed out after {}s",
                    timeout_dur.as_secs()
                )))
            }
        }
    }
}

fn extract_redis_version(info_text: &str) -> String {
    for line in info_text.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("valkey_version:") {
            return format!("Valkey {v}");
        }
        if let Some(v) = trimmed.strip_prefix("redis_version:") {
            return format!("Redis {v}");
        }
    }
    "Redis".into()
}

pub async fn connect(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<(RedisHandle, PingResult), AppError> {
    let started = Instant::now();
    let mut conn = open_redis_conn(config, local_port).await?;
    let ping_resp = conn.send_raw(&[b"PING"]).await?;
    if let RespValue::Error(msg) = ping_resp {
        return Err(AppError::Driver(format!("Redis PING failed: {msg}")));
    }
    let version = match conn.send_raw(&[b"INFO", b"server"]).await {
        Ok(RespValue::Bulk(Some(b))) => extract_redis_version(&String::from_utf8_lossy(&b)),
        _ => "Redis".into(),
    };
    let default_db = conn.current_db;
    let handle = RedisHandle {
        config: Arc::new(config.clone()),
        local_port,
        default_db,
        conn: Arc::new(Mutex::new(Some(conn))),
    };
    Ok((
        handle,
        PingResult {
            server_version: version,
            latency_ms: started.elapsed().as_millis() as u64,
        },
    ))
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let tunnel = crate::driver::tunnel::start_forwarder(config).await?;
    let local_port = tunnel.as_ref().map(|h| h.local_port);
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let res = tokio::time::timeout(timeout_dur, connect(config, local_port)).await;
    match res {
        Ok(Ok((handle, ping))) => {
            handle.disconnect().await;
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
                t.shutdown().await;
            }
            Err(AppError::Driver(format!(
                "Redis connection timed out after {}s",
                timeout_dur.as_secs()
            )))
        }
    }
}

// ---------- Parsing Helpers ----------

pub fn parse_info_sections(raw: &str) -> BTreeMap<String, Vec<(String, String)>> {
    let mut sections: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut cur = "general".to_string();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(header) = trimmed.strip_prefix('#') {
            cur = header.trim().to_string();
            sections.entry(cur.clone()).or_default();
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            sections
                .entry(cur.clone())
                .or_default()
                .push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    sections
}

pub fn parse_info_keyspace(raw: &str, db_count: u32) -> Vec<RedisDbInfo> {
    let mut key_counts: BTreeMap<u32, u64> = BTreeMap::new();
    let mut max_seen = db_count.max(1);
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("db") {
            if let Some((idx_str, stats)) = rest.split_once(':') {
                if let Ok(idx) = idx_str.parse::<u32>() {
                    let keys = stats
                        .split(',')
                        .find_map(|p| p.trim().strip_prefix("keys="))
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(0);
                    key_counts.insert(idx, keys);
                    max_seen = max_seen.max(idx + 1);
                }
            }
        }
    }
    (0..max_seen.min(256))
        .map(|index| RedisDbInfo {
            index,
            name: format!("db{index}"),
            keys: key_counts.get(&index).copied().unwrap_or(0),
        })
        .collect()
}

pub fn parse_client_list(raw: &str) -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut id: u64 = 0;
        let mut user = String::new();
        let mut host = String::new();
        let mut db: Option<String> = None;
        let mut idle: i64 = 0;
        let mut flags = String::new();
        let mut cmd = String::new();
        for pair in trimmed.split_whitespace() {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "id" => id = v.parse().unwrap_or(0),
                    "user" => user = v.to_string(),
                    "addr" => host = v.to_string(),
                    "db" => db = Some(format!("db{v}")),
                    "idle" => idle = v.parse().unwrap_or(0),
                    "flags" => flags = v.to_string(),
                    "cmd" => cmd = v.to_string(),
                    _ => {}
                }
            }
        }
        if id > 0 || !host.is_empty() {
            out.push(ProcessInfo {
                id,
                user: if user.is_empty() { "default".into() } else { user },
                host,
                db,
                command: if cmd.is_empty() { "idle".into() } else { cmd },
                time: idle,
                state: if flags.is_empty() { None } else { Some(flags) },
                info: None,
            });
        }
    }
    out
}

fn ensure_ok(resp: RespValue, label: &str) -> Result<RespValue, AppError> {
    match resp {
        RespValue::Error(msg) => Err(AppError::Driver(format!("Redis {label} error: {msg}"))),
        other => Ok(other),
    }
}

// ---------- High-Level Operations ----------

pub async fn list_redis_databases(handle: &RedisHandle) -> Result<Vec<RedisDbInfo>, AppError> {
    let db_count: u32 = match handle
        .exec(handle.default_db, &[b"CONFIG", b"GET", b"databases"], true)
        .await
    {
        Ok(RespValue::Array(Some(items))) if items.len() >= 2 => items[1]
            .as_string_lossy()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(16),
        _ => 16,
    };

    let ks_raw = match handle
        .exec(handle.default_db, &[b"INFO", b"keyspace"], true)
        .await
    {
        Ok(RespValue::Bulk(Some(b))) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    };
    Ok(parse_info_keyspace(&ks_raw, db_count))
}

pub async fn list_databases(handle: &RedisHandle) -> Result<Vec<String>, AppError> {
    let dbs = list_redis_databases(handle).await?;
    Ok(dbs.into_iter().map(|d| d.name).collect())
}

pub async fn scan_keys(
    handle: &RedisHandle,
    db: u32,
    cursor: &str,
    pattern: &str,
    count: u32,
    type_filter: Option<&str>,
) -> Result<RedisScanResult, AppError> {
    let pat = if pattern.trim().is_empty() {
        "*"
    } else {
        pattern.trim()
    };
    let cur = if cursor.trim().is_empty() {
        "0"
    } else {
        cursor.trim()
    };
    let cnt_str = count.clamp(10, 1000).to_string();
    let tf = type_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

    let scan_resp = if let Some(t) = tf {
        match handle
            .exec(
                db,
                &[
                    b"SCAN",
                    cur.as_bytes(),
                    b"MATCH",
                    pat.as_bytes(),
                    b"COUNT",
                    cnt_str.as_bytes(),
                    b"TYPE",
                    t.as_bytes(),
                ],
                true,
            )
            .await?
        {
            RespValue::Error(msg) if msg.to_ascii_lowercase().contains("syntax") => {
                // Fallback for Redis < 6.0 without TYPE option.
                handle
                    .exec(
                        db,
                        &[
                            b"SCAN",
                            cur.as_bytes(),
                            b"MATCH",
                            pat.as_bytes(),
                            b"COUNT",
                            cnt_str.as_bytes(),
                        ],
                        true,
                    )
                    .await?
            }
            other => other,
        }
    } else {
        handle
            .exec(
                db,
                &[
                    b"SCAN",
                    cur.as_bytes(),
                    b"MATCH",
                    pat.as_bytes(),
                    b"COUNT",
                    cnt_str.as_bytes(),
                ],
                true,
            )
            .await?
    };

    let scan_resp = ensure_ok(scan_resp, "SCAN")?;
    let (next_cursor, raw_keys) = match scan_resp {
        RespValue::Array(Some(mut parts)) if parts.len() == 2 => {
            let ks_val = parts.pop().unwrap();
            let c_val = parts.pop().unwrap();
            let c_str = c_val.as_string_lossy().unwrap_or_else(|| "0".into());
            let ks = match ks_val {
                RespValue::Array(Some(arr)) => arr
                    .into_iter()
                    .filter_map(|v| v.as_string_lossy())
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            (c_str, ks)
        }
        other => {
            return Err(AppError::Driver(format!(
                "Unexpected Redis SCAN response: {}",
                other.format_cli()
            )));
        }
    };

    let db_size = match handle.exec(db, &[b"DBSIZE"], true).await {
        Ok(v) => v.as_i64().unwrap_or(0).max(0) as u64,
        Err(_) => 0,
    };

    let mut entries = Vec::with_capacity(raw_keys.len());
    if !raw_keys.is_empty() {
        let mut cmds: Vec<Vec<&[u8]>> = Vec::with_capacity(raw_keys.len() * 2);
        for k in &raw_keys {
            cmds.push(vec![b"TYPE", k.as_bytes()]);
            cmds.push(vec![b"TTL", k.as_bytes()]);
        }
        let meta = handle.pipeline(db, &cmds).await?;
        for (idx, key) in raw_keys.into_iter().enumerate() {
            let key_type = meta
                .get(idx * 2)
                .and_then(|v| v.as_string_lossy())
                .unwrap_or_else(|| "unknown".into());
            let ttl = meta
                .get(idx * 2 + 1)
                .and_then(|v| v.as_i64())
                .unwrap_or(-1);
            if let Some(t) = tf {
                if !key_type.eq_ignore_ascii_case(t) {
                    continue;
                }
            }
            entries.push(RedisKeyEntry { key, key_type, ttl });
        }
    }

    Ok(RedisScanResult {
        cursor: next_cursor,
        keys: entries,
        db_size,
    })
}

pub async fn get_key_detail(
    handle: &RedisHandle,
    db: u32,
    key: &str,
    limit: Option<usize>,
) -> Result<RedisKeyDetail, AppError> {
    let lim = limit.unwrap_or(DEFAULT_DETAIL_LIMIT).clamp(1, MAX_DETAIL_LIMIT);
    let key_b = key.as_bytes();

    let meta_cmds = vec![
        vec![b"TYPE".as_slice(), key_b],
        vec![b"TTL".as_slice(), key_b],
        vec![b"OBJECT".as_slice(), b"ENCODING".as_slice(), key_b],
        vec![b"MEMORY".as_slice(), b"USAGE".as_slice(), key_b],
    ];
    let meta = handle.pipeline(db, &meta_cmds).await?;
    let key_type = meta
        .first()
        .and_then(|v| v.as_string_lossy())
        .unwrap_or_else(|| "none".into());
    if key_type == "none" {
        return Err(AppError::NotFound(format!("Redis key not found: {key}")));
    }
    let ttl = meta.get(1).and_then(|v| v.as_i64()).unwrap_or(-1);
    let encoding = match meta.get(2) {
        Some(RespValue::Bulk(Some(b))) => Some(String::from_utf8_lossy(b).into_owned()),
        Some(RespValue::SimpleString(s)) => Some(s.clone()),
        _ => None,
    };
    let memory_bytes = meta.get(3).and_then(|v| match v {
        RespValue::Integer(n) => Some(*n),
        _ => None,
    });

    let value = match key_type.as_str() {
        "string" => {
            let resp = ensure_ok(handle.exec(db, &[b"GET", key_b], true).await?, "GET")?;
            let bytes = match resp {
                RespValue::Bulk(Some(b)) => b,
                RespValue::Bulk(None) => Vec::new(),
                other => other.as_string_lossy().unwrap_or_default().into_bytes(),
            };
            let byte_len = bytes.len();
            match String::from_utf8(bytes) {
                Ok(s) => RedisKeyValue::String {
                    value: s,
                    is_binary: false,
                    hex: None,
                    byte_len,
                },
                Err(err) => {
                    let raw = err.into_bytes();
                    let preview_len = raw.len().min(64 * 1024);
                    RedisKeyValue::String {
                        value: String::from_utf8_lossy(&raw[..preview_len]).into_owned(),
                        is_binary: true,
                        hex: Some(hex::encode(&raw[..preview_len])),
                        byte_len,
                    }
                }
            }
        }
        "hash" => {
            let total = handle
                .exec(db, &[b"HLEN", key_b], true)
                .await
                .ok()
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as u64;
            let mut entries = Vec::new();
            if total <= lim as u64 {
                let resp = ensure_ok(handle.exec(db, &[b"HGETALL", key_b], true).await?, "HGETALL")?;
                if let RespValue::Array(Some(arr)) = resp {
                    for pair in arr.chunks(2) {
                        if pair.len() == 2 {
                            entries.push(RedisHashField {
                                field: pair[0].as_string_lossy().unwrap_or_default(),
                                value: pair[1].as_string_lossy().unwrap_or_default(),
                            });
                        }
                    }
                }
            } else {
                let lim_s = lim.to_string();
                let resp = ensure_ok(
                    handle
                        .exec(db, &[b"HSCAN", key_b, b"0", b"COUNT", lim_s.as_bytes()], true)
                        .await?,
                    "HSCAN",
                )?;
                if let RespValue::Array(Some(mut parts)) = resp {
                    if let Some(RespValue::Array(Some(arr))) = parts.pop() {
                        for pair in arr.chunks(2) {
                            if pair.len() == 2 {
                                entries.push(RedisHashField {
                                    field: pair[0].as_string_lossy().unwrap_or_default(),
                                    value: pair[1].as_string_lossy().unwrap_or_default(),
                                });
                            }
                        }
                    }
                }
            }
            RedisKeyValue::Hash { entries, total }
        }
        "list" => {
            let total = handle
                .exec(db, &[b"LLEN", key_b], true)
                .await
                .ok()
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as u64;
            let stop = (lim.saturating_sub(1)).to_string();
            let resp = ensure_ok(
                handle
                    .exec(db, &[b"LRANGE", key_b, b"0", stop.as_bytes()], true)
                    .await?,
                "LRANGE",
            )?;
            let items = match resp {
                RespValue::Array(Some(arr)) => arr
                    .into_iter()
                    .map(|v| v.as_string_lossy().unwrap_or_default())
                    .collect(),
                _ => Vec::new(),
            };
            RedisKeyValue::List { items, total }
        }
        "set" => {
            let total = handle
                .exec(db, &[b"SCARD", key_b], true)
                .await
                .ok()
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as u64;
            let mut members = Vec::new();
            if total <= lim as u64 {
                let resp = ensure_ok(handle.exec(db, &[b"SMEMBERS", key_b], true).await?, "SMEMBERS")?;
                if let RespValue::Array(Some(arr)) = resp {
                    members = arr
                        .into_iter()
                        .map(|v| v.as_string_lossy().unwrap_or_default())
                        .collect();
                }
            } else {
                let lim_s = lim.to_string();
                let resp = ensure_ok(
                    handle
                        .exec(db, &[b"SSCAN", key_b, b"0", b"COUNT", lim_s.as_bytes()], true)
                        .await?,
                    "SSCAN",
                )?;
                if let RespValue::Array(Some(mut parts)) = resp {
                    if let Some(RespValue::Array(Some(arr))) = parts.pop() {
                        members = arr
                            .into_iter()
                            .map(|v| v.as_string_lossy().unwrap_or_default())
                            .collect();
                    }
                }
            }
            RedisKeyValue::Set { members, total }
        }
        "zset" => {
            let total = handle
                .exec(db, &[b"ZCARD", key_b], true)
                .await
                .ok()
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as u64;
            let stop = (lim.saturating_sub(1)).to_string();
            let resp = ensure_ok(
                handle
                    .exec(
                        db,
                        &[b"ZRANGE", key_b, b"0", stop.as_bytes(), b"WITHSCORES"],
                        true,
                    )
                    .await?,
                "ZRANGE",
            )?;
            let mut members = Vec::new();
            if let RespValue::Array(Some(arr)) = resp {
                for pair in arr.chunks(2) {
                    if pair.len() == 2 {
                        let member = pair[0].as_string_lossy().unwrap_or_default();
                        let score = pair[1]
                            .as_string_lossy()
                            .and_then(|s| s.parse::<f64>().ok())
                            .unwrap_or(0.0);
                        members.push(RedisZSetMember { member, score });
                    }
                }
            }
            RedisKeyValue::ZSet { members, total }
        }
        "stream" => {
            let total = handle
                .exec(db, &[b"XLEN", key_b], true)
                .await
                .ok()
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as u64;
            let lim_s = lim.to_string();
            let resp = ensure_ok(
                handle
                    .exec(
                        db,
                        &[b"XRANGE", key_b, b"-", b"+", b"COUNT", lim_s.as_bytes()],
                        true,
                    )
                    .await?,
                "XRANGE",
            )?;
            let mut entries = Vec::new();
            if let RespValue::Array(Some(arr)) = resp {
                for entry in arr {
                    if let RespValue::Array(Some(mut parts)) = entry {
                        if parts.len() == 2 {
                            let fv = parts.pop().unwrap();
                            let id = parts.pop().unwrap().as_string_lossy().unwrap_or_default();
                            let mut fields = Vec::new();
                            if let RespValue::Array(Some(pairs)) = fv {
                                for pair in pairs.chunks(2) {
                                    if pair.len() == 2 {
                                        fields.push(RedisHashField {
                                            field: pair[0].as_string_lossy().unwrap_or_default(),
                                            value: pair[1].as_string_lossy().unwrap_or_default(),
                                        });
                                    }
                                }
                            }
                            entries.push(RedisStreamEntry { id, fields });
                        }
                    }
                }
            }
            RedisKeyValue::Stream { entries, total }
        }
        other => RedisKeyValue::Unsupported {
            raw_type: other.to_string(),
        },
    };

    Ok(RedisKeyDetail {
        key: key.to_string(),
        key_type,
        ttl,
        encoding,
        memory_bytes,
        value,
    })
}

fn require_writable(read_only: bool) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Connection is read-only; Redis write operation blocked".into(),
        ));
    }
    Ok(())
}

pub async fn set_string_key(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    key: &str,
    value: &str,
    ttl_secs: Option<i64>,
) -> Result<(), AppError> {
    require_writable(read_only)?;
    let resp = match ttl_secs {
        Some(t) if t > 0 => {
            let t_s = t.to_string();
            handle
                .exec(
                    db,
                    &[b"SET", key.as_bytes(), value.as_bytes(), b"EX", t_s.as_bytes()],
                    false,
                )
                .await?
        }
        Some(-1) => {
            handle
                .exec(db, &[b"SET", key.as_bytes(), value.as_bytes()], false)
                .await?
        }
        None => {
            // Preserve existing TTL when editing value inline.
            match handle
                .exec(
                    db,
                    &[b"SET", key.as_bytes(), value.as_bytes(), b"KEEPTTL"],
                    false,
                )
                .await?
            {
                RespValue::Error(msg) if msg.to_ascii_lowercase().contains("syntax") => {
                    handle
                        .exec(db, &[b"SET", key.as_bytes(), value.as_bytes()], false)
                        .await?
                }
                other => other,
            }
        }
        Some(_) => {
            handle
                .exec(db, &[b"SET", key.as_bytes(), value.as_bytes()], false)
                .await?
        }
    };
    ensure_ok(resp, "SET")?;
    Ok(())
}

pub async fn create_key(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    input: &RedisCreateKeyInput,
) -> Result<(), AppError> {
    require_writable(read_only)?;
    let key = input.key.trim();
    if key.is_empty() {
        return Err(AppError::InvalidInput("Redis key name cannot be empty".into()));
    }
    let val = input.string_value.as_deref().unwrap_or("");
    let resp = match input.key_type.trim().to_ascii_lowercase().as_str() {
        "string" => {
            handle
                .exec(db, &[b"SET", key.as_bytes(), val.as_bytes()], false)
                .await?
        }
        "hash" => {
            let field = input.field.as_deref().unwrap_or("field1");
            handle
                .exec(
                    db,
                    &[b"HSET", key.as_bytes(), field.as_bytes(), val.as_bytes()],
                    false,
                )
                .await?
        }
        "list" => {
            handle
                .exec(db, &[b"RPUSH", key.as_bytes(), val.as_bytes()], false)
                .await?
        }
        "set" => {
            handle
                .exec(db, &[b"SADD", key.as_bytes(), val.as_bytes()], false)
                .await?
        }
        "zset" => {
            let score_s = input.score.unwrap_or(0.0).to_string();
            handle
                .exec(
                    db,
                    &[b"ZADD", key.as_bytes(), score_s.as_bytes(), val.as_bytes()],
                    false,
                )
                .await?
        }
        "stream" => {
            let field = input.field.as_deref().unwrap_or("message");
            handle
                .exec(
                    db,
                    &[b"XADD", key.as_bytes(), b"*", field.as_bytes(), val.as_bytes()],
                    false,
                )
                .await?
        }
        other => {
            return Err(AppError::InvalidInput(format!(
                "Unsupported Redis key type: {other}"
            )));
        }
    };
    ensure_ok(resp, "CREATE")?;

    if let Some(ttl) = input.ttl_secs {
        if ttl > 0 {
            update_ttl(handle, read_only, db, key, ttl).await?;
        }
    }
    Ok(())
}

pub async fn delete_keys(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    keys: &[String],
) -> Result<u64, AppError> {
    require_writable(read_only)?;
    if keys.is_empty() {
        return Ok(0);
    }
    let mut args: Vec<&[u8]> = Vec::with_capacity(keys.len() + 1);
    args.push(b"DEL");
    for k in keys {
        args.push(k.as_bytes());
    }
    let resp = ensure_ok(handle.exec(db, &args, false).await?, "DEL")?;
    Ok(resp.as_i64().unwrap_or(0).max(0) as u64)
}

pub async fn rename_key(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    old_key: &str,
    new_key: &str,
) -> Result<(), AppError> {
    require_writable(read_only)?;
    if new_key.trim().is_empty() {
        return Err(AppError::InvalidInput("New key name cannot be empty".into()));
    }
    let resp = ensure_ok(
        handle
            .exec(db, &[b"RENAME", old_key.as_bytes(), new_key.as_bytes()], false)
            .await?,
        "RENAME",
    )?;
    let _ = resp;
    Ok(())
}

pub async fn update_ttl(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    key: &str,
    ttl_secs: i64,
) -> Result<(), AppError> {
    require_writable(read_only)?;
    let resp = if ttl_secs < 0 {
        handle.exec(db, &[b"PERSIST", key.as_bytes()], false).await?
    } else {
        let t_s = ttl_secs.to_string();
        handle
            .exec(db, &[b"EXPIRE", key.as_bytes(), t_s.as_bytes()], false)
            .await?
    };
    ensure_ok(resp, "TTL")?;
    Ok(())
}

pub async fn mutate_collection(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    key: &str,
    mutation: &RedisCollectionMutation,
) -> Result<(), AppError> {
    require_writable(read_only)?;
    let k = key.as_bytes();
    let resp = match mutation {
        RedisCollectionMutation::HashSet { field, value } => {
            handle
                .exec(db, &[b"HSET", k, field.as_bytes(), value.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::HashDelete { field } => {
            handle
                .exec(db, &[b"HDEL", k, field.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::ListPush { value, left } => {
            let cmd = if *left { b"LPUSH".as_slice() } else { b"RPUSH".as_slice() };
            handle.exec(db, &[cmd, k, value.as_bytes()], false).await?
        }
        RedisCollectionMutation::ListSet { index, value } => {
            let idx_s = index.to_string();
            handle
                .exec(db, &[b"LSET", k, idx_s.as_bytes(), value.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::ListRemove { value } => {
            handle
                .exec(db, &[b"LREM", k, b"1", value.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::SetAdd { member } => {
            handle
                .exec(db, &[b"SADD", k, member.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::SetRemove { member } => {
            handle
                .exec(db, &[b"SREM", k, member.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::ZSetAdd { member, score } => {
            let score_s = score.to_string();
            handle
                .exec(db, &[b"ZADD", k, score_s.as_bytes(), member.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::ZSetRemove { member } => {
            handle
                .exec(db, &[b"ZREM", k, member.as_bytes()], false)
                .await?
        }
        RedisCollectionMutation::StreamAdd { fields } => {
            if fields.is_empty() {
                return Err(AppError::InvalidInput(
                    "Stream entry requires at least one field".into(),
                ));
            }
            let mut args: Vec<&[u8]> = Vec::with_capacity(3 + fields.len() * 2);
            args.push(b"XADD");
            args.push(k);
            args.push(b"*");
            for f in fields {
                args.push(f.field.as_bytes());
                args.push(f.value.as_bytes());
            }
            handle.exec(db, &args, false).await?
        }
        RedisCollectionMutation::StreamDelete { id } => {
            handle.exec(db, &[b"XDEL", k, id.as_bytes()], false).await?
        }
    };
    ensure_ok(resp, "MUTATE")?;
    Ok(())
}

pub async fn flush_db(handle: &RedisHandle, read_only: bool, db: u32) -> Result<(), AppError> {
    require_writable(read_only)?;
    let resp = handle.exec(db, &[b"FLUSHDB"], false).await?;
    ensure_ok(resp, "FLUSHDB")?;
    Ok(())
}

pub async fn execute_console_command(
    handle: &RedisHandle,
    read_only: bool,
    db: u32,
    command_line: &str,
    confirm_destructive: bool,
) -> Result<RedisCommandOutput, AppError> {
    let args = split_redis_command_line(command_line)?;
    if args.is_empty() {
        return Err(AppError::InvalidInput("Redis command is empty".into()));
    }
    if is_streaming_redis_command(&args) {
        return Err(AppError::InvalidInput(
            "Streaming/pub-sub commands are not supported in single-command console".into(),
        ));
    }
    let is_ro = is_read_only_redis_command(&args);
    if read_only && !is_ro {
        return Err(AppError::InvalidInput(
            "Connection is read-only; mutating Redis command blocked".into(),
        ));
    }
    if let Some(reason) = is_destructive_redis_command(&args) {
        if !confirm_destructive {
            return Err(AppError::InvalidInput(format!(
                "DESTRUCTIVE_REDIS_COMMAND:{reason}"
            )));
        }
    }

    let started = Instant::now();
    let refs: Vec<&[u8]> = args.iter().map(|v| v.as_slice()).collect();
    let resp = handle.exec(db, &refs, is_ro).await?;
    Ok(RedisCommandOutput {
        command: command_line.trim().to_string(),
        result_type: resp.type_name().to_string(),
        formatted: resp.format_cli(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn get_server_info(handle: &RedisHandle) -> Result<RedisServerInfo, AppError> {
    let resp = ensure_ok(handle.exec(handle.default_db, &[b"INFO"], true).await?, "INFO")?;
    let raw = match resp {
        RespValue::Bulk(Some(b)) => String::from_utf8_lossy(&b).into_owned(),
        other => other.as_string_lossy().unwrap_or_default(),
    };
    let raw_sections = parse_info_sections(&raw);

    let find = |section: &str, key: &str| -> Option<String> {
        raw_sections
            .get(section)
            .and_then(|pairs| pairs.iter().find(|(k, _)| k == key))
            .map(|(_, v)| v.clone())
    };

    let databases = list_redis_databases(handle).await.unwrap_or_default();

    Ok(RedisServerInfo {
        version: find("Server", "valkey_version")
            .or_else(|| find("Server", "redis_version"))
            .unwrap_or_else(|| "unknown".into()),
        mode: find("Server", "redis_mode").unwrap_or_else(|| "standalone".into()),
        os: find("Server", "os").unwrap_or_default(),
        uptime_secs: find("Server", "uptime_in_seconds")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        connected_clients: find("Clients", "connected_clients")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        used_memory_human: find("Memory", "used_memory_human").unwrap_or_else(|| "0B".into()),
        used_memory_peak_human: find("Memory", "used_memory_peak_human")
            .unwrap_or_else(|| "0B".into()),
        total_commands_processed: find("Stats", "total_commands_processed")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        instantaneous_ops_per_sec: find("Stats", "instantaneous_ops_per_sec")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        role: find("Replication", "role").unwrap_or_else(|| "master".into()),
        databases,
        raw_sections,
    })
}

pub async fn list_processlist(handle: &RedisHandle) -> Result<Vec<ProcessInfo>, AppError> {
    let resp = ensure_ok(
        handle.exec(handle.default_db, &[b"CLIENT", b"LIST"], true).await?,
        "CLIENT LIST",
    )?;
    let raw = resp.as_string_lossy().unwrap_or_default();
    Ok(parse_client_list(&raw))
}

pub async fn kill_session(
    handle: &RedisHandle,
    read_only: bool,
    process_id: u64,
) -> Result<(), AppError> {
    require_writable(read_only)?;
    let id_s = process_id.to_string();
    ensure_ok(
        handle
            .exec(
                handle.default_db,
                &[b"CLIENT", b"KILL", b"ID", id_s.as_bytes()],
                false,
            )
            .await?,
        "CLIENT KILL",
    )?;
    Ok(())
}

/// Reads Redis `SLOWLOG GET <limit>` entries as `(duration_us, timestamp_secs, command_summary)`.
pub(crate) async fn get_slowlog(
    handle: &RedisHandle,
    limit: usize,
) -> Result<Vec<(u64, u64, String)>, AppError> {
    let lim = limit.clamp(1, 200).to_string();
    let resp = ensure_ok(
        handle
            .exec(handle.default_db, &[b"SLOWLOG", b"GET", lim.as_bytes()], true)
            .await?,
        "SLOWLOG GET",
    )?;
    let RespValue::Array(Some(items)) = resp else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for entry in items {
        let RespValue::Array(Some(fields)) = entry else {
            continue;
        };
        let ts = fields
            .get(1)
            .and_then(|v| match v {
                RespValue::Integer(n) if *n >= 0 => Some(*n as u64),
                _ => None,
            })
            .unwrap_or(0);
        let duration_us = fields
            .get(2)
            .and_then(|v| match v {
                RespValue::Integer(n) if *n >= 0 => Some(*n as u64),
                _ => None,
            })
            .unwrap_or(0);
        let cmd = match fields.get(3) {
            Some(RespValue::Array(Some(parts))) => parts
                .iter()
                .filter_map(|p| p.as_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            _ => String::new(),
        };
        if !cmd.is_empty() {
            out.push((duration_us, ts, cmd));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ConnectionOptions, DbType};

    #[tokio::test]
    async fn resp2_encode_and_decode_round_trip() {
        let cmd = encode_command(&[b"SET", b"foo", b"bar\r\nbaz"]);
        assert_eq!(cmd, b"*3\r\n$3\r\nSET\r\n$3\r\nfoo\r\n$8\r\nbar\r\nbaz\r\n");

        let wire = b"+OK\r\n-ERR bad\r\n:42\r\n$-1\r\n$5\r\nhello\r\n*2\r\n$2\r\nhi\r\n:7\r\n*-1\r\n";
        let mut reader = BufReader::new(&wire[..]);
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::SimpleString("OK".into())
        );
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::Error("ERR bad".into())
        );
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::Integer(42)
        );
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::Bulk(None)
        );
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::Bulk(Some(b"hello".to_vec()))
        );
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::Array(Some(vec![
                RespValue::Bulk(Some(b"hi".to_vec())),
                RespValue::Integer(7),
            ]))
        );
        assert_eq!(
            read_resp_value(&mut reader).await.unwrap(),
            RespValue::Array(None)
        );
    }

    #[test]
    fn splits_redis_command_line_with_quotes_and_escapes() {
        let args = split_redis_command_line(r#"SET "my key" 'hello\'world' "a\nb\x41""#).unwrap();
        assert_eq!(
            args,
            vec![
                b"SET".to_vec(),
                b"my key".to_vec(),
                b"hello'world".to_vec(),
                b"a\nbA".to_vec()
            ]
        );
        assert!(split_redis_command_line(r#"SET "unclosed"#).is_err());
    }

    #[test]
    fn checks_read_only_and_destructive_redis_commands() {
        assert!(is_read_only_redis_command(&[b"GET".to_vec(), b"k".to_vec()]));
        assert!(is_read_only_redis_command(&[
            b"CLIENT".to_vec(),
            b"LIST".to_vec()
        ]));
        assert!(!is_read_only_redis_command(&[
            b"CLIENT".to_vec(),
            b"KILL".to_vec()
        ]));
        assert!(!is_read_only_redis_command(&[b"SET".to_vec(), b"k".to_vec()]));
        assert!(!is_read_only_redis_command(&[
            b"CONFIG".to_vec(),
            b"SET".to_vec()
        ]));

        assert_eq!(
            is_destructive_redis_command(&[b"FLUSHALL".to_vec()]),
            Some("flush_all")
        );
        assert_eq!(
            is_destructive_redis_command(&[b"DEL".to_vec(), b"a".to_vec()]),
            Some("delete_keys")
        );
        assert_eq!(
            is_destructive_redis_command(&[b"DEBUG".to_vec(), b"SEGFAULT".to_vec()]),
            Some("debug")
        );
        assert_eq!(
            is_destructive_redis_command(&[b"SLAVEOF".to_vec(), b"NO".to_vec(), b"ONE".to_vec()]),
            Some("replication_change")
        );
        assert_eq!(
            is_destructive_redis_command(&[b"REPLICAOF".to_vec(), b"NO".to_vec(), b"ONE".to_vec()]),
            Some("replication_change")
        );
        assert_eq!(
            is_destructive_redis_command(&[b"GET".to_vec(), b"a".to_vec()]),
            None
        );

        assert!(is_streaming_redis_command(&[b"SUBSCRIBE".to_vec(), b"ch".to_vec()]));
        assert!(is_streaming_redis_command(&[b"psubscribe".to_vec(), b"*".to_vec()]));
        assert!(is_streaming_redis_command(&[b"SSUBSCRIBE".to_vec(), b"ch".to_vec()]));
        assert!(is_streaming_redis_command(&[b"MONITOR".to_vec()]));
        assert!(is_streaming_redis_command(&[b"SYNC".to_vec()]));
        assert!(is_streaming_redis_command(&[b"PSYNC".to_vec()]));
        assert!(!is_streaming_redis_command(&[b"GET".to_vec(), b"k".to_vec()]));
    }

    #[test]
    fn parses_info_keyspace_and_client_list() {
        let ks = "# Keyspace\r\ndb0:keys=12,expires=3,avg_ttl=5000\r\ndb2:keys=7,expires=0\r\n";
        let dbs = parse_info_keyspace(ks, 4);
        assert_eq!(dbs.len(), 4);
        assert_eq!(dbs[0].keys, 12);
        assert_eq!(dbs[1].keys, 0);
        assert_eq!(dbs[2].keys, 7);

        let cl = "id=9 addr=127.0.0.1:51234 fd=8 name= age=10 idle=2 flags=N db=0 cmd=info user=default\n";
        let procs = parse_client_list(cl);
        assert_eq!(procs.len(), 1);
        assert_eq!(procs[0].id, 9);
        assert_eq!(procs[0].db.as_deref(), Some("db0"));
        assert_eq!(procs[0].command, "info");
    }

    #[tokio::test]
    #[ignore]
    async fn live_redis_e2e_suite() {
        let host = std::env::var("DBCAT_REDIS_HOST").expect("DBCAT_REDIS_HOST not set");
        let port: u16 = std::env::var("DBCAT_REDIS_PORT")
            .unwrap_or_else(|_| "6379".into())
            .parse()
            .expect("invalid DBCAT_REDIS_PORT");
        let user = std::env::var("DBCAT_REDIS_USER").unwrap_or_default();
        let pass = std::env::var("DBCAT_REDIS_PASS").ok();

        let cfg = ConnectionConfig {
            id: "redis-e2e".into(),
            db_type: DbType::Redis,
            host,
            port,
            username: user,
            password: pass,
            ssh_secret: None,
            proxy_password: None,
            database: Some("0".into()),
            read_only: false,
            options: ConnectionOptions::default(),
        };

        let ping = ping_config(&cfg).await.expect("ping_config failed");
        println!("Redis ping OK: {} ({}ms)", ping.server_version, ping.latency_ms);

        let (handle, _) = connect(&cfg, None).await.expect("connect failed");
        let prefix = format!("_dbcat_e2e_{}:", uuid::Uuid::new_v4().simple());
        let k_str = format!("{prefix}str");
        let k_str_renamed = format!("{prefix}str2");
        let k_hash = format!("{prefix}hash");
        let k_list = format!("{prefix}list");
        let k_set = format!("{prefix}set");
        let k_zset = format!("{prefix}zset");
        let k_stream = format!("{prefix}stream");
        let all_keys = vec![
            k_str.clone(),
            k_str_renamed.clone(),
            k_hash.clone(),
            k_list.clone(),
            k_set.clone(),
            k_zset.clone(),
            k_stream.clone(),
        ];

        let test_res = async {
            let info = get_server_info(&handle).await.unwrap();
            assert!(!info.version.is_empty());
            assert!(!info.databases.is_empty());

            // String create / read / edit / TTL / persist / rename
            create_key(
                &handle,
                false,
                0,
                &RedisCreateKeyInput {
                    key: k_str.clone(),
                    key_type: "string".into(),
                    string_value: Some(r#"{"hello":"dbcat"}"#.into()),
                    field: None,
                    score: None,
                    ttl_secs: Some(120),
                },
            )
            .await
            .unwrap();
            let d_str = get_key_detail(&handle, 0, &k_str, None).await.unwrap();
            assert_eq!(d_str.key_type, "string");
            assert!(d_str.ttl > 0 && d_str.ttl <= 120);

            update_ttl(&handle, false, 0, &k_str, -1).await.unwrap();
            let d_persist = get_key_detail(&handle, 0, &k_str, None).await.unwrap();
            assert_eq!(d_persist.ttl, -1);

            set_string_key(&handle, false, 0, &k_str, "updated", None)
                .await
                .unwrap();
            rename_key(&handle, false, 0, &k_str, &k_str_renamed)
                .await
                .unwrap();

            // Hash
            create_key(
                &handle,
                false,
                0,
                &RedisCreateKeyInput {
                    key: k_hash.clone(),
                    key_type: "hash".into(),
                    string_value: Some("v1".into()),
                    field: Some("f1".into()),
                    score: None,
                    ttl_secs: None,
                },
            )
            .await
            .unwrap();
            mutate_collection(
                &handle,
                false,
                0,
                &k_hash,
                &RedisCollectionMutation::HashSet {
                    field: "f2".into(),
                    value: "v2".into(),
                },
            )
            .await
            .unwrap();
            let d_hash = get_key_detail(&handle, 0, &k_hash, None).await.unwrap();
            assert_eq!(d_hash.key_type, "hash");

            // List
            create_key(
                &handle,
                false,
                0,
                &RedisCreateKeyInput {
                    key: k_list.clone(),
                    key_type: "list".into(),
                    string_value: Some("a".into()),
                    field: None,
                    score: None,
                    ttl_secs: None,
                },
            )
            .await
            .unwrap();
            mutate_collection(
                &handle,
                false,
                0,
                &k_list,
                &RedisCollectionMutation::ListPush {
                    value: "b".into(),
                    left: false,
                },
            )
            .await
            .unwrap();
            let d_list = get_key_detail(&handle, 0, &k_list, None).await.unwrap();
            assert_eq!(d_list.key_type, "list");

            // Set
            create_key(
                &handle,
                false,
                0,
                &RedisCreateKeyInput {
                    key: k_set.clone(),
                    key_type: "set".into(),
                    string_value: Some("m1".into()),
                    field: None,
                    score: None,
                    ttl_secs: None,
                },
            )
            .await
            .unwrap();
            let d_set = get_key_detail(&handle, 0, &k_set, None).await.unwrap();
            assert_eq!(d_set.key_type, "set");

            // ZSet
            create_key(
                &handle,
                false,
                0,
                &RedisCreateKeyInput {
                    key: k_zset.clone(),
                    key_type: "zset".into(),
                    string_value: Some("alice".into()),
                    field: None,
                    score: Some(9.5),
                    ttl_secs: None,
                },
            )
            .await
            .unwrap();
            let d_zset = get_key_detail(&handle, 0, &k_zset, None).await.unwrap();
            assert_eq!(d_zset.key_type, "zset");

            // Stream
            create_key(
                &handle,
                false,
                0,
                &RedisCreateKeyInput {
                    key: k_stream.clone(),
                    key_type: "stream".into(),
                    string_value: Some("evt1".into()),
                    field: Some("msg".into()),
                    score: None,
                    ttl_secs: None,
                },
            )
            .await
            .unwrap();
            let d_stream = get_key_detail(&handle, 0, &k_stream, None).await.unwrap();
            assert_eq!(d_stream.key_type, "stream");

            // SCAN with pattern & type filter
            let mut cursor = "0".to_string();
            let mut found = Vec::new();
            for _ in 0..20 {
                let res = scan_keys(&handle, 0, &cursor, &format!("{prefix}*"), 100, None)
                    .await
                    .unwrap();
                found.extend(res.keys);
                cursor = res.cursor;
                if cursor == "0" {
                    break;
                }
            }
            assert!(found.len() >= 6, "expected 6 keys, found {}", found.len());

            let out = execute_console_command(&handle, false, 0, "PING hello", false)
                .await
                .unwrap();
            assert_eq!(out.formatted, "hello");

            // Read-only & destructive guards
            assert!(
                execute_console_command(&handle, true, 0, &format!("SET {k_str} x"), false)
                    .await
                    .is_err()
            );
            assert!(
                execute_console_command(&handle, false, 0, "FLUSHDB", false)
                    .await
                    .is_err()
            );

            // CLIENT LIST
            let procs = list_processlist(&handle).await.unwrap();
            assert!(!procs.is_empty());
        }
        .await;

        let _ = delete_keys(&handle, false, 0, &all_keys).await;
        handle.disconnect().await;
        test_res
    }
}
