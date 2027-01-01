use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::crypto::LocalVault;
use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::proxy::{connect_via_proxy, BoxedStream, NoCertificateVerification};
use crate::driver::{
    clickhouse, mongo, mssql, mysql, postgres, sqlite, DbType, ProxyConfig, TableDesignDraft,
};
use crate::error::AppError;
use crate::storage::LocalStorage;

pub const SETTING_AI_PROFILES: &str = "ai.profiles";
pub const SETTING_AI_SECRETS_ENC: &str = "ai.secrets_enc";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SCHEMA_BYTES: usize = 12 * 1024;
const MAX_CONTEXT_TABLES: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderKind {
    OpenaiCompatible,
    Ollama,
    Anthropic,
    Gemini,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredAiProfile {
    pub id: String,
    pub name: String,
    pub provider: AiProviderKind,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub accept_invalid_certs: bool,
}

fn default_temp() -> f32 {
    0.2
}

fn default_max_tokens() -> u32 {
    2048
}

fn default_timeout_secs() -> u64 {
    60
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AiProfileSecrets {
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub proxy_password: Option<String>,
}

impl Drop for AiProfileSecrets {
    fn drop(&mut self) {
        if let Some(ref mut k) = self.api_key {
            k.zeroize();
        }
        if let Some(ref mut p) = self.proxy_password {
            p.zeroize();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProfileSummary {
    pub id: String,
    pub name: String,
    pub provider: AiProviderKind,
    pub base_url: String,
    pub model: String,
    pub temperature: f32,
    pub max_tokens: u32,
    pub timeout_secs: u64,
    pub is_default: bool,
    pub proxy: ProxyConfig,
    pub accept_invalid_certs: bool,
    pub has_api_key: bool,
    pub has_proxy_password: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveAiProfileInput {
    pub id: Option<String>,
    pub name: String,
    pub provider: AiProviderKind,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    /// `None` keeps existing key; `Some("")` clears key; `Some(non_empty)` replaces key.
    pub api_key: Option<String>,
    pub proxy_password: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiTaskKind {
    Chat,
    GenerateSql,
    ExplainOrRewrite,
    FixSqlError,
    AnalyzeExplain,
    ReviewMigration,
    GenerateRedisCmd,
    GenerateMongoQuery,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiAssistRequest {
    pub profile_id: Option<String>,
    pub task: AiTaskKind,
    pub prompt: String,
    #[serde(default)]
    pub history: Vec<AiChatMessage>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub db_type: Option<String>,
    #[serde(default)]
    pub sql: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub explain_text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiStreamChunk {
    pub task_id: String,
    pub delta: String,
    pub done: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiAssistResponse {
    pub full_text: String,
    pub extracted_sql: Option<String>,
    pub included_tables: Vec<String>,
    pub cancelled: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiTestResult {
    pub reply: String,
    pub latency_ms: u64,
}

// ---------- Profile & Vault Persistence ----------

fn load_profiles(storage: &LocalStorage) -> Vec<StoredAiProfile> {
    let Ok(settings) = storage.get_all_settings() else {
        return Vec::new();
    };
    settings
        .get(SETTING_AI_PROFILES)
        .and_then(|s| serde_json::from_str::<Vec<StoredAiProfile>>(s).ok())
        .unwrap_or_default()
}

fn save_profiles(storage: &LocalStorage, profiles: &[StoredAiProfile]) -> Result<(), AppError> {
    let json = serde_json::to_string(profiles)
        .map_err(|e| AppError::InvalidInput(format!("Failed to serialize AI profiles: {e}")))?;
    storage.set_setting(SETTING_AI_PROFILES, &json)
}

fn load_secrets(
    storage: &LocalStorage,
    vault: &LocalVault,
) -> Result<HashMap<String, AiProfileSecrets>, AppError> {
    let settings = storage.get_all_settings()?;
    let Some(enc) = settings.get(SETTING_AI_SECRETS_ENC) else {
        return Ok(HashMap::new());
    };
    let mut raw = vault.decrypt_secret(enc)?;
    let parsed = serde_json::from_str::<HashMap<String, AiProfileSecrets>>(&raw).unwrap_or_default();
    raw.zeroize();
    Ok(parsed)
}

fn save_secrets(
    storage: &LocalStorage,
    vault: &LocalVault,
    map: &HashMap<String, AiProfileSecrets>,
) -> Result<(), AppError> {
    let mut raw = serde_json::to_string(map)
        .map_err(|e| AppError::InvalidInput(format!("Failed to serialize AI secrets: {e}")))?;
    let enc = vault.encrypt_secret(&raw)?;
    raw.zeroize();
    storage.set_setting(SETTING_AI_SECRETS_ENC, &enc)
}

pub fn list_ai_profiles(
    storage: &LocalStorage,
    vault: &LocalVault,
) -> Result<Vec<AiProfileSummary>, AppError> {
    let profiles = load_profiles(storage);
    let secrets = load_secrets(storage, vault).unwrap_or_default();
    Ok(profiles
        .into_iter()
        .map(|p| {
            let s = secrets.get(&p.id);
            AiProfileSummary {
                id: p.id,
                name: p.name,
                provider: p.provider,
                base_url: p.base_url,
                model: p.model,
                temperature: p.temperature,
                max_tokens: p.max_tokens,
                timeout_secs: p.timeout_secs,
                is_default: p.is_default,
                proxy: p.proxy,
                accept_invalid_certs: p.accept_invalid_certs,
                has_api_key: s
                    .and_then(|x| x.api_key.as_deref())
                    .is_some_and(|k| !k.is_empty()),
                has_proxy_password: s
                    .and_then(|x| x.proxy_password.as_deref())
                    .is_some_and(|k| !k.is_empty()),
            }
        })
        .collect())
}

fn validate_model_name(model: &str) -> Result<(), AppError> {
    let trimmed = model.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(AppError::InvalidInput(
            "Invalid model name: contains disallowed characters".into(),
        ));
    }
    Ok(())
}

pub fn save_ai_profile(
    storage: &LocalStorage,
    vault: &LocalVault,
    input: SaveAiProfileInput,
) -> Result<AiProfileSummary, AppError> {
    if input.name.trim().is_empty() {
        return Err(AppError::InvalidInput("Profile name cannot be empty".into()));
    }
    validate_model_name(&input.model)?;
    let parsed = parse_http_url(input.base_url.trim())?;
    let next_origin = (parsed.use_tls, parsed.host.to_ascii_lowercase(), parsed.port);

    let mut profiles = load_profiles(storage);
    let mut secrets = load_secrets(storage, vault)?;
    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    if let Some(existing) = profiles.iter().find(|p| p.id == id) {
        if let Ok(prev_parsed) = parse_http_url(&existing.base_url) {
            let prev_origin = (
                prev_parsed.use_tls,
                prev_parsed.host.to_ascii_lowercase(),
                prev_parsed.port,
            );
            let existing_has_key = secrets
                .get(&id)
                .and_then(|s| s.api_key.as_deref())
                .is_some_and(|k| !k.is_empty());
            if prev_origin != next_origin && existing_has_key && input.api_key.is_none() {
                return Err(AppError::InvalidInput(
                    "Endpoint origin changed; please re-enter or clear the API key".into(),
                ));
            }
        }
        let prev_proxy_ep = (
            existing.proxy.proxy_type,
            existing.proxy.host.trim().to_ascii_lowercase(),
            existing.proxy.port,
        );
        let next_proxy_ep = (
            input.proxy.proxy_type,
            input.proxy.host.trim().to_ascii_lowercase(),
            input.proxy.port,
        );
        let existing_has_ppw = secrets
            .get(&id)
            .and_then(|s| s.proxy_password.as_deref())
            .is_some_and(|k| !k.is_empty());
        if prev_proxy_ep != next_proxy_ep && existing_has_ppw && input.proxy_password.is_none() {
            return Err(AppError::InvalidInput(
                "Proxy endpoint changed; please re-enter or clear the proxy password".into(),
            ));
        }
    }

    let make_default = input.is_default || profiles.is_empty();
    if make_default {
        for p in &mut profiles {
            p.is_default = false;
        }
    }

    let entry = StoredAiProfile {
        id: id.clone(),
        name: input.name.trim().to_string(),
        provider: input.provider,
        base_url: input.base_url.trim().trim_end_matches('/').to_string(),
        model: input.model.trim().to_string(),
        temperature: input.temperature.clamp(0.0, 2.0),
        max_tokens: input.max_tokens.clamp(64, 16_384),
        timeout_secs: input.timeout_secs.clamp(5, 300),
        is_default: make_default,
        proxy: input.proxy,
        accept_invalid_certs: input.accept_invalid_certs,
    };

    if let Some(pos) = profiles.iter().position(|p| p.id == id) {
        profiles[pos] = entry.clone();
    } else {
        profiles.push(entry.clone());
    }

    let sec = secrets.entry(id.clone()).or_default();
    if let Some(key) = input.api_key {
        let trimmed = key.trim().to_string();
        sec.api_key = if trimmed.is_empty() { None } else { Some(trimmed) };
    }
    if let Some(ppw) = input.proxy_password {
        sec.proxy_password = if ppw.is_empty() { None } else { Some(ppw) };
    }

    let has_api_key = sec.api_key.as_deref().is_some_and(|k| !k.is_empty());
    let has_proxy_password = sec.proxy_password.as_deref().is_some_and(|k| !k.is_empty());

    save_profiles(storage, &profiles)?;
    save_secrets(storage, vault, &secrets)?;

    Ok(AiProfileSummary {
        id: entry.id,
        name: entry.name,
        provider: entry.provider,
        base_url: entry.base_url,
        model: entry.model,
        temperature: entry.temperature,
        max_tokens: entry.max_tokens,
        timeout_secs: entry.timeout_secs,
        is_default: entry.is_default,
        proxy: entry.proxy,
        accept_invalid_certs: entry.accept_invalid_certs,
        has_api_key,
        has_proxy_password,
    })
}

pub fn delete_ai_profile(
    storage: &LocalStorage,
    vault: &LocalVault,
    id: &str,
) -> Result<(), AppError> {
    let mut profiles = load_profiles(storage);
    let was_default = profiles.iter().any(|p| p.id == id && p.is_default);
    profiles.retain(|p| p.id != id);
    if was_default {
        if let Some(first) = profiles.first_mut() {
            first.is_default = true;
        }
    }
    let mut secrets = load_secrets(storage, vault)?;
    secrets.remove(id);
    save_profiles(storage, &profiles)?;
    save_secrets(storage, vault, &secrets)?;
    Ok(())
}

fn resolve_profile(
    storage: &LocalStorage,
    vault: &LocalVault,
    profile_id: Option<&str>,
) -> Result<(StoredAiProfile, AiProfileSecrets), AppError> {
    let profiles = load_profiles(storage);
    if profiles.is_empty() {
        return Err(AppError::NotFound(
            "No AI provider profile configured. Open AI Settings first.".into(),
        ));
    }
    let profile = match profile_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => profiles
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| AppError::NotFound(format!("AI profile not found: {id}")))?,
        None => profiles
            .iter()
            .find(|p| p.is_default)
            .cloned()
            .unwrap_or_else(|| profiles[0].clone()),
    };
    let mut secrets_map = load_secrets(storage, vault)?;
    let sec = secrets_map.remove(&profile.id).unwrap_or_default();
    Ok((profile, sec))
}

// ---------- URL Parser & Pure-Rust Streaming HTTP/HTTPS Client ----------

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub use_tls: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_http_url(raw: &str) -> Result<ParsedUrl, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(AppError::InvalidInput("Invalid URL: contains whitespace or control characters".into()));
    }
    let (use_tls, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(AppError::InvalidInput(
            "Base URL must start with http:// or https://".into(),
        ));
    };

    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(AppError::InvalidInput("Invalid URL host".into()));
    }

    let default_port = if use_tls { 443 } else { 80 };
    let (host, port) = if authority.starts_with('[') {
        let close = authority
            .find(']')
            .ok_or_else(|| AppError::InvalidInput("Invalid IPv6 URL host".into()))?;
        let h = authority[1..close].to_string();
        let tail = &authority[close + 1..];
        let p = if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| AppError::InvalidInput("Invalid URL port".into()))?
        } else if tail.is_empty() {
            default_port
        } else {
            return Err(AppError::InvalidInput("Invalid URL authority".into()));
        };
        (h, p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| AppError::InvalidInput("Invalid URL port".into()))?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), default_port)
    };

    if host.is_empty() || port == 0 {
        return Err(AppError::InvalidInput(
            "URL host and non-zero port are required".into(),
        ));
    }
    Ok(ParsedUrl {
        use_tls,
        host,
        port,
        path,
    })
}

#[allow(deprecated)]
fn build_tls_connector(accept_invalid: bool) -> Result<TlsConnector, AppError> {
    static VERIFIED: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    static INSECURE: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    let slot = if accept_invalid { &INSECURE } else { &VERIFIED };
    let res = slot.get_or_init(|| {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = if accept_invalid {
            ClientConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("AI TLS init failed: {e}"))?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(NoCertificateVerification(provider)))
                .with_no_client_auth()
        } else {
            let mut root_store = RootCertStore::empty();
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("AI TLS init failed: {e}"))?
                .with_root_certificates(root_store)
                .with_no_client_auth()
        };
        Ok(TlsConnector::from(Arc::new(cfg)))
    });
    res.clone().map_err(AppError::Driver)
}

async fn open_http_stream(
    parsed: &ParsedUrl,
    profile: &StoredAiProfile,
    secrets: &AiProfileSecrets,
    timeout: Duration,
) -> Result<BoxedStream, AppError> {
    let raw: BoxedStream = if profile.proxy.enabled {
        // Fail closed when proxy is enabled without a host instead of leaking traffic directly.
        if profile.proxy.host.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "AI proxy is enabled but proxy host is empty".into(),
            ));
        }
        connect_via_proxy(
            &profile.proxy,
            secrets.proxy_password.as_deref(),
            &parsed.host,
            parsed.port,
            timeout,
        )
        .await?
    } else {
        let tcp = tokio::time::timeout(timeout, TcpStream::connect((parsed.host.as_str(), parsed.port)))
            .await
            .map_err(|_| AppError::Driver(format!("AI request timed out after {}s", timeout.as_secs())))?
            .map_err(|e| AppError::Driver(format!("AI TCP connect failed: {e}")))?;
        let _ = tcp.set_nodelay(true);
        Box::new(tcp)
    };

    if !parsed.use_tls {
        return Ok(raw);
    }
    let connector = build_tls_connector(profile.accept_invalid_certs)?;
    let sni = ServerName::try_from(parsed.host.clone())
        .map_err(|e| AppError::InvalidInput(format!("Invalid TLS hostname: {e}")))?;
    let tls = tokio::time::timeout(timeout, connector.connect(sni, raw))
        .await
        .map_err(|_| AppError::Driver(format!("AI TLS handshake timed out after {}s", timeout.as_secs())))?
        .map_err(|e| AppError::Driver(format!("AI TLS handshake failed: {e}")))?;
    Ok(Box::new(tls))
}

fn validate_header_value(val: &str, label: &str) -> Result<(), AppError> {
    if val.contains('\r') || val.contains('\n') || val.contains('\0') {
        return Err(AppError::InvalidInput(format!(
            "Invalid {label}: contains control characters"
        )));
    }
    Ok(())
}

fn join_endpoint(base: &str, suffix: &str) -> String {
    if let Some((path_part, query_part)) = base.split_once('?') {
        format!(
            "{}{}?{}",
            path_part.trim_end_matches('/'),
            suffix,
            query_part
        )
    } else {
        format!("{}{}", base.trim_end_matches('/'), suffix)
    }
}

type HttpRequestSpec = (String, Vec<(String, String)>, String);

fn normalize_chat_history(raw: &[AiChatMessage]) -> Vec<AiChatMessage> {
    const MAX_HISTORY_TURNS: usize = 20;
    let mut kept: Vec<AiChatMessage> = Vec::with_capacity(MAX_HISTORY_TURNS);
    for m in raw.iter().rev() {
        let role = m.role.trim().to_ascii_lowercase();
        if role != "user" && role != "assistant" {
            continue;
        }
        let content = m.content.trim();
        if content.is_empty() {
            continue;
        }
        kept.push(AiChatMessage {
            role,
            content: content.to_string(),
        });
        if kept.len() >= MAX_HISTORY_TURNS {
            break;
        }
    }
    kept.reverse();
    kept
}

fn normalize_alternating_turns(
    history: &[AiChatMessage],
    user_prompt: &str,
) -> Vec<(&'static str, String)> {
    let mut turns: Vec<(&'static str, String)> = Vec::new();
    for msg in history {
        let role = if msg.role == "assistant" {
            "assistant"
        } else {
            "user"
        };
        if turns.is_empty() && role != "user" {
            continue;
        }
        if let Some(last) = turns.last_mut() {
            if last.0 == role {
                last.1.push_str("\n\n");
                last.1.push_str(&msg.content);
                continue;
            }
        }
        turns.push((role, msg.content.clone()));
    }
    if let Some(last) = turns.last_mut() {
        if last.0 == "user" {
            last.1.push_str("\n\n");
            last.1.push_str(user_prompt);
        } else {
            turns.push(("user", user_prompt.to_string()));
        }
    } else {
        turns.push(("user", user_prompt.to_string()));
    }
    turns
}

fn build_provider_request(
    profile: &StoredAiProfile,
    secrets: &AiProfileSecrets,
    system_prompt: &str,
    history: &[AiChatMessage],
    user_prompt: &str,
    max_tokens: u32,
) -> Result<HttpRequestSpec, AppError> {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    match profile.provider {
        AiProviderKind::OpenaiCompatible => {
            let url = if profile.base_url.ends_with("/chat/completions") {
                profile.base_url.clone()
            } else {
                join_endpoint(&profile.base_url, "/chat/completions")
            };
            if let Some(key) = secrets.api_key.as_deref().filter(|s| !s.is_empty()) {
                validate_header_value(key, "API key")?;
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            let mut messages = vec![json!({ "role": "system", "content": system_prompt })];
            for m in history {
                messages.push(json!({ "role": m.role, "content": m.content }));
            }
            messages.push(json!({ "role": "user", "content": user_prompt }));
            let body = json!({
                "model": profile.model,
                "messages": messages,
                "temperature": profile.temperature,
                "max_tokens": max_tokens,
                "stream": true
            })
            .to_string();
            Ok((url, headers, body))
        }
        AiProviderKind::Ollama => {
            let url = if profile.base_url.ends_with("/api/chat") {
                profile.base_url.clone()
            } else {
                join_endpoint(&profile.base_url, "/api/chat")
            };
            if let Some(key) = secrets.api_key.as_deref().filter(|s| !s.is_empty()) {
                validate_header_value(key, "API key")?;
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            let mut messages = vec![json!({ "role": "system", "content": system_prompt })];
            for m in history {
                messages.push(json!({ "role": m.role, "content": m.content }));
            }
            messages.push(json!({ "role": "user", "content": user_prompt }));
            let body = json!({
                "model": profile.model,
                "messages": messages,
                "options": {
                    "temperature": profile.temperature,
                    "num_predict": max_tokens
                },
                "stream": true
            })
            .to_string();
            Ok((url, headers, body))
        }
        AiProviderKind::Anthropic => {
            let url = if profile.base_url.ends_with("/messages") {
                profile.base_url.clone()
            } else {
                join_endpoint(&profile.base_url, "/v1/messages")
            };
            let key = secrets
                .api_key
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::InvalidInput("Anthropic profile requires an API key".into()))?;
            validate_header_value(key, "API key")?;
            headers.push(("x-api-key".into(), key.to_string()));
            headers.push(("anthropic-version".into(), "2023-06-01".into()));
            let messages: Vec<Value> = normalize_alternating_turns(history, user_prompt)
                .into_iter()
                .map(|(role, content)| json!({ "role": role, "content": content }))
                .collect();
            let body = json!({
                "model": profile.model,
                "system": system_prompt,
                "messages": messages,
                "temperature": profile.temperature,
                "max_tokens": max_tokens,
                "stream": true
            })
            .to_string();
            Ok((url, headers, body))
        }
        AiProviderKind::Gemini => {
            let key = secrets
                .api_key
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::InvalidInput("Gemini profile requires an API key".into()))?;
            validate_header_value(key, "API key")?;
            headers.push(("x-goog-api-key".into(), key.to_string()));
            validate_model_name(&profile.model)?;
            let url = format!(
                "{}/models/{}:streamGenerateContent?alt=sse",
                profile.base_url.trim_end_matches('/'),
                profile.model.trim()
            );
            let contents: Vec<Value> = normalize_alternating_turns(history, user_prompt)
                .into_iter()
                .map(|(role, content)| {
                    let gem_role = if role == "assistant" { "model" } else { "user" };
                    json!({ "role": gem_role, "parts": [{ "text": content }] })
                })
                .collect();
            let body = json!({
                "systemInstruction": { "parts": [{ "text": system_prompt }] },
                "contents": contents,
                "generationConfig": {
                    "temperature": profile.temperature,
                    "maxOutputTokens": max_tokens
                }
            })
            .to_string();
            Ok((url, headers, body))
        }
    }
}

fn parse_non_stream_body(provider: AiProviderKind, raw: &str) -> Option<String> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let ptr = match provider {
        AiProviderKind::OpenaiCompatible => "/choices/0/message/content",
        AiProviderKind::Ollama => "/message/content",
        AiProviderKind::Anthropic => "/content/0/text",
        AiProviderKind::Gemini => "/candidates/0/content/parts/0/text",
    };
    v.pointer(ptr)
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn parse_stream_line(provider: AiProviderKind, line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    match provider {
        AiProviderKind::Ollama => {
            let v: Value = serde_json::from_str(trimmed).ok()?;
            v.pointer("/message/content")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        }
        AiProviderKind::OpenaiCompatible => {
            let data = trimmed.strip_prefix("data:")?.trim();
            if data == "[DONE]" {
                return None;
            }
            let v: Value = serde_json::from_str(data).ok()?;
            v.pointer("/choices/0/delta/content")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        }
        AiProviderKind::Anthropic => {
            let data = trimmed.strip_prefix("data:")?.trim();
            let v: Value = serde_json::from_str(data).ok()?;
            if v.get("type").and_then(|t| t.as_str()) == Some("content_block_delta") {
                return v
                    .pointer("/delta/text")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
            }
            None
        }
        AiProviderKind::Gemini => {
            let data = trimmed.strip_prefix("data:")?.trim();
            let v: Value = serde_json::from_str(data).ok()?;
            v.pointer("/candidates/0/content/parts/0/text")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_http_completion<F>(
    profile: &StoredAiProfile,
    secrets: &AiProfileSecrets,
    system_prompt: &str,
    history: &[AiChatMessage],
    user_prompt: &str,
    max_tokens: u32,
    cancel_flag: &Arc<AtomicBool>,
    mut on_delta: F,
) -> Result<(String, bool), AppError>
where
    F: FnMut(&str),
{
    let (url, mut extra_headers, body) =
        build_provider_request(profile, secrets, system_prompt, history, user_prompt, max_tokens)?;
    let parsed = parse_http_url(&url)?;
    let timeout = Duration::from_secs(profile.timeout_secs.clamp(5, 300));
    let deadline = Instant::now() + timeout;
    let remaining_time = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    };
    let mut stream = open_http_stream(&parsed, profile, secrets, timeout).await?;

    let host_part = if parsed.host.contains(':') && !parsed.host.starts_with('[') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host.clone()
    };
    let host_hdr = if (parsed.use_tls && parsed.port == 443) || (!parsed.use_tls && parsed.port == 80) {
        host_part
    } else {
        format!("{host_part}:{}", parsed.port)
    };
    let mut req = format!(
        "POST {} HTTP/1.1\r\nHost: {host_hdr}\r\nAccept: text/event-stream, application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        parsed.path,
        body.len()
    );
    for (k, v) in &extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");

    let send_res = async {
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| AppError::Driver(format!("AI request write failed: {e}")))?;
        stream
            .write_all(body.as_bytes())
            .await
            .map_err(|e| AppError::Driver(format!("AI body write failed: {e}")))?;
        stream
            .flush()
            .await
            .map_err(|e| AppError::Driver(format!("AI request flush failed: {e}")))
    }
    .await;
    req.zeroize();
    for (_, v) in &mut extra_headers {
        v.zeroize();
    }
    send_res?;

    // Read response headers
    let mut buf = Vec::with_capacity(8192);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= 32 * 1024 {
            return Err(AppError::Driver("AI response header too large".into()));
        }
        let n = tokio::time::timeout(timeout, stream.read(&mut tmp))
            .await
            .map_err(|_| AppError::Driver(format!("AI response timed out after {}s", timeout.as_secs())))?
            .map_err(|e| AppError::Driver(format!("AI read failed: {e}")))?;
        if n == 0 {
            return Err(AppError::Driver("AI server closed connection unexpectedly".into()));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let status_code: u16 = head_str
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let is_chunked = head_str
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));

    let mut raw_body = buf[header_end + 4..].to_vec();

    if !(200..300).contains(&status_code) {
        // Read a small snippet of the error body
        while raw_body.len() < 4096 {
            let read_res = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut tmp)).await;
            match read_res {
                Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
                Ok(Ok(n)) => raw_body.extend_from_slice(&tmp[..n]),
            }
        }
        let snippet = String::from_utf8_lossy(&raw_body);
        return Err(AppError::Driver(format!(
            "AI API HTTP {status_code}: {}",
            snippet.chars().take(400).collect::<String>()
        )));
    }

    let mut full_text = String::new();
    let mut line_bytes: Vec<u8> = Vec::new();
    let mut non_stream_buf: Vec<u8> = Vec::new();
    let mut total_bytes = 0usize;
    let mut cancelled = false;
    let is_json_resp = head_str
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("content-type:") && l.to_ascii_lowercase().contains("application/json"));

    let mut feed_bytes = |chunk: &[u8]| {
        if is_json_resp && non_stream_buf.len() < MAX_RESPONSE_BYTES {
            let take = chunk.len().min(MAX_RESPONSE_BYTES - non_stream_buf.len());
            non_stream_buf.extend_from_slice(&chunk[..take]);
        }
        line_bytes.extend_from_slice(chunk);
        while let Some(pos) = line_bytes.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&line_bytes[..pos]).into_owned();
            line_bytes.drain(..=pos);
            if let Some(delta) = parse_stream_line(profile.provider, &line) {
                full_text.push_str(&delta);
                on_delta(&delta);
            }
        }
    };

    if is_chunked {
        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            if total_bytes > MAX_RESPONSE_BYTES {
                break;
            }
            let line_end = loop {
                if let Some(pos) = raw_body.windows(2).position(|w| w == b"\r\n") {
                    break Some(pos);
                }
                if raw_body.len() > 1024 {
                    return Err(AppError::Driver("AI chunk header line too large".into()));
                }
                let rem = remaining_time()
                    .ok_or_else(|| AppError::Driver("AI stream timed out".into()))?;
                let n = tokio::time::timeout(rem, stream.read(&mut tmp))
                    .await
                    .map_err(|_| AppError::Driver("AI stream timed out".into()))?
                    .map_err(|e| AppError::Driver(format!("AI stream read failed: {e}")))?;
                if n == 0 {
                    break None;
                }
                raw_body.extend_from_slice(&tmp[..n]);
            };
            let Some(line_end) = line_end else {
                break;
            };
            let sz_line = String::from_utf8_lossy(&raw_body[..line_end]).to_string();
            let sz_hex = sz_line.split(';').next().unwrap_or("").trim();
            let chunk_size = usize::from_str_radix(sz_hex, 16)
                .map_err(|_| AppError::Driver("Invalid chunk size from AI API".into()))?;
            if chunk_size > MAX_RESPONSE_BYTES
                || total_bytes.saturating_add(chunk_size) > MAX_RESPONSE_BYTES
            {
                return Err(AppError::Driver(
                    "AI stream response exceeds maximum size (4 MB)".into(),
                ));
            }
            raw_body.drain(..line_end + 2);
            if chunk_size == 0 {
                break;
            }
            while raw_body.len() < chunk_size + 2 {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let rem = remaining_time()
                    .ok_or_else(|| AppError::Driver("AI stream timed out".into()))?;
                let n = tokio::time::timeout(rem, stream.read(&mut tmp))
                    .await
                    .map_err(|_| AppError::Driver("AI stream timed out".into()))?
                    .map_err(|e| AppError::Driver(format!("AI stream read failed: {e}")))?;
                if n == 0 {
                    break;
                }
                raw_body.extend_from_slice(&tmp[..n]);
            }
            if cancelled {
                break;
            }
            let take = chunk_size.min(raw_body.len());
            total_bytes += take;
            feed_bytes(&raw_body[..take]);
            let drain_len = (chunk_size + 2).min(raw_body.len());
            raw_body.drain(..drain_len);
        }
    } else {
        if !raw_body.is_empty() {
            total_bytes += raw_body.len();
            feed_bytes(&raw_body);
            raw_body.clear();
        }
        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            if total_bytes > MAX_RESPONSE_BYTES {
                break;
            }
            let rem = remaining_time()
                .ok_or_else(|| AppError::Driver("AI stream timed out".into()))?;
            let n = tokio::time::timeout(rem, stream.read(&mut tmp))
                .await
                .map_err(|_| AppError::Driver("AI stream timed out".into()))?
                .map_err(|e| AppError::Driver(format!("AI stream read failed: {e}")))?;
            if n == 0 {
                break;
            }
            total_bytes += n;
            feed_bytes(&tmp[..n]);
        }
    }

    if !cancelled {
        if !line_bytes.is_empty() {
            let tail = String::from_utf8_lossy(&line_bytes).into_owned();
            if !tail.trim().is_empty() {
                if let Some(delta) = parse_stream_line(profile.provider, &tail) {
                    full_text.push_str(&delta);
                    on_delta(&delta);
                } else if full_text.is_empty() && !is_json_resp {
                    if let Some(fallback) = parse_non_stream_body(profile.provider, &tail) {
                        full_text.push_str(&fallback);
                        on_delta(&fallback);
                    }
                }
            }
        }
        if full_text.is_empty() && !non_stream_buf.is_empty() {
            let body_str = String::from_utf8_lossy(&non_stream_buf);
            if let Some(fallback) = parse_non_stream_body(profile.provider, &body_str) {
                full_text.push_str(&fallback);
                on_delta(&fallback);
            }
        }
    }

    Ok((full_text, cancelled))
}

// ---------- Privacy-First Schema Context & SQL Block Extractor ----------

fn extract_keywords(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 2)
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

pub fn format_schema_summary(drafts: &[TableDesignDraft]) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut included = Vec::new();
    for t in drafts {
        let mut block = format!("TABLE {}", t.name.trim());
        if !t.comment.trim().is_empty() {
            block.push_str(&format!(" -- {}", t.comment.trim()));
        }
        block.push('\n');
        for c in &t.columns {
            let mut flags = Vec::new();
            if c.primary_key {
                flags.push("PK");
            }
            if c.auto_increment {
                flags.push("AI");
            }
            if !c.nullable && !c.primary_key {
                flags.push("NOT NULL");
            }
            let flag_str = if flags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", flags.join(","))
            };
            let cmt = if c.comment.trim().is_empty() {
                String::new()
            } else {
                format!(" -- {}", c.comment.trim())
            };
            block.push_str(&format!("  - {} {}{}{}\n", c.name.trim(), c.column_type.trim(), flag_str, cmt));
        }
        for idx in &t.indexes {
            if !idx.columns.is_empty() {
                let uniq = if idx.unique { "UNIQUE " } else { "" };
                block.push_str(&format!(
                    "  * {}INDEX {} ({})\n",
                    uniq,
                    idx.name.trim(),
                    idx.columns.join(", ")
                ));
            }
        }
        for fk in &t.foreign_keys {
            block.push_str(&format!(
                "  -> FK ({}) REFERENCES {} ({})\n",
                fk.columns.join(", "),
                fk.ref_table.trim(),
                fk.ref_columns.join(", ")
            ));
        }
        if out.len() + block.len() > MAX_SCHEMA_BYTES {
            out.push_str("... (schema truncated)\n");
            break;
        }
        included.push(t.name.clone());
        out.push_str(&block);
    }
    (out, included)
}

/// Strictly loads schema metadata ONLY — zero business row data is ever queried.
pub async fn collect_schema_context(
    conn: &ActiveConnection,
    database: &str,
    schema: Option<&str>,
    hint_text: &str,
) -> Result<(String, Vec<String>), AppError> {
    if conn.db_type == DbType::Redis {
        return Ok((String::new(), Vec::new()));
    }
    let objs = match &conn.backend {
        DriverBackend::Mysql(pool) => mysql::list_database_objects(pool, database).await?,
        DriverBackend::Postgres(h) => postgres::list_database_objects(h, database, schema).await?,
        DriverBackend::Sqlite(h) => sqlite::list_database_objects(h, database).await?,
        DriverBackend::ClickHouse(h) => clickhouse::list_database_objects(h, database).await?,
        DriverBackend::Mssql(h) => mssql::list_database_objects(h, database, schema).await?,
        DriverBackend::Mongo(h) => mongo::list_database_objects(h, database).await?,
        DriverBackend::Redis(_) => return Ok((String::new(), Vec::new())),
    };
    let kw = extract_keywords(hint_text);
    let mut ranked: Vec<(usize, String)> = objs
        .tables
        .into_iter()
        .map(|t| {
            let lower = t.name.to_ascii_lowercase();
            let mut score = 0usize;
            for k in &kw {
                if lower == *k {
                    score += 10;
                } else if lower.contains(k.as_str()) {
                    score += 3;
                }
            }
            (score, t.name)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let chosen: Vec<String> = ranked
        .into_iter()
        .take(MAX_CONTEXT_TABLES)
        .map(|(_, n)| n)
        .collect();

    let mut drafts = Vec::with_capacity(chosen.len());
    for chunk in chosen.chunks(4) {
        let mut set = tokio::task::JoinSet::new();
        for name in chunk {
            let backend = conn.backend.clone();
            let db = database.to_string();
            let sch = schema.map(|s| s.to_string());
            let tbl = name.clone();
            set.spawn(async move {
                match backend {
                    DriverBackend::Mysql(pool) => mysql::get_table_design(&pool, &db, &tbl).await,
                    DriverBackend::Postgres(h) => {
                        postgres::get_table_design(&h, &db, sch.as_deref(), &tbl).await
                    }
                    DriverBackend::Sqlite(h) => sqlite::get_table_design(&h, &db, &tbl).await,
                    DriverBackend::ClickHouse(h) => {
                        let cols = clickhouse::list_table_columns(&h, &db, &tbl).await?;
                        let raw_idxs = clickhouse::list_table_indexes(&h, &db, &tbl)
                            .await
                            .unwrap_or_default();
                        let indexes = raw_idxs
                            .into_iter()
                            .map(|ix| crate::driver::IndexDesign {
                                original_name: Some(ix.name.clone()),
                                name: ix.name,
                                unique: false,
                                columns: ix.columns,
                                index_type: ix.index_type,
                            })
                            .collect();
                        Ok(TableDesignDraft {
                            name: tbl,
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
                            indexes,
                            foreign_keys: vec![],
                        })
                    }
                    DriverBackend::Mssql(h) => {
                        let cols = mssql::list_table_columns(&h, &db, sch.as_deref(), &tbl).await?;
                        Ok(TableDesignDraft {
                            name: tbl,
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
                        })
                    }
                    DriverBackend::Mongo(h) => {
                        let cols = mongo::list_table_columns(&h, &db, &tbl).await?;
                        Ok(TableDesignDraft {
                            name: tbl,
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
                                    default_value: None,
                                    comment: String::new(),
                                })
                                .collect(),
                            indexes: vec![],
                            foreign_keys: vec![],
                        })
                    }
                    DriverBackend::Redis(_) => unreachable!(),
                }
            });
        }
        while let Some(res) = set.join_next().await {
            if let Ok(Ok(draft)) = res {
                drafts.push(draft);
            }
        }
    }

    Ok(format_schema_summary(&drafts))
}

pub fn extract_primary_sql_block(markdown: &str) -> Option<String> {
    let mut rest = markdown;
    let mut fallback: Option<String> = None;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let nl = after.find('\n')?;
        let lang = after[..nl].trim().to_ascii_lowercase();
        let body_start = &after[nl + 1..];
        let end = body_start.find("```")?;
        let code = body_start[..end].trim().to_string();
        if !code.is_empty() {
            if matches!(
                lang.as_str(),
                "sql"
                    | "mysql"
                    | "mariadb"
                    | "postgresql"
                    | "postgres"
                    | "pgsql"
                    | "sqlite"
                    | "tsql"
                    | "mssql"
                    | "clickhouse"
                    | "redis"
                    | "json"
                    | "mongodb"
            ) {
                return Some(code);
            }
            if fallback.is_none() {
                fallback = Some(code);
            }
        }
        rest = &body_start[end + 3..];
    }
    fallback
}

fn build_prompts(
    req: &AiAssistRequest,
    schema_summary: &str,
) -> (String, String) {
    let lang = if req.locale.as_deref() == Some("zh-CN") {
        "Respond concisely in Simplified Chinese."
    } else {
        "Respond concisely in English."
    };
    let dialect = req.db_type.as_deref().unwrap_or("SQL");
    let ch_note = if dialect.eq_ignore_ascii_case("clickhouse") {
        " ClickHouse guidance: prefer filtering by ORDER BY/PARTITION BY keys for MergeTree pruning, \
         use ClickHouse-native functions (e.g., toStartOfDay, uniqExact, quantile), warn before using FINAL \
         on large tables, and warn clearly about heavyweight ALTER TABLE ... UPDATE/DELETE mutations."
    } else {
        ""
    };
    let system = format!(
        "You are DbCat AI, an expert database engineer assistant for {dialect}. \
         {lang} Only metadata (table/column/index/FK definitions) is provided — never assume unseen row values. \
         Always wrap the primary executable SQL or Redis command in a single fenced ```sql (or ```redis) code block. \
         Never recommend destructive commands without explicitly warning the user.{ch_note}"
    );

    let mut user = String::new();
    match req.task {
        AiTaskKind::Chat => {
            user.push_str("Task: Answer the user's database question concisely using the conversation history and schema metadata. Include executable SQL/commands in a fenced block when helpful.\n");
        }
        AiTaskKind::GenerateSql => {
            user.push_str("Task: Generate accurate, safe SQL for the user's request.\n");
        }
        AiTaskKind::ExplainOrRewrite => {
            user.push_str("Task: Explain, optimize, or rewrite the provided SQL according to the request.\n");
        }
        AiTaskKind::FixSqlError => {
            user.push_str("Task: Diagnose the SQL error, explain the root cause briefly, and provide the fixed SQL.\n");
        }
        AiTaskKind::AnalyzeExplain => {
            user.push_str("Task: Analyze the EXPLAIN execution plan, pinpoint bottlenecks (full scans, temp tables, filesort, missing indexes), and provide actionable CREATE INDEX or SQL rewrite statements.\n");
        }
        AiTaskKind::ReviewMigration => {
            user.push_str("Task: Review the schema migration SQL for lock risk, data-loss risk, index/FK ordering, and rollback guidance.\n");
        }
        AiTaskKind::GenerateRedisCmd => {
            user.push_str("Task: Translate the request into safe, accurate Redis commands (prefer SCAN over KEYS).\n");
        }
        AiTaskKind::GenerateMongoQuery => {
            user.push_str("Task: Generate a valid MongoDB Extended JSON filter object or aggregation pipeline JSON array wrapped in a ```json code block. Never use $out or $merge without warning.\n");
        }
    }

    if !req.prompt.trim().is_empty() {
        user.push_str(&format!("\nUser Request:\n{}\n", req.prompt.trim()));
    }
    if let Some(sql) = req.sql.as_deref().filter(|s| !s.trim().is_empty()) {
        user.push_str(&format!("\nSQL:\n```sql\n{}\n```\n", sql.trim()));
    }
    if let Some(err) = req.error_message.as_deref().filter(|s| !s.trim().is_empty()) {
        user.push_str(&format!("\nError Message:\n{}\n", err.trim()));
    }
    if let Some(exp) = req.explain_text.as_deref().filter(|s| !s.trim().is_empty()) {
        user.push_str(&format!("\nEXPLAIN Plan:\n{}\n", exp.trim()));
    }
    if !schema_summary.is_empty() {
        user.push_str(&format!("\nSchema Metadata (no row data):\n{schema_summary}\n"));
    }

    (system, user)
}

// ---------- Public Operations ----------

pub async fn test_ai_profile(
    storage: &LocalStorage,
    vault: &LocalVault,
    profile_id: &str,
) -> Result<AiTestResult, AppError> {
    let (profile, secrets) = resolve_profile(storage, vault, Some(profile_id))?;
    let cancel = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let (text, _) = stream_http_completion(
        &profile,
        &secrets,
        "Reply briefly with OK.",
        &[],
        "Ping",
        32,
        &cancel,
        |_| {},
    )
    .await?;
    Ok(AiTestResult {
        reply: text.trim().chars().take(120).collect(),
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn run_ai_assist<F>(
    storage: &LocalStorage,
    vault: &LocalVault,
    conn: Option<&ActiveConnection>,
    request: &AiAssistRequest,
    cancel_flag: &Arc<AtomicBool>,
    mut on_delta: F,
) -> Result<AiAssistResponse, AppError>
where
    F: FnMut(&str),
{
    let history = normalize_chat_history(&request.history);
    let history_bytes: usize = history.iter().map(|m| m.content.len()).sum();
    let req_bytes = request.prompt.len()
        + history_bytes
        + request.sql.as_deref().map_or(0, str::len)
        + request.error_message.as_deref().map_or(0, str::len)
        + request.explain_text.as_deref().map_or(0, str::len);
    if req_bytes > 512_000 {
        return Err(AppError::InvalidInput(
            "AI request context exceeds maximum allowed size (512 KB)".into(),
        ));
    }

    let (profile, secrets) = resolve_profile(storage, vault, request.profile_id.as_deref())?;
    let started = Instant::now();

    let (schema_summary, included_tables) = if let (Some(c), Some(db)) = (
        conn,
        request.database.as_deref().filter(|s| !s.trim().is_empty()),
    ) {
        let hist_hint = history
            .iter()
            .rev()
            .take(4)
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let hint = format!(
            "{} {} {} {}",
            request.prompt,
            hist_hint,
            request.sql.as_deref().unwrap_or(""),
            request.error_message.as_deref().unwrap_or("")
        );
        collect_schema_context(c, db, request.schema.as_deref(), &hint)
            .await
            .unwrap_or_default()
    } else {
        (String::new(), Vec::new())
    };

    let (system_prompt, user_prompt) = build_prompts(request, &schema_summary);
    let (full_text, cancelled) = stream_http_completion(
        &profile,
        &secrets,
        &system_prompt,
        &history,
        &user_prompt,
        profile.max_tokens,
        cancel_flag,
        |delta| on_delta(delta),
    )
    .await?;
    let extracted_sql = extract_primary_sql_block(&full_text);

    Ok(AiAssistResponse {
        full_text,
        extracted_sql,
        included_tables,
        cancelled,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{ColumnDesign, ForeignKeyDesign};
    use tokio::net::TcpListener;

    #[test]
    fn parses_http_urls_and_rejects_crlf() {
        let u1 = parse_http_url("https://api.openai.com/v1").unwrap();
        assert!(u1.use_tls && u1.host == "api.openai.com" && u1.port == 443 && u1.path == "/v1");

        let u2 = parse_http_url("http://127.0.0.1:11434").unwrap();
        assert!(!u2.use_tls && u2.host == "127.0.0.1" && u2.port == 11434 && u2.path == "/");

        assert!(parse_http_url("ftp://example.com").is_err());
        assert!(parse_http_url("http://evil.com\r\nX-Injected: 1").is_err());
        assert!(parse_http_url("http://user:pass@example.com").is_err());
        assert!(validate_model_name("gemini-2.5-flash").is_ok());
        assert!(validate_model_name("qwen2.5-coder:7b").is_ok());
        assert!(validate_model_name("../evil?key=x").is_err());
        assert!(validate_model_name("gpt-4\r\nX: 1").is_err());
    }

    #[test]
    fn extracts_sql_block_and_builds_schema_summary() {
        let md = "Here is the query:\n```sql\nSELECT * FROM users LIMIT 10;\n```\nDone.";
        assert_eq!(
            extract_primary_sql_block(md).as_deref(),
            Some("SELECT * FROM users LIMIT 10;")
        );

        let draft = TableDesignDraft {
            name: "orders".into(),
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: "Customer orders".into(),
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
                    name: "user_id".into(),
                    column_type: "bigint".into(),
                    nullable: false,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    comment: String::new(),
                },
            ],
            indexes: vec![],
            foreign_keys: vec![ForeignKeyDesign {
                original_name: None,
                name: "fk_u".into(),
                columns: vec!["user_id".into()],
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                on_update: "RESTRICT".into(),
            }],
        };
        let (s, included) = format_schema_summary(&[draft]);
        assert_eq!(included, vec!["orders"]);
        assert!(s.contains("TABLE orders -- Customer orders"));
        assert!(s.contains("id bigint [PK,AI]"));
        assert!(s.contains("-> FK (user_id) REFERENCES users (id)"));
        assert_eq!(
            extract_primary_sql_block("Here:\n```json\n[{\"$limit\":5}]\n```").as_deref(),
            Some("[{\"$limit\":5}]")
        );
    }

    #[tokio::test]
    async fn streams_openai_sse_and_ollama_ndjson_from_mock_server() {
        // 1. OpenAI SSE chunked mock server
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"```sql\\n\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"SELECT 1;\\n```\"}}]}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{sse}\r\n0\r\n\r\n",
                sse.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
            let _ = s.flush().await;
        });

        let openai_profile = StoredAiProfile {
            id: "p1".into(),
            name: "Mock OpenAI".into(),
            provider: AiProviderKind::OpenaiCompatible,
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: "gpt-mock".into(),
            temperature: 0.1,
            max_tokens: 256,
            timeout_secs: 10,
            is_default: true,
            proxy: ProxyConfig::default(),
            accept_invalid_certs: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let mut chunks = Vec::new();
        let (text, cancelled) = stream_http_completion(
            &openai_profile,
            &AiProfileSecrets {
                api_key: Some("sk-test".into()),
                proxy_password: None,
            },
            "sys",
            &[],
            "usr",
            128,
            &cancel,
            |d| chunks.push(d.to_string()),
        )
        .await
        .unwrap();
        assert!(!cancelled);
        assert_eq!(chunks.len(), 2);
        assert_eq!(extract_primary_sql_block(&text).as_deref(), Some("SELECT 1;"));

        // 2. Ollama NDJSON mock server
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port2 = listener2.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener2.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let body = "{\"message\":{\"content\":\"SELECT \"},\"done\":false}\n{\"message\":{\"content\":\"2;\"},\"done\":true}\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
            let _ = s.flush().await;
        });
        let ollama_profile = StoredAiProfile {
            base_url: format!("http://127.0.0.1:{port2}"),
            provider: AiProviderKind::Ollama,
            model: "qwen2.5-coder".into(),
            ..openai_profile
        };
        let (text2, _) = stream_http_completion(
            &ollama_profile,
            &AiProfileSecrets::default(),
            "sys",
            &[],
            "usr",
            128,
            &cancel,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(text2, "SELECT 2;");

        // 3. Multi-byte UTF-8 split across chunks + non-streaming JSON fallback
        let listener3 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port3 = listener3.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener3.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let json_body = "{\"choices\":[{\"message\":{\"content\":\"查询结果: SELECT 3;\"}}]}";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                json_body.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
            let raw = json_body.as_bytes();
            let split = raw.iter().position(|&b| b >= 0x80).unwrap() + 1;
            s.write_all(&raw[..split]).await.unwrap();
            let _ = s.flush().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            s.write_all(&raw[split..]).await.unwrap();
            let _ = s.flush().await;
        });
        let p3 = StoredAiProfile {
            base_url: format!("http://127.0.0.1:{port3}/v1"),
            provider: AiProviderKind::OpenaiCompatible,
            ..ollama_profile
        };
        let (text3, _) = stream_http_completion(
            &p3,
            &AiProfileSecrets::default(),
            "sys",
            &[],
            "usr",
            128,
            &cancel,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(text3, "查询结果: SELECT 3;");
    }

    #[test]
    fn builds_multiturn_requests_and_clickhouse_prompt() {
        let history = normalize_chat_history(&[
            AiChatMessage { role: "assistant".into(), content: "orphan".into() },
            AiChatMessage { role: "user".into(), content: "first q".into() },
            AiChatMessage { role: "user".into(), content: "second q".into() },
            AiChatMessage { role: "assistant".into(), content: "first a".into() },
            AiChatMessage { role: "system".into(), content: "ignored".into() },
        ]);
        assert_eq!(history.len(), 4);

        let base = StoredAiProfile {
            id: "p".into(),
            name: "n".into(),
            provider: AiProviderKind::OpenaiCompatible,
            base_url: "http://127.0.0.1:8080/v1".into(),
            model: "m".into(),
            temperature: 0.1,
            max_tokens: 256,
            timeout_secs: 30,
            is_default: true,
            proxy: ProxyConfig::default(),
            accept_invalid_certs: false,
        };
        let sec = AiProfileSecrets { api_key: Some("k".into()), proxy_password: None };

        let (_, _, oa_body) = build_provider_request(&base, &sec, "SYS", &history, "FINAL", 128).unwrap();
        let oa_v: Value = serde_json::from_str(&oa_body).unwrap();
        assert_eq!(oa_v["messages"].as_array().unwrap().len(), 6);

        let ant = StoredAiProfile { provider: AiProviderKind::Anthropic, ..base.clone() };
        let (_, _, ant_body) = build_provider_request(&ant, &sec, "SYS", &history, "FINAL", 128).unwrap();
        let ant_v: Value = serde_json::from_str(&ant_body).unwrap();
        let ant_msgs = ant_v["messages"].as_array().unwrap();
        assert_eq!(ant_msgs[0]["role"], "user");
        assert!(ant_msgs[0]["content"].as_str().unwrap().contains("first q"));
        assert!(ant_msgs[0]["content"].as_str().unwrap().contains("second q"));
        assert_eq!(ant_msgs[1]["role"], "assistant");
        assert_eq!(ant_msgs[2]["role"], "user");

        let gem = StoredAiProfile { provider: AiProviderKind::Gemini, ..base };
        let (_, _, gem_body) = build_provider_request(&gem, &sec, "SYS", &history, "FINAL", 128).unwrap();
        let gem_v: Value = serde_json::from_str(&gem_body).unwrap();
        let gem_contents = gem_v["contents"].as_array().unwrap();
        assert_eq!(gem_contents.len(), 3);
        assert_eq!(gem_contents[0]["role"], "user");
        assert_eq!(gem_contents[1]["role"], "model");
        assert_eq!(gem_contents[2]["role"], "user");

        let req = AiAssistRequest {
            profile_id: None,
            task: AiTaskKind::Chat,
            prompt: "count events".into(),
            history: vec![],
            locale: Some("en-US".into()),
            connection_id: None,
            database: Some("analytics".into()),
            schema: None,
            db_type: Some("clickhouse".into()),
            sql: None,
            error_message: None,
            explain_text: None,
        };
        let (sys, _) = build_prompts(&req, "");
        assert!(sys.contains("MergeTree"));
        assert!(sys.contains("ORDER BY/PARTITION BY"));
    }
}
