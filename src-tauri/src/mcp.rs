use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex, RwLock, Semaphore};
use uuid::Uuid;
use zeroize::Zeroize;

use crate::crypto::LocalVault;
use crate::driver::clickhouse;
use crate::driver::mongo;
use crate::driver::mssql;
use crate::driver::er_diagram;
use crate::driver::manager::{ActiveConnection, ConnectionManager, DriverBackend};
use crate::driver::mysql;
use crate::driver::postgres;
use crate::driver::redis;
use crate::driver::schema_diff::{self, SchemaDiffOptions, SchemaEndpoint};
use crate::driver::sql_split::{
    analyze_destructive_statements_with_opts, split_sql_statements_with_lex, SqlLexOptions,
};
use crate::driver::sqlite;
use crate::driver::{ConnectionConfig, ConnectionOptions, DbType};
use crate::error::AppError;
use crate::storage::LocalStorage;

pub const SETTING_MCP_CONFIG: &str = "mcp.config";
pub const SETTING_MCP_TOKEN_ENC: &str = "mcp.token_enc";
pub const SETTING_MCP_OAUTH_GRANTS_ENC: &str = "mcp.oauth_grants_enc";

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_CHUNK_HEADER_BYTES: usize = 128;
const MAX_CONCURRENT_CONNS: usize = 64;
const MAX_AUDIT_LOGS: usize = 100;
const MAX_OAUTH_CLIENTS: usize = 64;
const MAX_PENDING_CONSENTS: usize = 32;
const MAX_PENDING_CODES: usize = 32;
const CONSENT_TTL: Duration = Duration::from_secs(300);
const AUTH_CODE_TTL: Duration = Duration::from_secs(60);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const TOTAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

const ALLOWED_CUSTOM_SCHEMES: &[&str] = &[
    "cursor://",
    "vscode://",
    "vscode-insiders://",
    "claude://",
    "antigravity://",
    "windsurf://",
    "zed://",
    "raycast://",
    "mcp://",
];

// ---------- Pure-Rust SHA-256 (FIPS 180-4) for PKCE S256 ----------

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in msg.as_chunks::<64>().0 {
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn pkce_s256(verifier: &str) -> String {
    let digest = sha256(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

// ---------- URL / Form / HTML Helpers ----------

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn parse_form_pairs(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in input.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn append_query_params(base_uri: &str, params: &[(&str, &str)]) -> String {
    let sep = if base_uri.contains('?') { '&' } else { '?' };
    let encoded: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect();
    format!("{base_uri}{sep}{}", encoded.join("&"))
}

pub fn is_allowed_redirect_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed.contains('#')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("http://") {
        let authority = rest.split(['/', '?']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return false;
        }
        let (host_only, port_opt) = if authority.starts_with('[') {
            let Some(i) = authority.find(']') else {
                return false;
            };
            let h = &authority[..=i];
            let tail = &authority[i + 1..];
            if tail.is_empty() {
                (h, None)
            } else if let Some(p) = tail.strip_prefix(':') {
                (h, Some(p))
            } else {
                return false;
            }
        } else if let Some((h, p)) = authority.split_once(':') {
            if p.contains(':') {
                return false;
            }
            (h, Some(p))
        } else {
            (authority, None)
        };
        if let Some(p_str) = port_opt {
            if p_str.parse::<u16>().map_or(true, |p| p == 0) {
                return false;
            }
        }
        return matches!(host_only, "127.0.0.1" | "localhost" | "[::1]");
    }
    ALLOWED_CUSTOM_SCHEMES.iter().any(|s| lower.starts_with(s))
}

fn is_valid_pkce_challenge(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_valid_pkce_verifier(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

fn is_valid_loopback_origin(origin: &str, bound_port: u16) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    lower == format!("http://127.0.0.1:{bound_port}")
        || lower == format!("http://localhost:{bound_port}")
        || lower == format!("http://[::1]:{bound_port}")
}

// ---------- Config / Status / Audit / OAuth Types ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub read_only: bool,
    #[serde(default = "default_max_rows")]
    pub max_rows: usize,
    #[serde(default)]
    pub allowed_connection_ids: Vec<String>,
}

fn default_mcp_port() -> u16 {
    34215
}

fn default_true() -> bool {
    true
}

fn default_max_rows() -> usize {
    200
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            port: default_mcp_port(),
            auto_start: false,
            read_only: true,
            max_rows: default_max_rows(),
            allowed_connection_ids: Vec::new(),
        }
    }
}

impl McpConfig {
    pub fn validate(&self) -> Result<(), AppError> {
        if self.port < 1024 {
            return Err(AppError::InvalidInput(
                "MCP port must be between 1024 and 65535".into(),
            ));
        }
        if self.max_rows == 0 || self.max_rows > 2000 {
            return Err(AppError::InvalidInput(
                "MCP max_rows must be between 1 and 2000".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpStatus {
    pub running: bool,
    pub endpoint_url: String,
    pub config: McpConfig,
    pub has_token: bool,
    pub token_preview: String,
    #[serde(default)]
    pub oauth_pairing_code: Option<String>,
    pub request_count: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpAuditEntry {
    pub id: u64,
    pub timestamp: String,
    pub method: String,
    pub tool: Option<String>,
    pub connection_id: Option<String>,
    pub summary: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct OAuthClient {
    client_name: String,
    redirect_uris: Vec<String>,
    created_at: Instant,
}

#[derive(Debug, Clone)]
struct PendingConsent {
    csrf_token: String,
    client_id: String,
    client_name: String,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct PendingAuthCode {
    client_id: String,
    client_name: String,
    redirect_uri: String,
    code_challenge: String,
    read_only: bool,
    expires_at: Instant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredOAuthGrant {
    id: String,
    client_id: String,
    client_name: String,
    token: String,
    read_only: bool,
    created_at: String,
    last_used_at: Option<String>,
}

impl Drop for StoredOAuthGrant {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpOAuthGrantSummary {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub read_only: bool,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

struct AuthContext {
    read_only_override: bool,
    client_label: String,
}

struct RunningServer {
    bound_port: u16,
    shutdown_tx: watch::Sender<bool>,
    join_handle: tokio::task::JoinHandle<()>,
}

struct McpInner {
    vault: Arc<LocalVault>,
    storage: Arc<LocalStorage>,
    connections: ConnectionManager,
    running: Mutex<Option<RunningServer>>,
    config_cache: RwLock<McpConfig>,
    token_cache: RwLock<Option<String>>,
    oauth_grants_lock: std::sync::Mutex<()>,
    oauth_grants_cache: RwLock<Option<Vec<StoredOAuthGrant>>>,
    oauth_pairing_code: RwLock<Option<String>>,
    last_error: RwLock<Option<String>>,
    audit_logs: Mutex<VecDeque<McpAuditEntry>>,
    oauth_clients: Mutex<HashMap<String, OAuthClient>>,
    pending_consents: Mutex<HashMap<String, PendingConsent>>,
    pending_codes: Mutex<HashMap<String, PendingAuthCode>>,
    request_count: AtomicU64,
    audit_seq: AtomicU64,
}

#[derive(Clone)]
pub struct McpServerManager {
    inner: Arc<McpInner>,
}

fn generate_token() -> String {
    format!("dbcat_{}", Uuid::new_v4().simple())
}

fn generate_oauth_token() -> String {
    format!(
        "dbcat_oa_{}{}",
        Uuid::new_v4().simple(),
        &Uuid::new_v4().simple().to_string()[..12]
    )
}

fn mask_token(token: &str) -> String {
    if token.len() <= 14 {
        return "••••••".to_string();
    }
    format!("{}••••{}", &token[..10], &token[token.len() - 4..])
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn generate_pairing_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let bytes = Uuid::new_v4().into_bytes();
    bytes[..8]
        .iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

fn is_valid_loopback_host(host_header: &str) -> bool {
    let trimmed = host_header.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.contains('/') || trimmed.contains('\\') {
        return false;
    }
    let (host_only, port_opt) = if trimmed.starts_with('[') {
        let Some(i) = trimmed.find(']') else {
            return false;
        };
        let h = &trimmed[..=i];
        let tail = &trimmed[i + 1..];
        if tail.is_empty() {
            (h, None)
        } else if let Some(p) = tail.strip_prefix(':') {
            (h, Some(p))
        } else {
            return false;
        }
    } else if let Some((h, p)) = trimmed.split_once(':') {
        if p.contains(':') {
            return false;
        }
        (h, Some(p))
    } else {
        (trimmed.as_str(), None)
    };
    if let Some(p_str) = port_opt {
        if p_str.parse::<u16>().map_or(true, |p| p == 0) {
            return false;
        }
    }
    matches!(host_only, "127.0.0.1" | "localhost" | "[::1]")
}

fn load_config_from_storage(storage: &LocalStorage) -> McpConfig {
    let Ok(settings) = storage.get_all_settings() else {
        return McpConfig::default();
    };
    settings
        .get(SETTING_MCP_CONFIG)
        .and_then(|raw| serde_json::from_str::<McpConfig>(raw).ok())
        .map(|mut cfg| {
            if cfg.port < 1024 {
                cfg.port = default_mcp_port();
            }
            cfg.max_rows = cfg.max_rows.clamp(1, 2000);
            cfg
        })
        .unwrap_or_default()
}

impl McpServerManager {
    pub fn new(
        vault: Arc<LocalVault>,
        storage: Arc<LocalStorage>,
        connections: ConnectionManager,
    ) -> Self {
        let initial_cfg = load_config_from_storage(&storage);
        Self {
            inner: Arc::new(McpInner {
                vault,
                storage,
                connections,
                running: Mutex::new(None),
                config_cache: RwLock::new(initial_cfg),
                token_cache: RwLock::new(None),
                oauth_grants_lock: std::sync::Mutex::new(()),
                oauth_grants_cache: RwLock::new(None),
                oauth_pairing_code: RwLock::new(None),
                last_error: RwLock::new(None),
                audit_logs: Mutex::new(VecDeque::with_capacity(MAX_AUDIT_LOGS)),
                oauth_clients: Mutex::new(HashMap::new()),
                pending_consents: Mutex::new(HashMap::new()),
                pending_codes: Mutex::new(HashMap::new()),
                request_count: AtomicU64::new(0),
                audit_seq: AtomicU64::new(1),
            }),
        }
    }

    pub fn get_saved_config(&self) -> McpConfig {
        load_config_from_storage(&self.inner.storage)
    }

    pub async fn reload_config(&self) {
        let latest = load_config_from_storage(&self.inner.storage);
        *self.inner.config_cache.write().await = latest;
    }

    pub fn ensure_token(&self) -> Result<String, AppError> {
        if self.inner.vault.status().is_locked {
            return Err(AppError::Crypto("Vault is locked".into()));
        }
        if let Ok(guard) = self.inner.token_cache.try_read() {
            if let Some(ref cached) = *guard {
                if !cached.is_empty() {
                    return Ok(cached.clone());
                }
            }
        }
        if let Some(enc) = self.inner.storage.get_setting(SETTING_MCP_TOKEN_ENC)? {
            if let Ok(tok) = self.inner.vault.decrypt_secret(&enc) {
                if !tok.is_empty() {
                    if let Ok(mut guard) = self.inner.token_cache.try_write() {
                        *guard = Some(tok.clone());
                    }
                    return Ok(tok);
                }
            }
        }
        let token = generate_token();
        let enc = self.inner.vault.encrypt_secret(&token)?;
        self.inner.storage.set_setting(SETTING_MCP_TOKEN_ENC, &enc)?;
        if let Ok(mut guard) = self.inner.token_cache.try_write() {
            *guard = Some(token.clone());
        }
        Ok(token)
    }

    pub fn rotate_token(&self) -> Result<String, AppError> {
        if self.inner.vault.status().is_locked {
            return Err(AppError::Crypto("Vault is locked".into()));
        }
        let token = generate_token();
        let enc = self.inner.vault.encrypt_secret(&token)?;
        self.inner.storage.set_setting(SETTING_MCP_TOKEN_ENC, &enc)?;
        if let Ok(mut guard) = self.inner.token_cache.try_write() {
            *guard = Some(token.clone());
        }
        Ok(token)
    }

    fn load_oauth_grants_uncached(&self) -> Result<Vec<StoredOAuthGrant>, AppError> {
        if self.inner.vault.status().is_locked {
            return Err(AppError::Crypto("Vault is locked".into()));
        }
        let Some(enc) = self.inner.storage.get_setting(SETTING_MCP_OAUTH_GRANTS_ENC)? else {
            return Ok(Vec::new());
        };
        let mut raw = self.inner.vault.decrypt_secret(&enc)?;
        let parsed = serde_json::from_str::<Vec<StoredOAuthGrant>>(&raw).unwrap_or_default();
        raw.zeroize();
        Ok(parsed)
    }

    fn load_oauth_grants(&self) -> Result<Vec<StoredOAuthGrant>, AppError> {
        if let Ok(guard) = self.inner.oauth_grants_cache.try_read() {
            if let Some(ref cached) = *guard {
                return Ok(cached.clone());
            }
        }
        let loaded = self.load_oauth_grants_uncached()?;
        if let Ok(mut guard) = self.inner.oauth_grants_cache.try_write() {
            *guard = Some(loaded.clone());
        }
        Ok(loaded)
    }

    fn save_oauth_grants(&self, grants: &[StoredOAuthGrant]) -> Result<(), AppError> {
        if self.inner.vault.status().is_locked {
            return Err(AppError::Crypto("Vault is locked".into()));
        }
        let mut raw = serde_json::to_string(grants)
            .map_err(|e| AppError::InvalidInput(format!("Failed to serialize OAuth grants: {e}")))?;
        let enc = self.inner.vault.encrypt_secret(&raw)?;
        raw.zeroize();
        self.inner
            .storage
            .set_setting(SETTING_MCP_OAUTH_GRANTS_ENC, &enc)?;
        if let Ok(mut guard) = self.inner.oauth_grants_cache.try_write() {
            *guard = Some(grants.to_vec());
        }
        Ok(())
    }

    pub fn list_oauth_grants(&self) -> Result<Vec<McpOAuthGrantSummary>, AppError> {
        let grants = self.load_oauth_grants()?;
        Ok(grants
            .iter()
            .map(|g| McpOAuthGrantSummary {
                id: g.id.clone(),
                client_id: g.client_id.clone(),
                client_name: g.client_name.clone(),
                read_only: g.read_only,
                created_at: g.created_at.clone(),
                last_used_at: g.last_used_at.clone(),
            })
            .collect())
    }

    pub fn revoke_oauth_grant(&self, id: &str) -> Result<bool, AppError> {
        let _guard = self
            .inner
            .oauth_grants_lock
            .lock()
            .map_err(|_| AppError::Storage("OAuth grants lock poisoned".into()))?;
        let mut grants = self.load_oauth_grants_uncached()?;
        let before = grants.len();
        grants.retain(|g| g.id != id);
        let removed = grants.len() != before;
        if removed {
            self.save_oauth_grants(&grants)?;
        }
        Ok(removed)
    }

    pub fn revoke_all_oauth_grants(&self) -> Result<(), AppError> {
        let _guard = self
            .inner
            .oauth_grants_lock
            .lock()
            .map_err(|_| AppError::Storage("OAuth grants lock poisoned".into()))?;
        self.save_oauth_grants(&[])
    }

    pub async fn status(&self) -> McpStatus {
        let cfg = self.inner.config_cache.read().await.clone();
        let (running, bound_port) = {
            let guard = self.inner.running.lock().await;
            match guard.as_ref() {
                Some(srv) => (true, srv.bound_port),
                None => (false, cfg.port),
            }
        };
        let (has_token, token_preview) = match self.ensure_token_if_unlocked() {
            Some(mut tok) => {
                let preview = mask_token(&tok);
                tok.zeroize();
                (true, preview)
            }
            None => (false, String::new()),
        };
        let oauth_pairing_code = if running {
            self.inner.oauth_pairing_code.read().await.clone()
        } else {
            None
        };
        McpStatus {
            running,
            endpoint_url: format!("http://127.0.0.1:{bound_port}/mcp"),
            config: cfg,
            has_token,
            token_preview,
            oauth_pairing_code,
            request_count: self.inner.request_count.load(Ordering::Relaxed),
            last_error: self.inner.last_error.read().await.clone(),
        }
    }

    fn ensure_token_if_unlocked(&self) -> Option<String> {
        if self.inner.vault.status().is_locked {
            return None;
        }
        if let Ok(guard) = self.inner.token_cache.try_read() {
            if let Some(ref cached) = *guard {
                return Some(cached.clone());
            }
        }
        let enc = self.inner.storage.get_setting(SETTING_MCP_TOKEN_ENC).ok()??;
        let tok = self.inner.vault.decrypt_secret(&enc).ok()?;
        if let Ok(mut guard) = self.inner.token_cache.try_write() {
            *guard = Some(tok.clone());
        }
        Some(tok)
    }

    pub async fn update_config(&self, next: McpConfig) -> Result<McpStatus, AppError> {
        next.validate()?;
        let json = serde_json::to_string(&next)
            .map_err(|e| AppError::InvalidInput(format!("Invalid MCP config: {e}")))?;
        self.inner.storage.set_setting(SETTING_MCP_CONFIG, &json)?;
        let prev_port = {
            let mut guard = self.inner.config_cache.write().await;
            let p = guard.port;
            *guard = next.clone();
            p
        };
        let is_running = self.inner.running.lock().await.is_some();
        if is_running && prev_port != next.port {
            self.stop().await;
            self.start().await?;
        }
        Ok(self.status().await)
    }

    pub async fn start(&self) -> Result<McpStatus, AppError> {
        let _ = self.ensure_token()?;
        let cfg = self.inner.config_cache.read().await.clone();
        cfg.validate()?;
        self.start_on_port(cfg.port).await?;
        Ok(self.status().await)
    }

    pub(crate) async fn start_on_port(&self, port: u16) -> Result<u16, AppError> {
        let mut guard = self.inner.running.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.bound_port);
        }

        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| AppError::Driver(format!("Failed to bind MCP server on 127.0.0.1:{port}: {e}")))?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| AppError::Driver(format!("Failed to read MCP local address: {e}")))?
            .port();

        *self.inner.last_error.write().await = None;
        *self.inner.oauth_pairing_code.write().await = Some(generate_pairing_code());
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let mgr = self.clone();
        let conn_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));

        let join_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, _addr)) => {
                                let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                                    drop(stream);
                                    continue;
                                };
                                let conn_mgr = mgr.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let _ = handle_http_connection(conn_mgr, bound_port, stream).await;
                                });
                            }
                            Err(e) => {
                                *mgr.inner.last_error.write().await = Some(format!("MCP accept error: {e}"));
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                }
            }
        });

        *guard = Some(RunningServer {
            bound_port,
            shutdown_tx,
            join_handle,
        });
        tracing::info!(port = bound_port, "DbCat local MCP server started");
        Ok(bound_port)
    }

    pub async fn stop(&self) {
        let srv = self.inner.running.lock().await.take();
        *self.inner.oauth_pairing_code.write().await = None;
        if let Some(s) = srv {
            let _ = s.shutdown_tx.send(true);
            let _ = tokio::time::timeout(Duration::from_secs(2), s.join_handle).await;
            tracing::info!(port = s.bound_port, "DbCat local MCP server stopped");
        }
    }

    pub async fn list_audit_logs(&self) -> Vec<McpAuditEntry> {
        let guard = self.inner.audit_logs.lock().await;
        guard.iter().cloned().collect()
    }

    pub async fn clear_audit_logs(&self) {
        self.inner.audit_logs.lock().await.clear();
    }

    async fn push_audit(&self, entry: McpAuditEntry) {
        let mut guard = self.inner.audit_logs.lock().await;
        if guard.len() >= MAX_AUDIT_LOGS {
            guard.pop_back();
        }
        guard.push_front(entry);
    }

    async fn verify_request_auth(&self, auth_header: Option<&str>) -> Option<AuthContext> {
        if self.inner.vault.status().is_locked {
            return None;
        }
        let raw = auth_header?;
        let presented = raw
            .strip_prefix("Bearer ")
            .or_else(|| raw.strip_prefix("bearer "))?
            .trim();
        if presented.is_empty() {
            return None;
        }

        // 1. Static Bearer token (cached in memory after first decrypt)
        if let Some(mut expected) = self.ensure_token_if_unlocked() {
            let ok = constant_time_eq(presented.as_bytes(), expected.as_bytes());
            expected.zeroize();
            if ok {
                return Some(AuthContext {
                    read_only_override: false,
                    client_label: "Bearer Token".into(),
                });
            }
        }

        // 2. OAuth 2.1 issued grants (serialized read-modify-write prevents resurrecting revoked grants)
        let _grants_guard = self.inner.oauth_grants_lock.lock().ok()?;
        let mut grants = self.load_oauth_grants_uncached().ok()?;
        let mut matched_idx = None;
        for (i, g) in grants.iter().enumerate() {
            if constant_time_eq(presented.as_bytes(), g.token.as_bytes()) {
                matched_idx = Some(i);
            }
        }
        if let Some(i) = matched_idx {
            let read_only = grants[i].read_only;
            let client_label = grants[i].client_name.clone();
            grants[i].last_used_at = Some(Utc::now().to_rfc3339());
            let _ = self.save_oauth_grants(&grants);
            return Some(AuthContext {
                read_only_override: read_only,
                client_label,
            });
        }
        None
    }

    async fn is_connection_allowed(&self, conn_id: &str) -> bool {
        let cfg = self.inner.config_cache.read().await;
        cfg.allowed_connection_ids.is_empty()
            || cfg.allowed_connection_ids.iter().any(|id| id == conn_id)
    }

    async fn ensure_connection(&self, conn_id: &str) -> Result<ActiveConnection, AppError> {
        if self.inner.vault.status().is_locked {
            return Err(AppError::Crypto("Vault is locked".into()));
        }
        if !self.is_connection_allowed(conn_id).await {
            return Err(AppError::InvalidInput(format!(
                "Connection '{conn_id}' is not allowed by MCP access policy"
            )));
        }
        if let Some(active) = self.inner.connections.get_connection(conn_id).await {
            return Ok(active);
        }
        let record = self
            .inner
            .storage
            .get_connection(conn_id)?
            .ok_or_else(|| AppError::NotFound(format!("Connection not found: {conn_id}")))?;
        let db_type = DbType::from_str_name(&record.db_type)?;
        let password = match record.encrypted_password.as_deref() {
            Some(e) => Some(self.inner.vault.decrypt_secret(e)?),
            None => None,
        };
        let ssh_secret = match record.encrypted_ssh_secret.as_deref() {
            Some(e) => Some(self.inner.vault.decrypt_secret(e)?),
            None => None,
        };
        let proxy_password = match record.encrypted_proxy_password.as_deref() {
            Some(e) => Some(self.inner.vault.decrypt_secret(e)?),
            None => None,
        };
        let options: ConnectionOptions =
            serde_json::from_str(&record.options_json).unwrap_or_default();
        let cfg = ConnectionConfig {
            id: record.id,
            db_type,
            host: record.host,
            port: u16::try_from(record.port).unwrap_or_else(|_| db_type.default_port()),
            username: record.username,
            password,
            ssh_secret,
            proxy_password,
            database: record.database_name,
            read_only: record.read_only,
            options,
        };
        self.inner.connections.connect(&cfg).await?;
        self.inner
            .connections
            .get_connection(conn_id)
            .await
            .ok_or_else(|| AppError::Driver("Failed to acquire active connection".into()))
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

async fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, (u16, &'static str)> {
    let deadline = Instant::now() + TOTAL_REQUEST_TIMEOUT;
    let rem_timeout = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .map(|d| d.min(READ_TIMEOUT))
            .ok_or((408, "Request Timeout"))
    };

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err((431, "Header Too Large"));
        }
        let n = tokio::time::timeout(rem_timeout()?, stream.read(&mut tmp))
            .await
            .map_err(|_| (408, "Request Timeout"))?
            .map_err(|_| (400, "Bad Request"))?;
        if n == 0 {
            return Err((400, "Empty Request"));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let head_bytes = &buf[..header_end];
    let head_str = std::str::from_utf8(head_bytes).map_err(|_| (400, "Invalid Header Encoding"))?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().ok_or((400, "Missing Request Line"))?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or((400, "Missing Method"))?.to_ascii_uppercase();
    let raw_target = parts.next().ok_or((400, "Missing Path"))?;
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }

    let mut body = buf[header_end + 4..].to_vec();
    let is_chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));

    if is_chunked {
        let mut decoded = Vec::new();
        loop {
            let line_end = loop {
                if let Some(pos) = body.windows(2).position(|w| w == b"\r\n") {
                    break pos;
                }
                if body.len() > MAX_CHUNK_HEADER_BYTES {
                    return Err((400, "Chunk Header Too Large"));
                }
                let n = tokio::time::timeout(rem_timeout()?, stream.read(&mut tmp))
                    .await
                    .map_err(|_| (408, "Request Timeout"))?
                    .map_err(|_| (400, "Bad Request"))?;
                if n == 0 {
                    return Err((400, "Truncated Chunk"));
                }
                body.extend_from_slice(&tmp[..n]);
            };
            let size_line = std::str::from_utf8(&body[..line_end])
                .map_err(|_| (400, "Invalid Chunk Size"))?;
            let size_hex = size_line.split(';').next().unwrap_or("").trim();
            let chunk_size =
                usize::from_str_radix(size_hex, 16).map_err(|_| (400, "Invalid Chunk Size"))?;
            body.drain(..line_end + 2);
            if chunk_size == 0 {
                break;
            }
            let total_after = decoded
                .len()
                .checked_add(chunk_size)
                .ok_or((413, "Payload Too Large"))?;
            if total_after > MAX_BODY_BYTES {
                return Err((413, "Payload Too Large"));
            }
            let needed = chunk_size
                .checked_add(2)
                .ok_or((413, "Payload Too Large"))?;
            while body.len() < needed {
                let n = tokio::time::timeout(rem_timeout()?, stream.read(&mut tmp))
                    .await
                    .map_err(|_| (408, "Request Timeout"))?
                    .map_err(|_| (400, "Bad Request"))?;
                if n == 0 {
                    return Err((400, "Truncated Chunk Body"));
                }
                body.extend_from_slice(&tmp[..n]);
            }
            if &body[chunk_size..needed] != b"\r\n" {
                return Err((400, "Malformed Chunk Terminator"));
            }
            decoded.extend_from_slice(&body[..chunk_size]);
            body.drain(..needed);
        }
        body = decoded;
    } else if let Some((_, cl_raw)) = headers.iter().find(|(k, _)| k == "content-length") {
        let content_len: usize = cl_raw.parse().map_err(|_| (400, "Invalid Content-Length"))?;
        if content_len > MAX_BODY_BYTES {
            return Err((413, "Payload Too Large"));
        }
        while body.len() < content_len {
            let n = tokio::time::timeout(rem_timeout()?, stream.read(&mut tmp))
                .await
                .map_err(|_| (408, "Request Timeout"))?
                .map_err(|_| (400, "Bad Request"))?;
            if n == 0 {
                return Err((400, "Truncated Body"));
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(content_len);
    } else {
        body.clear();
    }

    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nCache-Control: no-store\r\n");
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let _ = stream.write_all(head.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.flush().await;
}

fn render_consent_html(consent_id: &str, csrf_token: &str, client_name: &str, redirect_uri: &str, server_ro: bool) -> String {
    let safe_client = escape_html(client_name);
    let safe_redirect = escape_html(redirect_uri);
    let ro_checked = if server_ro { "checked disabled" } else { "checked" };
    let ro_note = if server_ro {
        "Global MCP read-only mode is ON."
    } else {
        "Grant read-only access to this client (recommended)."
    };
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>DbCat MCP Authorization</title><style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0b1120;color:#e2e8f0;font-family:system-ui,-apple-system,sans-serif}}.card{{width:100%;max-width:440px;background:#111827;border:1px solid #334155;border-radius:14px;padding:28px;box-shadow:0 20px 50px rgba(0,0,0,.45)}}h1{{margin:0 0 6px;font-size:19px}}p{{margin:0 0 18px;font-size:13px;color:#94a3b8;line-height:1.5}}.box{{background:#0b1120;border:1px solid #1e293b;border-radius:8px;padding:12px 14px;margin-bottom:16px;font-size:12px}}.label{{color:#64748b;font-size:11px;margin-bottom:2px}}.mono{{font-family:ui-monospace,Consolas,monospace;word-break:break-all}}.inp{{width:100%;box-sizing:border-box;background:#0b1120;border:1px solid #334155;border-radius:8px;padding:8px 10px;color:#e2e8f0;font-family:ui-monospace,Consolas,monospace;font-size:14px;letter-spacing:2px;margin-bottom:14px;text-transform:uppercase}}.opt{{display:flex;align-items:center;gap:8px;font-size:13px;margin-bottom:20px;color:#cbd5e1}}.row{{display:flex;gap:10px;justify-content:flex-end}}button{{cursor:pointer;border:none;border-radius:8px;padding:9px 18px;font-size:13px;font-weight:600}}.deny{{background:#1e293b;color:#cbd5e1}}.allow{{background:#38bdf8;color:#0b1220}}</style></head><body><div class="card"><h1>Authorize MCP Client</h1><p>An external AI client is requesting access to your local DbCat database workbench. No database passwords will ever be shared.</p><div class="box"><div class="label">Client Name</div><div style="font-weight:600;margin-bottom:10px">{safe_client}</div><div class="label">Callback URI</div><div class="mono">{safe_redirect}</div></div><form method="POST" action="/oauth/authorize"><input type="hidden" name="consent_id" value="{consent_id}"><input type="hidden" name="csrf_token" value="{csrf_token}"><div class="label" style="margin-bottom:6px">Pairing Code (from DbCat MCP settings)</div><input class="inp" type="text" name="pairing_code" autocomplete="off" placeholder="8-CHAR CODE" required><label class="opt"><input type="checkbox" name="read_only" value="1" {ro_checked}><span>{ro_note}</span></label><div class="row"><button class="deny" type="submit" name="decision" value="deny">Deny</button><button class="allow" type="submit" name="decision" value="approve">Allow Access</button></div></form></div></body></html>"#
    )
}

fn render_error_html(message: &str) -> String {
    let safe = escape_html(message);
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>DbCat MCP Authorization Error</title><style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0b1120;color:#e2e8f0;font-family:system-ui,sans-serif}}.card{{max-width:440px;background:#111827;border:1px solid #7f1d1d;border-radius:12px;padding:24px}}h1{{margin:0 0 8px;font-size:17px;color:#f87171}}p{{margin:0;font-size:13px;color:#cbd5e1;line-height:1.5}}</style></head><body><div class="card"><h1>Authorization Error</h1><p>{safe}</p></div></body></html>"#
    )
}

async fn handle_oauth_register(mgr: &McpServerManager, body: &[u8]) -> (u16, &'static str, String) {
    let payload: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => {
            return (
                400,
                "Bad Request",
                json!({"error":"invalid_client_metadata","error_description":"Invalid JSON"}).to_string(),
            )
        }
    };
    let redirect_uris: Vec<String> = payload
        .get("redirect_uris")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .collect()
        })
        .unwrap_or_default();
    if redirect_uris.is_empty() || !redirect_uris.iter().all(|u| is_allowed_redirect_uri(u)) {
        return (
            400,
            "Bad Request",
            json!({
                "error": "invalid_redirect_uri",
                "error_description": "redirect_uris must be loopback http:// URIs or allowed desktop schemes"
            })
            .to_string(),
        );
    }
    let client_name = payload
        .get("client_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("MCP Client")
        .chars()
        .take(80)
        .collect::<String>();
    let client_id = format!("dbcat_client_{}", Uuid::new_v4().simple());

    let mut clients = mgr.inner.oauth_clients.lock().await;
    if clients.len() >= MAX_OAUTH_CLIENTS {
        if let Some(oldest_key) = clients
            .iter()
            .min_by_key(|(_, c)| c.created_at)
            .map(|(k, _)| k.clone())
        {
            clients.remove(&oldest_key);
        }
    }
    clients.insert(
        client_id.clone(),
        OAuthClient {
            client_name: client_name.clone(),
            redirect_uris: redirect_uris.clone(),
            created_at: Instant::now(),
        },
    );

    (
        201,
        "Created",
        json!({
            "client_id": client_id,
            "client_name": client_name,
            "redirect_uris": redirect_uris,
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none"
        })
        .to_string(),
    )
}

async fn handle_oauth_authorize_get(
    mgr: &McpServerManager,
    query: &str,
) -> (u16, &'static str, Vec<(&'static str, &'static str)>, String) {
    let html_sec = vec![
        ("X-Frame-Options", "DENY"),
        (
            "Content-Security-Policy",
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'",
        ),
    ];
    if mgr.inner.vault.status().is_locked {
        return (
            403,
            "Forbidden",
            html_sec,
            render_error_html("DbCat vault is locked. Please unlock DbCat first."),
        );
    }

    let params = parse_form_pairs(query);
    if params.get("response_type").map(String::as_str) != Some("code") {
        return (
            400,
            "Bad Request",
            html_sec,
            render_error_html("Only response_type=code is supported."),
        );
    }
    if params.get("code_challenge_method").map(String::as_str) != Some("S256") {
        return (
            400,
            "Bad Request",
            html_sec,
            render_error_html("PKCE code_challenge_method=S256 is required."),
        );
    }
    let Some(code_challenge) = params
        .get("code_challenge")
        .filter(|s| is_valid_pkce_challenge(s))
    else {
        return (
            400,
            "Bad Request",
            html_sec,
            render_error_html("Missing or invalid PKCE code_challenge (RFC 7636: 43-128 base64url chars)."),
        );
    };
    let Some(redirect_uri) = params.get("redirect_uri").filter(|u| is_allowed_redirect_uri(u))
    else {
        return (
            400,
            "Bad Request",
            html_sec,
            render_error_html("Invalid or disallowed redirect_uri."),
        );
    };

    let Some(client_id) = params.get("client_id").filter(|s| !s.trim().is_empty()).cloned() else {
        return (
            400,
            "Bad Request",
            html_sec,
            render_error_html("A registered client_id is required."),
        );
    };
    let client_name = {
        let clients = mgr.inner.oauth_clients.lock().await;
        let Some(c) = clients.get(&client_id) else {
            return (
                400,
                "Bad Request",
                html_sec,
                render_error_html("Unknown or unregistered client_id."),
            );
        };
        if !c.redirect_uris.iter().any(|u| u == redirect_uri) {
            return (
                400,
                "Bad Request",
                html_sec,
                render_error_html("redirect_uri does not match registered client."),
            );
        }
        c.client_name.clone()
    };

    let consent_id = Uuid::new_v4().simple().to_string();
    let csrf_token = Uuid::new_v4().simple().to_string();
    let state = params.get("state").cloned().filter(|s| !s.is_empty());

    {
        let mut pending = mgr.inner.pending_consents.lock().await;
        let now = Instant::now();
        pending.retain(|_, v| v.expires_at > now);
        if pending.len() >= MAX_PENDING_CONSENTS {
            if let Some(k) = pending.keys().next().cloned() {
                pending.remove(&k);
            }
        }
        pending.insert(
            consent_id.clone(),
            PendingConsent {
                csrf_token: csrf_token.clone(),
                client_id,
                client_name: client_name.clone(),
                redirect_uri: redirect_uri.clone(),
                code_challenge: code_challenge.clone(),
                state,
                expires_at: now + CONSENT_TTL,
            },
        );
    }

    let server_ro = mgr.inner.config_cache.read().await.read_only;
    (
        200,
        "OK",
        html_sec,
        render_consent_html(&consent_id, &csrf_token, &client_name, redirect_uri, server_ro),
    )
}

async fn handle_oauth_authorize_post(
    mgr: &McpServerManager,
    bound_port: u16,
    origin: Option<&str>,
    body: &[u8],
) -> (u16, &'static str, Vec<(String, String)>, String) {
    if let Some(orig) = origin {
        if !is_valid_loopback_origin(orig, bound_port) {
            return (
                403,
                "Forbidden",
                vec![],
                render_error_html("Cross-origin authorization submission forbidden."),
            );
        }
    }

    let raw = String::from_utf8_lossy(body);
    let form = parse_form_pairs(&raw);
    let Some(consent_id) = form.get("consent_id") else {
        return (400, "Bad Request", vec![], render_error_html("Missing consent_id."));
    };
    let Some(csrf) = form.get("csrf_token") else {
        return (400, "Bad Request", vec![], render_error_html("Missing csrf_token."));
    };

    let consent = {
        let mut pending = mgr.inner.pending_consents.lock().await;
        let now = Instant::now();
        pending.retain(|_, v| v.expires_at > now);
        let Some(c) = pending.get(consent_id) else {
            return (
                400,
                "Bad Request",
                vec![],
                render_error_html("Authorization request expired or already used."),
            );
        };
        if !constant_time_eq(csrf.as_bytes(), c.csrf_token.as_bytes()) {
            return (
                403,
                "Forbidden",
                vec![],
                render_error_html("Invalid CSRF token."),
            );
        }
        pending.remove(consent_id).unwrap()
    };

    let decision = form.get("decision").map(String::as_str).unwrap_or("deny");
    if decision != "approve" {
        let mut q: Vec<(&str, &str)> = vec![("error", "access_denied")];
        if let Some(ref st) = consent.state {
            q.push(("state", st.as_str()));
        }
        let loc = append_query_params(&consent.redirect_uri, &q);
        return (302, "Found", vec![("Location".into(), loc)], String::new());
    }

    let provided_code = form
        .get("pairing_code")
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default();
    let expected_code = mgr.inner.oauth_pairing_code.read().await.clone();
    let Some(expected) = expected_code else {
        return (
            403,
            "Forbidden",
            vec![],
            render_error_html("MCP server pairing code unavailable."),
        );
    };
    if !constant_time_eq(provided_code.as_bytes(), expected.as_bytes()) {
        return (
            403,
            "Forbidden",
            vec![],
            render_error_html("Invalid out-of-band pairing code. Check DbCat MCP settings."),
        );
    }

    let server_ro = mgr.inner.config_cache.read().await.read_only;
    let grant_ro = server_ro || form.contains_key("read_only");
    let code = format!("dbcat_code_{}", Uuid::new_v4().simple());

    {
        let mut codes = mgr.inner.pending_codes.lock().await;
        let now = Instant::now();
        codes.retain(|_, v| v.expires_at > now);
        if codes.len() >= MAX_PENDING_CODES {
            if let Some(k) = codes.keys().next().cloned() {
                codes.remove(&k);
            }
        }
        codes.insert(
            code.clone(),
            PendingAuthCode {
                client_id: consent.client_id,
                client_name: consent.client_name,
                redirect_uri: consent.redirect_uri.clone(),
                code_challenge: consent.code_challenge,
                read_only: grant_ro,
                expires_at: now + AUTH_CODE_TTL,
            },
        );
    }

    let mut q: Vec<(&str, &str)> = vec![("code", code.as_str())];
    if let Some(ref st) = consent.state {
        q.push(("state", st.as_str()));
    }
    let loc = append_query_params(&consent.redirect_uri, &q);
    (302, "Found", vec![("Location".into(), loc)], String::new())
}

async fn handle_oauth_token(
    mgr: &McpServerManager,
    content_type: Option<&str>,
    body: &[u8],
) -> (u16, &'static str, String) {
    let params: HashMap<String, String> = if content_type
        .map(|s| s.to_ascii_lowercase().contains("application/json"))
        .unwrap_or(false)
    {
        serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .map(|obj| {
                obj.into_iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        parse_form_pairs(&String::from_utf8_lossy(body))
    };

    if params.get("grant_type").map(String::as_str) != Some("authorization_code") {
        return (
            400,
            "Bad Request",
            json!({"error":"unsupported_grant_type"}).to_string(),
        );
    }
    let Some(code) = params.get("code") else {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_request","error_description":"Missing code"}).to_string(),
        );
    };
    let Some(verifier) = params.get("code_verifier") else {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_request","error_description":"Missing code_verifier"}).to_string(),
        );
    };

    let auth_code = {
        let mut codes = mgr.inner.pending_codes.lock().await;
        let now = Instant::now();
        codes.retain(|_, v| v.expires_at > now);
        codes.remove(code)
    };
    let Some(auth_code) = auth_code else {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_grant","error_description":"Code expired or already used"}).to_string(),
        );
    };

    if !auth_code.client_id.is_empty() {
        let Some(cid) = params.get("client_id").filter(|s| !s.is_empty()) else {
            return (
                400,
                "Bad Request",
                json!({"error":"invalid_request","error_description":"Missing client_id"}).to_string(),
            );
        };
        if cid != &auth_code.client_id {
            return (
                400,
                "Bad Request",
                json!({"error":"invalid_grant","error_description":"client_id mismatch"}).to_string(),
            );
        }
    }
    let Some(ru) = params.get("redirect_uri").filter(|s| !s.is_empty()) else {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_request","error_description":"Missing redirect_uri"}).to_string(),
        );
    };
    if ru != &auth_code.redirect_uri {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_grant","error_description":"redirect_uri mismatch"}).to_string(),
        );
    }

    if !is_valid_pkce_verifier(verifier) {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_grant","error_description":"Invalid PKCE code_verifier format"}).to_string(),
        );
    }

    let computed = pkce_s256(verifier);
    if !constant_time_eq(computed.as_bytes(), auth_code.code_challenge.as_bytes()) {
        return (
            400,
            "Bad Request",
            json!({"error":"invalid_grant","error_description":"PKCE verification failed"}).to_string(),
        );
    }

    let access_token = generate_oauth_token();
    let grant = StoredOAuthGrant {
        id: Uuid::new_v4().to_string(),
        client_id: auth_code.client_id,
        client_name: auth_code.client_name,
        token: access_token.clone(),
        read_only: auth_code.read_only,
        created_at: Utc::now().to_rfc3339(),
        last_used_at: None,
    };

    {
        let _grants_guard = mgr
            .inner
            .oauth_grants_lock
            .lock()
            .map_err(|_| AppError::Storage("OAuth grants lock poisoned".into()));
        let Ok(_grants_guard) = _grants_guard else {
            return (
                500,
                "Internal Server Error",
                json!({"error":"server_error","error_description":"OAuth grants lock poisoned"}).to_string(),
            );
        };
        let mut grants = match mgr.load_oauth_grants_uncached() {
            Ok(g) => g,
            Err(e) => {
                return (
                    403,
                    "Forbidden",
                    json!({"error":"server_error","error_description":e.to_string()}).to_string(),
                )
            }
        };
        while grants.len() >= 64 {
            grants.remove(0);
        }
        grants.push(grant);
        if let Err(e) = mgr.save_oauth_grants(&grants) {
            return (
                500,
                "Internal Server Error",
                json!({"error":"server_error","error_description":e.to_string()}).to_string(),
            );
        }
    }

    let scope = if auth_code.read_only {
        "mcp:read"
    } else {
        "mcp:read mcp:query"
    };
    (
        200,
        "OK",
        json!({
            "access_token": access_token,
            "token_type": "Bearer",
            "scope": scope
        })
        .to_string(),
    )
}

async fn handle_http_connection(mgr: McpServerManager, bound_port: u16, mut stream: TcpStream) {
    let req = match read_http_request(&mut stream).await {
        Ok(r) => r,
        Err((code, msg)) => {
            let body = json!({ "error": msg }).to_string();
            write_http_response(
                &mut stream,
                code,
                msg,
                Some("application/json"),
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
    };

    // Strict required loopback Host validation (DNS rebinding defense on ALL endpoints).
    let Some(host) = req.header("host") else {
        let body = json!({ "error": "Missing Host header" }).to_string();
        write_http_response(
            &mut stream,
            400,
            "Bad Request",
            Some("application/json"),
            &[],
            body.as_bytes(),
        )
        .await;
        return;
    };
    if !is_valid_loopback_host(host) {
        let body = json!({ "error": "Invalid Host header" }).to_string();
        write_http_response(
            &mut stream,
            403,
            "Forbidden",
            Some("application/json"),
            &[],
            body.as_bytes(),
        )
        .await;
        return;
    }

    let base_url = format!("http://127.0.0.1:{bound_port}");

    // ---- OAuth 2.1 Discovery & Authorization Endpoints ----
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/.well-known/oauth-protected-resource")
        | ("GET", "/.well-known/oauth-protected-resource/mcp") => {
            let body = json!({
                "resource": format!("{base_url}/mcp"),
                "authorization_servers": [base_url],
                "bearer_methods_supported": ["header"],
                "scopes_supported": ["mcp:read", "mcp:query"]
            })
            .to_string();
            write_http_response(
                &mut stream,
                200,
                "OK",
                Some("application/json"),
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
        ("GET", "/.well-known/oauth-authorization-server")
        | ("GET", "/.well-known/openid-configuration") => {
            let body = json!({
                "issuer": base_url,
                "authorization_endpoint": format!("{base_url}/oauth/authorize"),
                "token_endpoint": format!("{base_url}/oauth/token"),
                "registration_endpoint": format!("{base_url}/oauth/register"),
                "response_types_supported": ["code"],
                "grant_types_supported": ["authorization_code"],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["none"],
                "scopes_supported": ["mcp:read", "mcp:query"]
            })
            .to_string();
            write_http_response(
                &mut stream,
                200,
                "OK",
                Some("application/json"),
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
        ("POST", "/oauth/register") => {
            if let Some(orig) = req.header("origin") {
                if !is_valid_loopback_origin(orig, bound_port) {
                    let body = json!({"error":"Cross-origin registration forbidden"}).to_string();
                    write_http_response(
                        &mut stream,
                        403,
                        "Forbidden",
                        Some("application/json"),
                        &[],
                        body.as_bytes(),
                    )
                    .await;
                    return;
                }
            }
            let (code, reason, body) = handle_oauth_register(&mgr, &req.body).await;
            write_http_response(
                &mut stream,
                code,
                reason,
                Some("application/json"),
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
        ("GET", "/oauth/authorize") => {
            let (code, reason, hdrs, body) = handle_oauth_authorize_get(&mgr, &req.query).await;
            write_http_response(
                &mut stream,
                code,
                reason,
                Some("text/html; charset=utf-8"),
                &hdrs,
                body.as_bytes(),
            )
            .await;
            return;
        }
        ("POST", "/oauth/authorize") => {
            let (code, reason, hdrs, body) =
                handle_oauth_authorize_post(&mgr, bound_port, req.header("origin"), &req.body).await;
            let refs: Vec<(&str, &str)> = hdrs
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let ct = if body.is_empty() {
                None
            } else {
                Some("text/html; charset=utf-8")
            };
            write_http_response(&mut stream, code, reason, ct, &refs, body.as_bytes()).await;
            return;
        }
        ("POST", "/oauth/token") => {
            if let Some(orig) = req.header("origin") {
                if !is_valid_loopback_origin(orig, bound_port) {
                    let body = json!({"error":"Cross-origin token request forbidden"}).to_string();
                    write_http_response(
                        &mut stream,
                        403,
                        "Forbidden",
                        Some("application/json"),
                        &[],
                        body.as_bytes(),
                    )
                    .await;
                    return;
                }
            }
            let (code, reason, body) =
                handle_oauth_token(&mgr, req.header("content-type"), &req.body).await;
            write_http_response(
                &mut stream,
                code,
                reason,
                Some("application/json"),
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
        _ => {}
    }

    // ---- MCP Streamable HTTP Endpoint (/mcp) ----
    if req.header("origin").is_some() {
        let body = json!({ "error": "Cross-origin requests are forbidden" }).to_string();
        write_http_response(
            &mut stream,
            403,
            "Forbidden",
            Some("application/json"),
            &[],
            body.as_bytes(),
        )
        .await;
        return;
    }

    if req.path != "/mcp" {
        let body = json!({ "error": "Not found" }).to_string();
        write_http_response(
            &mut stream,
            404,
            "Not Found",
            Some("application/json"),
            &[],
            body.as_bytes(),
        )
        .await;
        return;
    }

    let Some(auth_ctx) = mgr.verify_request_auth(req.header("authorization")).await else {
        let www_auth = format!(
            r#"Bearer realm="dbcat-mcp", resource_metadata="{base_url}/.well-known/oauth-protected-resource""#
        );
        let body = json!({ "error": "Unauthorized" }).to_string();
        write_http_response(
            &mut stream,
            401,
            "Unauthorized",
            Some("application/json"),
            &[("WWW-Authenticate", www_auth.as_str())],
            body.as_bytes(),
        )
        .await;
        return;
    };

    match req.method.as_str() {
        "GET" => {
            write_http_response(
                &mut stream,
                405,
                "Method Not Allowed",
                Some("application/json"),
                &[("Allow", "POST, DELETE")],
                br#"{"error":"SSE GET stream not enabled; use POST /mcp"}"#,
            )
            .await;
        }
        "DELETE" => {
            write_http_response(&mut stream, 204, "No Content", None, &[], &[]).await;
        }
        "POST" => {
            let rpc: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(_) => {
                    let body = json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": "Parse error" }
                    })
                    .to_string();
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        Some("application/json"),
                        &[],
                        body.as_bytes(),
                    )
                    .await;
                    return;
                }
            };
            mgr.inner.request_count.fetch_add(1, Ordering::Relaxed);
            let (status, reason, session_hdr, resp_body) =
                handle_jsonrpc(&mgr, &auth_ctx, rpc).await;
            let extra: Vec<(&str, &str)> = match session_hdr.as_deref() {
                Some(s) => vec![("Mcp-Session-Id", s)],
                None => Vec::new(),
            };
            let ct = if resp_body.is_empty() {
                None
            } else {
                Some("application/json")
            };
            write_http_response(&mut stream, status, reason, ct, &extra, resp_body.as_bytes()).await;
        }
        _ => {
            write_http_response(
                &mut stream,
                405,
                "Method Not Allowed",
                Some("application/json"),
                &[("Allow", "POST, DELETE")],
                br#"{"error":"Method not allowed"}"#,
            )
            .await;
        }
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> (u16, &'static str, Option<String>, String) {
    (
        200,
        "OK",
        None,
        json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
    )
}

fn jsonrpc_err(id: Value, code: i64, message: &str) -> (u16, &'static str, Option<String>, String) {
    (
        200,
        "OK",
        None,
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            .to_string(),
    )
}

fn mcp_tools_schema() -> Value {
    json!([
        {
            "name": "list_connections",
            "description": "List saved DbCat database connections allowed for MCP access (never exposes credentials).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "list_databases",
            "description": "List databases or logical DBs for a connection.",
            "inputSchema": {
                "type": "object",
                "properties": { "connection_id": { "type": "string" } },
                "required": ["connection_id"]
            }
        },
        {
            "name": "list_schemas",
            "description": "List schemas inside a PostgreSQL database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" }
                },
                "required": ["connection_id", "database"]
            }
        },
        {
            "name": "list_objects",
            "description": "List tables, views, and routines inside a database/schema.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "schema": { "type": "string" }
                },
                "required": ["connection_id", "database"]
            }
        },
        {
            "name": "get_table_schema",
            "description": "Get columns, indexes, foreign keys, and CREATE DDL for a table.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "schema": { "type": "string" },
                    "table": { "type": "string" }
                },
                "required": ["connection_id", "database", "table"]
            }
        },
        {
            "name": "execute_sql",
            "description": "Execute SQL against a SQL connection. Respects MCP read-only mode (default ON) and always blocks destructive statements.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "schema": { "type": "string" },
                    "sql": { "type": "string" },
                    "max_rows": { "type": "integer", "minimum": 1, "maximum": 2000 }
                },
                "required": ["connection_id", "sql"]
            }
        },
        {
            "name": "explain_sql",
            "description": "Run EXPLAIN execution plan analysis for a SQL query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "schema": { "type": "string" },
                    "sql": { "type": "string" }
                },
                "required": ["connection_id", "sql"]
            }
        },
        {
            "name": "compare_schemas",
            "description": "Compare two compatible SQL database/schema endpoints and generate migration SQL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "object",
                        "properties": {
                            "connection_id": { "type": "string" },
                            "database": { "type": "string" },
                            "schema": { "type": "string" }
                        },
                        "required": ["connection_id", "database"]
                    },
                    "target": {
                        "type": "object",
                        "properties": {
                            "connection_id": { "type": "string" },
                            "database": { "type": "string" },
                            "schema": { "type": "string" }
                        },
                        "required": ["connection_id", "database"]
                    },
                    "options": { "type": "object" }
                },
                "required": ["source", "target"]
            }
        },
        {
            "name": "get_er_diagram",
            "description": "Load table/column/foreign-key ER diagram metadata and inferred cardinalities.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "schema": { "type": "string" }
                },
                "required": ["connection_id", "database"]
            }
        },
        {
            "name": "redis_inspect",
            "description": "Read-only Redis inspection tool supporting scan, get, and info actions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "db": { "type": "integer", "minimum": 0 },
                    "action": { "type": "string", "enum": ["scan", "get", "info"] },
                    "pattern": { "type": "string" },
                    "key": { "type": "string" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 500 }
                },
                "required": ["connection_id", "action"]
            }
        },
        {
            "name": "mongo_inspect",
            "description": "Read-only MongoDB inspection tool supporting find, count, aggregate (blocks $out/$merge), and list_indexes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "collection": { "type": "string" },
                    "action": { "type": "string", "enum": ["find", "count", "aggregate", "list_indexes"] },
                    "filter_json": { "type": "string" },
                    "sort_json": { "type": "string" },
                    "pipeline_json": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                },
                "required": ["connection_id", "database", "collection", "action"]
            }
        },
        {
            "name": "list_table_indexes",
            "description": "List indexes (including primary/unique/skipping indexes) for a table or collection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "table": { "type": "string" },
                    "schema": { "type": "string" }
                },
                "required": ["connection_id", "database", "table"]
            }
        },
        {
            "name": "get_object_definition",
            "description": "Read the DDL or definition SQL of a table, view, procedure, function, or trigger.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "object_type": { "type": "string", "enum": ["table", "view", "procedure", "function", "trigger"] },
                    "name": { "type": "string" },
                    "schema": { "type": "string" }
                },
                "required": ["connection_id", "database", "object_type", "name"]
            }
        }
    ])
}

async fn handle_jsonrpc(
    mgr: &McpServerManager,
    auth: &AuthContext,
    rpc: Value,
) -> (u16, &'static str, Option<String>, String) {
    let method = rpc
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let id = rpc.get("id").cloned();

    if id.is_none() || method.starts_with("notifications/") {
        return (202, "Accepted", None, String::new());
    }
    let id = id.unwrap();

    match method.as_str() {
        "initialize" => {
            let sid = Uuid::new_v4().to_string();
            let result = json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": {
                    "name": "DbCat",
                    "version": env!("CARGO_PKG_VERSION")
                }
            });
            (
                200,
                "OK",
                Some(sid),
                json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
            )
        }
        "ping" => jsonrpc_ok(id, json!({})),
        "tools/list" => jsonrpc_ok(id, json!({ "tools": mcp_tools_schema() })),
        "tools/call" => {
            if mgr.inner.vault.status().is_locked {
                return jsonrpc_err(id, -32001, "DbCat vault is locked; unlock DbCat first");
            }
            let params = rpc.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let conn_id_hint = args
                .get("connection_id")
                .and_then(|v| v.as_str())
                .or_else(|| args.pointer("/source/connection_id").and_then(|v| v.as_str()))
                .map(|s| s.to_string());

            let started = Instant::now();
            let outcome = dispatch_tool(mgr, auth, &tool, &args).await;
            let duration_ms = started.elapsed().as_millis() as u64;
            let seq = mgr.inner.audit_seq.fetch_add(1, Ordering::Relaxed);

            let (text, is_error, err_msg, summary) = match outcome {
                Ok((val, sum)) => (
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string()),
                    false,
                    None,
                    format!("[{}] {sum}", auth.client_label),
                ),
                Err(e) => {
                    let msg = e.to_string();
                    (
                        msg.clone(),
                        true,
                        Some(msg.clone()),
                        format!("[{}] {}", auth.client_label, msg.chars().take(100).collect::<String>()),
                    )
                }
            };

            mgr.push_audit(McpAuditEntry {
                id: seq,
                timestamp: Utc::now().to_rfc3339(),
                method: "tools/call".into(),
                tool: Some(tool),
                connection_id: conn_id_hint,
                summary,
                ok: !is_error,
                duration_ms,
                error: err_msg,
            })
            .await;

            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error
                }),
            )
        }
        _ => jsonrpc_err(id, -32601, &format!("Method not found: {method}")),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, AppError> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::InvalidInput(format!("Missing required argument: '{key}'")))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn dispatch_tool(
    mgr: &McpServerManager,
    auth: &AuthContext,
    tool: &str,
    args: &Value,
) -> Result<(Value, String), AppError> {
    let cfg = mgr.inner.config_cache.read().await.clone();
    match tool {
        "list_connections" => {
            let all = mgr.inner.storage.list_connections()?;
            let mut out = Vec::new();
            for c in all {
                if !cfg.allowed_connection_ids.is_empty()
                    && !cfg.allowed_connection_ids.iter().any(|id| id == &c.id)
                {
                    continue;
                }
                let connected = mgr.inner.connections.get_connection(&c.id).await.is_some();
                out.push(json!({
                    "id": c.id,
                    "name": c.name,
                    "db_type": c.db_type,
                    "host": c.host,
                    "port": c.port,
                    "username": c.username,
                    "database_name": c.database_name,
                    "read_only": c.read_only,
                    "effective_read_only": cfg.read_only || auth.read_only_override || c.read_only,
                    "connected": connected,
                }));
            }
            let count = out.len();
            Ok((json!({ "connections": out }), format!("{count} connections")))
        }
        "list_databases" => {
            let conn_id = req_str(args, "connection_id")?;
            let conn = mgr.ensure_connection(conn_id).await?;
            let dbs: Vec<String> = match &conn.backend {
                DriverBackend::Mysql(pool) => mysql::list_databases(pool).await?,
                DriverBackend::Postgres(h) => postgres::list_databases(h).await?,
                DriverBackend::Sqlite(h) => sqlite::list_databases(h).await?,
                DriverBackend::ClickHouse(h) => clickhouse::list_databases(h).await?,
                DriverBackend::Mssql(h) => mssql::list_databases(h).await?,
                DriverBackend::Mongo(h) => mongo::list_databases(h).await?,
                DriverBackend::Redis(h) => redis::list_redis_databases(h)
                    .await?
                    .into_iter()
                    .map(|d| d.name)
                    .collect(),
            };
            let count = dbs.len();
            Ok((json!({ "databases": dbs }), format!("{count} databases")))
        }
        "list_schemas" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let conn = mgr.ensure_connection(conn_id).await?;
            let schemas = match &conn.backend {
                DriverBackend::Postgres(h) => postgres::list_schemas(h, db).await?,
                DriverBackend::Mssql(h) => mssql::list_schemas(h, db).await?,
                _ => {
                    return Err(AppError::InvalidInput(
                        "list_schemas is only supported for PostgreSQL and SQL Server connections"
                            .into(),
                    ))
                }
            };
            let count = schemas.len();
            Ok((json!({ "schemas": schemas }), format!("{count} schemas")))
        }
        "list_objects" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let schema = opt_str(args, "schema");
            let conn = mgr.ensure_connection(conn_id).await?;
            let objs = match &conn.backend {
                DriverBackend::Mysql(pool) => mysql::list_database_objects(pool, db).await?,
                DriverBackend::Postgres(h) => postgres::list_database_objects(h, db, schema).await?,
                DriverBackend::Sqlite(h) => sqlite::list_database_objects(h, db).await?,
                DriverBackend::ClickHouse(h) => clickhouse::list_database_objects(h, db).await?,
                DriverBackend::Mssql(h) => mssql::list_database_objects(h, db, schema).await?,
                DriverBackend::Mongo(h) => mongo::list_database_objects(h, db).await?,
                DriverBackend::Redis(_) => {
                    return Err(AppError::InvalidInput(
                        "Use redis_inspect for Redis connections".into(),
                    ))
                }
            };
            let summary = format!(
                "{} tables, {} views, {} routines",
                objs.tables.len(),
                objs.views.len(),
                objs.routines.len()
            );
            Ok((serde_json::to_value(objs).unwrap_or(json!({})), summary))
        }
        "get_table_schema" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let table = req_str(args, "table")?;
            let schema = opt_str(args, "schema");
            let conn = mgr.ensure_connection(conn_id).await?;
            let (design, ddl) = match &conn.backend {
                DriverBackend::Mysql(pool) => {
                    let d = mysql::get_table_design(pool, db, table).await?;
                    let s = mysql::get_table_ddl(pool, db, table).await?;
                    (d, s)
                }
                DriverBackend::Postgres(h) => {
                    let d = postgres::get_table_design(h, db, schema, table).await?;
                    let s = postgres::get_table_ddl(h, db, schema, table).await?;
                    (d, s)
                }
                DriverBackend::Sqlite(h) => {
                    let d = sqlite::get_table_design(h, db, table).await?;
                    let s = sqlite::get_table_ddl(h, db, table).await?;
                    (d, s)
                }
                DriverBackend::ClickHouse(h) => {
                    let cols = clickhouse::list_table_columns(h, db, table).await?;
                    let d = crate::driver::TableDesignDraft {
                        name: table.to_string(),
                        engine: "ClickHouse".into(),
                        charset: String::new(),
                        collation: String::new(),
                        comment: String::new(),
                        columns: cols
                            .into_iter()
                            .map(|c| crate::driver::ColumnDesign {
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
                        indexes: vec![],
                        foreign_keys: vec![],
                    };
                    let s = clickhouse::get_table_ddl(h, db, table).await?;
                    (d, s)
                }
                DriverBackend::Mssql(h) => {
                    let cols = mssql::list_table_columns(h, db, schema, table).await?;
                    let d = crate::driver::TableDesignDraft {
                        name: table.to_string(),
                        engine: "SQL Server".into(),
                        charset: String::new(),
                        collation: String::new(),
                        comment: String::new(),
                        columns: cols
                            .into_iter()
                            .map(|c| crate::driver::ColumnDesign {
                                original_name: Some(c.name.clone()),
                                name: c.name,
                                column_type: c.column_type,
                                nullable: c.nullable,
                                primary_key: c.column_key == "PRI",
                                auto_increment: c.extra == "IDENTITY",
                                default_value: c.default_value,
                                comment: c.comment,
                            })
                            .collect(),
                        indexes: vec![],
                        foreign_keys: vec![],
                    };
                    let s = mssql::get_table_ddl(h, db, schema, table).await?;
                    (d, s)
                }
                DriverBackend::Mongo(h) => {
                    let cols = mongo::list_table_columns(h, db, table).await?;
                    let d = crate::driver::TableDesignDraft {
                        name: table.to_string(),
                        engine: "MongoDB".into(),
                        charset: String::new(),
                        collation: String::new(),
                        comment: String::new(),
                        columns: cols
                            .into_iter()
                            .map(|c| crate::driver::ColumnDesign {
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
                        indexes: vec![],
                        foreign_keys: vec![],
                    };
                    let s = mongo::get_table_ddl(h, db, table).await?;
                    (d, s)
                }
                DriverBackend::Redis(_) => {
                    return Err(AppError::InvalidInput(
                        "get_table_schema is only supported for SQL databases".into(),
                    ))
                }
            };
            Ok((
                json!({ "design": design, "ddl": ddl }),
                format!("schema for {table}"),
            ))
        }
        "execute_sql" => {
            let conn_id = req_str(args, "connection_id")?;
            let sql = req_str(args, "sql")?;
            let db = opt_str(args, "database");
            let schema = opt_str(args, "schema");
            let requested_rows = args
                .get("max_rows")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(cfg.max_rows);
            let max_rows = requested_rows.clamp(1, cfg.max_rows.clamp(1, 2000));

            let conn = mgr.ensure_connection(conn_id).await?;
            let lex_opts = SqlLexOptions::for_db_type(conn.db_type);
            let mut stmts = split_sql_statements_with_lex(sql, lex_opts);
            if conn.db_type == DbType::Mssql {
                stmts = mssql::split_tsql_batches(&stmts);
            }
            if stmts.is_empty() {
                return Err(AppError::InvalidInput("SQL is empty".into()));
            }
            let destructive = analyze_destructive_statements_with_opts(&stmts, lex_opts);
            if !destructive.is_empty() {
                return Err(AppError::InvalidInput(format!(
                    "Destructive SQL blocked over MCP ({} statement(s))",
                    destructive.len()
                )));
            }
            let effective_ro = cfg.read_only || auth.read_only_override || conn.read_only;
            let results = match &conn.backend {
                DriverBackend::Mysql(pool) => {
                    mysql::execute_statements(pool, effective_ro, db, &stmts, Some(max_rows), |_| {})
                        .await?
                }
                DriverBackend::Postgres(h) => {
                    postgres::execute_statements(
                        h,
                        effective_ro,
                        db,
                        schema,
                        &stmts,
                        Some(max_rows),
                        |_| {},
                    )
                    .await?
                }
                DriverBackend::Sqlite(h) => {
                    sqlite::execute_statements(h, effective_ro, &stmts, Some(max_rows)).await?
                }
                DriverBackend::ClickHouse(h) => {
                    let qid = format!("mcp-{}", Uuid::new_v4().simple());
                    clickhouse::execute_statements(h, effective_ro, db, &stmts, Some(max_rows), &qid)
                        .await?
                }
                DriverBackend::Mssql(h) => {
                    mssql::execute_statements(h, effective_ro, db, &stmts, Some(max_rows), |_| {})
                        .await?
                }
                DriverBackend::Mongo(_) => {
                    return Err(AppError::InvalidInput(
                        "execute_sql is not supported for MongoDB connections".into(),
                    ))
                }
                DriverBackend::Redis(_) => {
                    return Err(AppError::InvalidInput(
                        "Use redis_inspect for Redis connections".into(),
                    ))
                }
            };
            let rows_total: usize = results.iter().map(|r| r.rows.len()).sum();
            let preview: String = sql.split_whitespace().take(6).collect::<Vec<_>>().join(" ");
            Ok((
                json!({
                    "effective_read_only": effective_ro,
                    "results": results
                }),
                format!("{preview} ({rows_total} rows)"),
            ))
        }
        "explain_sql" => {
            let conn_id = req_str(args, "connection_id")?;
            let sql = req_str(args, "sql")?;
            let db = opt_str(args, "database");
            let schema = opt_str(args, "schema");
            let conn = mgr.ensure_connection(conn_id).await?;
            let effective_ro = cfg.read_only || auth.read_only_override || conn.read_only;
            let plan = match &conn.backend {
                DriverBackend::Mysql(pool) => {
                    mysql::explain_query(pool, effective_ro, db, sql).await?
                }
                DriverBackend::Postgres(h) => {
                    postgres::explain_query(h, effective_ro, db, schema, sql).await?
                }
                DriverBackend::Sqlite(h) => sqlite::explain_query(h, effective_ro, sql).await?,
                DriverBackend::ClickHouse(h) => {
                    clickhouse::explain_query(h, effective_ro, db, sql).await?
                }
                DriverBackend::Mssql(h) => {
                    mssql::explain_query(h, effective_ro, db, sql).await?
                }
                DriverBackend::Mongo(_) => {
                    return Err(AppError::InvalidInput(
                        "explain_sql is not supported for MongoDB connections".into(),
                    ))
                }
                DriverBackend::Redis(_) => {
                    return Err(AppError::InvalidInput(
                        "EXPLAIN is only supported for SQL databases".into(),
                    ))
                }
            };
            Ok((
                serde_json::to_value(plan).unwrap_or(json!({})),
                "explain plan".into(),
            ))
        }
        "compare_schemas" => {
            let source: SchemaEndpoint = serde_json::from_value(
                args.get("source")
                    .cloned()
                    .ok_or_else(|| AppError::InvalidInput("Missing 'source'".into()))?,
            )
            .map_err(|e| AppError::InvalidInput(format!("Invalid 'source': {e}")))?;
            let target: SchemaEndpoint = serde_json::from_value(
                args.get("target")
                    .cloned()
                    .ok_or_else(|| AppError::InvalidInput("Missing 'target'".into()))?,
            )
            .map_err(|e| AppError::InvalidInput(format!("Invalid 'target': {e}")))?;
            let options: SchemaDiffOptions = args
                .get("options")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| AppError::InvalidInput(format!("Invalid 'options': {e}")))?
                .unwrap_or_default();
            let src_conn = mgr.ensure_connection(&source.connection_id).await?;
            let tgt_conn = mgr.ensure_connection(&target.connection_id).await?;
            let res =
                schema_diff::compare_endpoints(&src_conn, &source, &tgt_conn, &target, &options)
                    .await?;
            let count = res.items.len();
            Ok((
                serde_json::to_value(res).unwrap_or(json!({})),
                format!("{count} schema diffs"),
            ))
        }
        "get_er_diagram" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let schema = opt_str(args, "schema");
            let conn = mgr.ensure_connection(conn_id).await?;
            let er = er_diagram::load_er_diagram(&conn, db, schema).await?;
            let summary = format!("{} tables, {} relations", er.tables.len(), er.relations.len());
            Ok((serde_json::to_value(er).unwrap_or(json!({})), summary))
        }
        "redis_inspect" => {
            let conn_id = req_str(args, "connection_id")?;
            let action = req_str(args, "action")?;
            let db = args.get("db").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let conn = mgr.ensure_connection(conn_id).await?;
            let DriverBackend::Redis(h) = &conn.backend else {
                return Err(AppError::InvalidInput(
                    "redis_inspect is only supported for Redis connections".into(),
                ));
            };
            match action {
                "scan" => {
                    let pattern = opt_str(args, "pattern").unwrap_or("*");
                    let count = args
                        .get("count")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(100)
                        .clamp(1, 500) as u32;
                    let res = redis::scan_keys(h, db, "0", pattern, count, None).await?;
                    let n = res.keys.len();
                    Ok((
                        serde_json::to_value(res).unwrap_or(json!({})),
                        format!("redis scan db{db}: {n} keys"),
                    ))
                }
                "get" => {
                    let key = req_str(args, "key")?;
                    let res = redis::get_key_detail(h, db, key, Some(200)).await?;
                    Ok((
                        serde_json::to_value(res).unwrap_or(json!({})),
                        format!("redis get db{db} {key}"),
                    ))
                }
                "info" => {
                    let res = redis::get_server_info(h).await?;
                    Ok((
                        serde_json::to_value(res).unwrap_or(json!({})),
                        "redis info".into(),
                    ))
                }
                other => Err(AppError::InvalidInput(format!(
                    "Unsupported redis_inspect action: '{other}'"
                ))),
            }
        }
        "mongo_inspect" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let coll = req_str(args, "collection")?;
            let action = req_str(args, "action")?;
            let conn = mgr.ensure_connection(conn_id).await?;
            let DriverBackend::Mongo(h) = &conn.backend else {
                return Err(AppError::InvalidInput(
                    "mongo_inspect is only supported for MongoDB connections".into(),
                ));
            };
            match action {
                "find" => {
                    let filter_json = opt_str(args, "filter_json").unwrap_or("{}");
                    let sort_json = opt_str(args, "sort_json").unwrap_or("");
                    let limit = args
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(50)
                        .clamp(1, 200) as u32;
                    let res = mongo::find_documents(h, db, coll, filter_json, sort_json, "", 0, limit).await?;
                    let n = res.documents_json.len();
                    Ok((
                        serde_json::to_value(res).unwrap_or(json!({})),
                        format!("mongo find {db}.{coll}: {n} docs"),
                    ))
                }
                "count" => {
                    let filter_json = opt_str(args, "filter_json").unwrap_or("{}");
                    let res = mongo::find_documents(h, db, coll, filter_json, "", "", 0, 1).await?;
                    Ok((
                        json!({ "total_count": res.total_count }),
                        format!("mongo count {db}.{coll}"),
                    ))
                }
                "aggregate" => {
                    let pipeline_json = req_str(args, "pipeline_json")?;
                    let limit = args
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(50)
                        .clamp(1, 200) as u32;
                    let res = mongo::aggregate(h, true, db, coll, pipeline_json, limit).await?;
                    Ok((
                        serde_json::to_value(res).unwrap_or(json!({})),
                        format!("mongo aggregate {db}.{coll}"),
                    ))
                }
                "list_indexes" => {
                    let idxs = mongo::list_table_indexes(h, db, coll).await?;
                    let n = idxs.len();
                    Ok((
                        serde_json::to_value(idxs).unwrap_or(json!([])),
                        format!("mongo indexes {db}.{coll}: {n}"),
                    ))
                }
                other => Err(AppError::InvalidInput(format!(
                    "Unsupported mongo_inspect action: '{other}'"
                ))),
            }
        }
        "list_table_indexes" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let table = req_str(args, "table")?;
            let schema = opt_str(args, "schema");
            let conn = mgr.ensure_connection(conn_id).await?;
            let indexes = match &conn.backend {
                DriverBackend::Mysql(pool) => mysql::list_table_indexes(pool, db, table).await?,
                DriverBackend::Postgres(h) => {
                    postgres::list_table_indexes(h, db, schema, table).await?
                }
                DriverBackend::Sqlite(h) => sqlite::list_table_indexes(h, db, table).await?,
                DriverBackend::ClickHouse(h) => {
                    clickhouse::list_table_indexes(h, db, table).await?
                }
                DriverBackend::Mssql(h) => mssql::list_table_indexes(h, db, schema, table).await?,
                DriverBackend::Mongo(h) => mongo::list_table_indexes(h, db, table).await?,
                DriverBackend::Redis(_) => {
                    return Err(AppError::InvalidInput(
                        "list_table_indexes is not supported for Redis connections".into(),
                    ))
                }
            };
            let n = indexes.len();
            Ok((
                serde_json::to_value(indexes).unwrap_or(json!([])),
                format!("{n} indexes on {table}"),
            ))
        }
        "get_object_definition" => {
            let conn_id = req_str(args, "connection_id")?;
            let db = req_str(args, "database")?;
            let obj_type = req_str(args, "object_type")?.to_ascii_lowercase();
            let name = req_str(args, "name")?;
            let schema = opt_str(args, "schema");
            if !matches!(
                obj_type.as_str(),
                "table" | "view" | "procedure" | "function" | "trigger"
            ) {
                return Err(AppError::InvalidInput(format!(
                    "Unsupported object_type: '{obj_type}'"
                )));
            }
            let conn = mgr.ensure_connection(conn_id).await?;
            let def = if obj_type == "table" {
                match &conn.backend {
                    DriverBackend::Mysql(pool) => mysql::get_table_ddl(pool, db, name).await?,
                    DriverBackend::Postgres(h) => {
                        postgres::get_table_ddl(h, db, schema, name).await?
                    }
                    DriverBackend::Sqlite(h) => sqlite::get_table_ddl(h, db, name).await?,
                    DriverBackend::ClickHouse(h) => clickhouse::get_table_ddl(h, db, name).await?,
                    DriverBackend::Mssql(h) => mssql::get_table_ddl(h, db, schema, name).await?,
                    DriverBackend::Mongo(h) => mongo::get_table_ddl(h, db, name).await?,
                    DriverBackend::Redis(_) => {
                        return Err(AppError::InvalidInput(
                            "get_object_definition is not supported for Redis connections".into(),
                        ))
                    }
                }
            } else {
                match &conn.backend {
                    DriverBackend::Mysql(pool) => {
                        mysql::get_object_definition(pool, db, &obj_type, name).await?
                    }
                    DriverBackend::Postgres(h) => {
                        postgres::get_object_definition(h, db, schema, &obj_type, name).await?
                    }
                    DriverBackend::Sqlite(h) => {
                        sqlite::get_object_definition(h, db, &obj_type, name).await?
                    }
                    DriverBackend::ClickHouse(h) => {
                        clickhouse::get_object_definition(h, db, &obj_type, name).await?
                    }
                    DriverBackend::Mssql(h) => {
                        mssql::get_object_definition(h, db, schema, &obj_type, name).await?
                    }
                    _ => {
                        return Err(AppError::InvalidInput(
                            "get_object_definition for non-table objects is only supported for SQL engines".into(),
                        ))
                    }
                }
            };
            Ok((
                json!({
                    "object_type": obj_type,
                    "name": name,
                    "definition": def,
                }),
                format!("definition {obj_type} {name}"),
            ))
        }
        other => Err(AppError::InvalidInput(format!("Unknown MCP tool: '{other}'"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::UpsertConnectionRecord;

    async fn send_raw_http(port: u16, raw: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        String::from_utf8_lossy(&resp).to_string()
    }

    async fn post_mcp(port: u16, token: &str, body: &Value) -> (u16, String) {
        let payload = body.to_string();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let raw = send_raw_http(port, &req).await;
        let status_line = raw.lines().next().unwrap_or("");
        let code: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body_part = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (code, body_part.to_string())
    }

    fn make_test_manager(dir: &std::path::Path) -> (McpServerManager, Arc<LocalStorage>) {
        std::fs::create_dir_all(dir).unwrap();
        let vault = Arc::new(LocalVault::load_or_create(&dir.join("vault.key")).unwrap());
        let storage = Arc::new(LocalStorage::open(&dir.join("dbcat.db")).unwrap());
        let mgr = McpServerManager::new(vault, storage.clone(), ConnectionManager::new());
        (mgr, storage)
    }

    fn extract_hidden_input(html: &str, name: &str) -> String {
        let marker = format!("name=\"{name}\" value=\"");
        let start = html.find(&marker).unwrap() + marker.len();
        let end = html[start..].find('"').unwrap();
        html[start..start + end].to_string()
    }

    #[test]
    fn sha256_pkce_rfc7636_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_s256(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn oauth_redirect_uri_policy() {
        assert!(is_allowed_redirect_uri("http://127.0.0.1:4321/callback"));
        assert!(is_allowed_redirect_uri("http://localhost:8080/cb"));
        assert!(is_allowed_redirect_uri("http://[::1]:9000/cb"));
        assert!(is_allowed_redirect_uri("cursor://anysphere.cursor-retrieval/oauth"));
        assert!(is_allowed_redirect_uri("vscode://callback"));
        assert!(!is_allowed_redirect_uri("https://evil.example/callback"));
        assert!(!is_allowed_redirect_uri("http://evil.example:8080/cb"));
        assert!(!is_allowed_redirect_uri("http://127.0.0.1:8080/cb#frag"));
        assert!(!is_allowed_redirect_uri("http://127.0.0.1:80@evil.com/cb"));
        assert!(!is_allowed_redirect_uri("http://127.0.0.1\\@evil.com/cb"));
        assert!(!is_allowed_redirect_uri("http://127.0.0.1:0/cb"));
        assert!(!is_allowed_redirect_uri("javascript:alert(1)"));
    }

    #[tokio::test]
    async fn mcp_http_security_and_protocol_handshake() {
        let dir = std::env::temp_dir().join(format!("dbcat_mcp_sec_{}", Uuid::new_v4()));
        let (mgr, _storage) = make_test_manager(&dir);
        let token = mgr.ensure_token().unwrap();
        let port = mgr.start_on_port(0).await.unwrap();

        let (c_bad, _) = post_mcp(port, "wrong_token", &json!({"jsonrpc":"2.0","id":1,"method":"ping"})).await;
        assert_eq!(c_bad, 401);

        let origin_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        assert!(send_raw_http(port, &origin_req).await.starts_with("HTTP/1.1 403"));

        let host_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: attacker.evil:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        assert!(send_raw_http(port, &host_req).await.starts_with("HTTP/1.1 403"));

        let get_req = format!(
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        assert!(send_raw_http(port, &get_req).await.starts_with("HTTP/1.1 405"));
        let del_req = format!(
            "DELETE /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        assert!(send_raw_http(port, &del_req).await.starts_with("HTTP/1.1 204"));
        let nf_req = format!(
            "POST /other HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        assert!(send_raw_http(port, &nf_req).await.starts_with("HTTP/1.1 404"));

        let (c_init, init_body) = post_mcp(
            port,
            &token,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
        )
        .await;
        assert_eq!(c_init, 200);
        let init_json: Value = serde_json::from_str(&init_body).unwrap();
        assert_eq!(init_json["result"]["protocolVersion"], "2025-03-26");

        let (c_notif, _) = post_mcp(
            port,
            &token,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await;
        assert_eq!(c_notif, 202);

        let (c_list, list_body) = post_mcp(
            port,
            &token,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .await;
        assert_eq!(c_list, 200);
        let list_json: Value = serde_json::from_str(&list_body).unwrap();
        assert_eq!(list_json["result"]["tools"].as_array().unwrap().len(), 13);

        mgr.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mcp_oauth21_pkce_full_browser_flow() {
        let dir = std::env::temp_dir().join(format!("dbcat_mcp_oauth_{}", Uuid::new_v4()));
        let (mgr, _storage) = make_test_manager(&dir);
        let _ = mgr.ensure_token().unwrap();
        let port = mgr.start_on_port(0).await.unwrap();

        // 1. Unauthenticated /mcp returns 401 with RFC 9728 resource_metadata
        let unauth = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        let unauth_resp = send_raw_http(port, &unauth).await;
        assert!(unauth_resp.starts_with("HTTP/1.1 401"));
        assert!(unauth_resp.contains("resource_metadata="));

        // 2. Well-known metadata
        let prm = send_raw_http(
            port,
            &format!("GET /.well-known/oauth-protected-resource HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(prm.starts_with("HTTP/1.1 200"));
        let asm = send_raw_http(
            port,
            &format!("GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(asm.starts_with("HTTP/1.1 200") && asm.contains("S256"));

        // 3. Dynamic Client Registration (reject cross-origin first)
        let reg_payload = json!({
            "client_name": "Cursor IDE",
            "redirect_uris": ["http://127.0.0.1:54321/callback"]
        })
        .to_string();
        let bad_reg = send_raw_http(
            port,
            &format!(
                "POST /oauth/register HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reg_payload}",
                reg_payload.len()
            ),
        )
        .await;
        assert!(bad_reg.starts_with("HTTP/1.1 403"));
        let reg_resp = send_raw_http(
            port,
            &format!(
                "POST /oauth/register HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reg_payload}",
                reg_payload.len()
            ),
        )
        .await;
        assert!(reg_resp.starts_with("HTTP/1.1 201"));
        let reg_json: Value = serde_json::from_str(reg_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
        let client_id = reg_json["client_id"].as_str().unwrap();

        // 4. GET /oauth/authorize consent page
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256(verifier);
        let auth_get = format!(
            "GET /oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state=xyz123 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n",
            percent_encode(client_id),
            percent_encode("http://127.0.0.1:54321/callback"),
            percent_encode(&challenge)
        );
        let get_resp = send_raw_http(port, &auth_get).await;
        assert!(get_resp.starts_with("HTTP/1.1 200"));
        assert!(get_resp.contains("Cursor IDE"));
        let consent_id = extract_hidden_input(&get_resp, "consent_id");
        let csrf_token = extract_hidden_input(&get_resp, "csrf_token");

        let pairing_code = mgr.status().await.oauth_pairing_code.unwrap();

        // 5. Bad Origin, bad CSRF, and wrong pairing code must be rejected
        let bad_form = format!("consent_id={consent_id}&csrf_token=wrong&pairing_code={pairing_code}&decision=approve");
        let bad_origin = format!(
            "POST /oauth/authorize HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_form}",
            bad_form.len()
        );
        assert!(send_raw_http(port, &bad_origin).await.starts_with("HTTP/1.1 403"));
        let bad_csrf = format!(
            "POST /oauth/authorize HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_form}",
            bad_form.len()
        );
        assert!(send_raw_http(port, &bad_csrf).await.starts_with("HTTP/1.1 403"));

        // 6. Approve consent -> 302 with code + state
        let ok_form = format!("consent_id={consent_id}&csrf_token={csrf_token}&pairing_code={pairing_code}&decision=approve&read_only=1");
        let ok_post = format!(
            "POST /oauth/authorize HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_form}",
            ok_form.len()
        );
        let post_resp = send_raw_http(port, &ok_post).await;
        assert!(post_resp.starts_with("HTTP/1.1 302"));
        let loc = post_resp
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("location:"))
            .unwrap()
            .split_once(':')
            .unwrap()
            .1
            .trim();
        assert!(loc.starts_with("http://127.0.0.1:54321/callback?"));
        let q = parse_form_pairs(loc.split_once('?').unwrap().1);
        assert_eq!(q.get("state").map(String::as_str), Some("xyz123"));
        let code = q.get("code").unwrap().clone();

        // 7. Token exchange rejects wrong PKCE verifier (consumes code once)
        let bad_tok_body = format!(
            "grant_type=authorization_code&code={code}&client_id={client_id}&redirect_uri={}&code_verifier=wrong_verifier",
            percent_encode("http://127.0.0.1:54321/callback")
        );
        let bad_tok = send_raw_http(
            port,
            &format!(
                "POST /oauth/token HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_tok_body}",
                bad_tok_body.len()
            ),
        )
        .await;
        assert!(bad_tok.starts_with("HTTP/1.1 400"));

        // Re-authorize cleanly for happy-path token exchange
        let get_resp2 = send_raw_http(port, &auth_get).await;
        let cid2 = extract_hidden_input(&get_resp2, "consent_id");
        let csrf2 = extract_hidden_input(&get_resp2, "csrf_token");
        let ok_form2 = format!("consent_id={cid2}&csrf_token={csrf2}&pairing_code={pairing_code}&decision=approve&read_only=1");
        let post_resp2 = send_raw_http(
            port,
            &format!(
                "POST /oauth/authorize HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_form2}",
                ok_form2.len()
            ),
        )
        .await;
        let loc2 = post_resp2
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("location:"))
            .unwrap()
            .split_once(':')
            .unwrap()
            .1
            .trim();
        let code2 = parse_form_pairs(loc2.split_once('?').unwrap().1)
            .get("code")
            .unwrap()
            .clone();

        let tok_body = format!(
            "grant_type=authorization_code&code={code2}&client_id={client_id}&redirect_uri={}&code_verifier={verifier}",
            percent_encode("http://127.0.0.1:54321/callback")
        );
        let tok_resp = send_raw_http(
            port,
            &format!(
                "POST /oauth/token HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{tok_body}",
                tok_body.len()
            ),
        )
        .await;
        assert!(tok_resp.starts_with("HTTP/1.1 200"));
        let tok_json: Value = serde_json::from_str(tok_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
        let access_token = tok_json["access_token"].as_str().unwrap().to_string();

        // Replay of consumed code2 must fail
        let replay = send_raw_http(
            port,
            &format!(
                "POST /oauth/token HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{tok_body}",
                tok_body.len()
            ),
        )
        .await;
        assert!(replay.starts_with("HTTP/1.1 400"));

        // Missing redirect_uri on /oauth/token must fail
        let missing_ru_body = format!(
            "grant_type=authorization_code&code={code2}&client_id={client_id}&code_verifier={verifier}"
        );
        let missing_ru = send_raw_http(
            port,
            &format!(
                "POST /oauth/token HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{missing_ru_body}",
                missing_ru_body.len()
            ),
        )
        .await;
        assert!(missing_ru.starts_with("HTTP/1.1 400"));

        // 8. Call /mcp using OAuth token -> 200
        let (c_call, call_body) = post_mcp(
            port,
            &access_token,
            &json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"list_connections","arguments":{}}}),
        )
        .await;
        assert_eq!(c_call, 200);
        assert!(call_body.contains("connections"));

        let grants = mgr.list_oauth_grants().unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].client_name, "Cursor IDE");

        // 9. Revoke grant -> immediate 401
        assert!(mgr.revoke_oauth_grant(&grants[0].id).unwrap());
        let (c_revoked, _) = post_mcp(port, &access_token, &json!({"jsonrpc":"2.0","id":10,"method":"ping"})).await;
        assert_eq!(c_revoked, 401);

        mgr.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mcp_e2e_sqlite_tools_and_readonly_guard() {
        let dir = std::env::temp_dir().join(format!("dbcat_mcp_e2e_{}", Uuid::new_v4()));
        let (mgr, storage) = make_test_manager(&dir);
        let sqlite_path = dir.join("sample.db");
        {
            let conn = rusqlite::Connection::open(&sqlite_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 INSERT INTO users VALUES (1, 'Alice'), (2, 'Bob');
                 CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id));",
            )
            .unwrap();
        }
        storage
            .save_connection(
                &UpsertConnectionRecord {
                    id: "conn-sq".into(),
                    group_id: None,
                    name: "Local SQLite".into(),
                    db_type: "sqlite".into(),
                    host: sqlite_path.to_string_lossy().to_string(),
                    port: 0,
                    username: String::new(),
                    database_name: Some("main".into()),
                    color_tag: None,
                    read_only: false,
                    options_json: "{}".into(),
                },
                crate::storage::PasswordUpdate::Set(None),
                crate::storage::PasswordUpdate::Set(None),
                crate::storage::PasswordUpdate::Set(None),
            )
            .unwrap();

        let token = mgr.ensure_token().unwrap();
        let port = mgr.start_on_port(0).await.unwrap();

        let call = |name: &str, args: Value| {
            let t = token.clone();
            let tool_name = name.to_string();
            async move {
                let (code, body) = post_mcp(
                    port,
                    &t,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": tool_name, "arguments": args }
                    }),
                )
                .await;
                assert_eq!(code, 200);
                let v: Value = serde_json::from_str(&body).unwrap();
                let is_err = v["result"]["isError"].as_bool().unwrap_or(true);
                let text = v["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
                (is_err, text)
            }
        };

        let (e1, t1) = call("list_connections", json!({})).await;
        assert!(!e1 && t1.contains("conn-sq") && !t1.contains("encrypted_password"));

        let (e2, t2) = call("list_databases", json!({"connection_id":"conn-sq"})).await;
        assert!(!e2 && t2.contains("main"));

        let (e3, t3) = call("list_objects", json!({"connection_id":"conn-sq","database":"main"})).await;
        assert!(!e3 && t3.contains("users") && t3.contains("orders"));

        let (e4, t4) = call(
            "get_table_schema",
            json!({"connection_id":"conn-sq","database":"main","table":"orders"}),
        )
        .await;
        assert!(!e4 && t4.contains("user_id"));

        let (e5, t5) = call(
            "execute_sql",
            json!({"connection_id":"conn-sq","database":"main","sql":"SELECT id, name FROM users ORDER BY id;"}),
        )
        .await;
        assert!(!e5 && t5.contains("Alice"));

        let (e6, _) = call(
            "execute_sql",
            json!({"connection_id":"conn-sq","database":"main","sql":"INSERT INTO users VALUES (3, 'Mallory');"}),
        )
        .await;
        assert!(e6);

        let (e7, _) = call(
            "execute_sql",
            json!({"connection_id":"conn-sq","database":"main","sql":"DROP TABLE users;"}),
        )
        .await;
        assert!(e7);

        let (e8, t8) = call(
            "explain_sql",
            json!({"connection_id":"conn-sq","database":"main","sql":"SELECT * FROM users"}),
        )
        .await;
        assert!(!e8 && !t8.is_empty());

        let (e9, t9) = call(
            "get_er_diagram",
            json!({"connection_id":"conn-sq","database":"main"}),
        )
        .await;
        assert!(!e9 && t9.contains("1:N"));

        let (e10, t10) = call(
            "list_table_indexes",
            json!({"connection_id":"conn-sq","database":"main","table":"orders"}),
        )
        .await;
        assert!(!e10 && t10.starts_with('['));

        let (e11, t11) = call(
            "get_object_definition",
            json!({"connection_id":"conn-sq","database":"main","object_type":"table","name":"orders"}),
        )
        .await;
        assert!(!e11 && t11.contains("CREATE TABLE") && t11.contains("orders"));

        let logs = mgr.list_audit_logs().await;
        assert!(logs.len() >= 11);

        mgr.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
