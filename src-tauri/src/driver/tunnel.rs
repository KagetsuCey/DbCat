use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use russh::client::{self, Handle, Handler};
use russh::keys::{load_secret_key, HashAlg, PrivateKeyWithHashAlg};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex, Semaphore};
use tokio::task::{JoinHandle, JoinSet};

use crate::driver::proxy;
use crate::driver::{ConnectionConfig, SshAuthType};
use crate::error::AppError;

const MAX_FORWARD_CONNS: usize = 64;
const DIRECT_TCPIP_TIMEOUT: Duration = Duration::from_secs(15);

static KNOWN_HOSTS_PATH: OnceLock<PathBuf> = OnceLock::new();
static KNOWN_HOSTS_LOCK: OnceLock<std::sync::Mutex<BTreeMap<String, String>>> = OnceLock::new();

/// Configures the portable JSON file used for TOFU SSH host-key verification.
pub fn init_known_hosts_path(path: PathBuf) {
    let _ = KNOWN_HOSTS_PATH.set(path);
}

fn known_hosts_store() -> &'static std::sync::Mutex<BTreeMap<String, String>> {
    KNOWN_HOSTS_LOCK.get_or_init(|| {
        let initial = KNOWN_HOSTS_PATH
            .get()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
            .unwrap_or_default();
        std::sync::Mutex::new(initial)
    })
}

fn persist_known_hosts(path: &Path, map: &BTreeMap<String, String>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(map) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json.as_bytes()).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

/// Trust-On-First-Use (TOFU) host key check. Returns `Ok(())` when newly recorded or matched,
/// and `Err` when the server presents a changed fingerprint (possible MITM).
fn verify_or_record_host_key(
    endpoint: &str,
    fingerprint: &str,
    path_override: Option<&Path>,
) -> Result<(), String> {
    let mut map = known_hosts_store()
        .lock()
        .map_err(|_| "SSH known_hosts lock poisoned".to_string())?;
    if let Some(existing) = map.get(endpoint) {
        if existing == fingerprint {
            return Ok(());
        }
        return Err(format!(
            "SSH host key mismatch for {endpoint}: expected {existing}, got {fingerprint}. Refusing connection (possible MITM). Remove entry from ssh_known_hosts.json if the server was intentionally reprovisioned."
        ));
    }
    map.insert(endpoint.to_string(), fingerprint.to_string());
    if let Some(p) = path_override.or_else(|| KNOWN_HOSTS_PATH.get().map(PathBuf::as_path)) {
        persist_known_hosts(p, &map);
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SshKnownHost {
    pub endpoint: String,
    pub fingerprint: String,
}

pub fn list_known_hosts() -> Result<Vec<SshKnownHost>, AppError> {
    let map = known_hosts_store()
        .lock()
        .map_err(|_| AppError::Storage("SSH known_hosts lock poisoned".into()))?;
    Ok(map
        .iter()
        .map(|(endpoint, fingerprint)| SshKnownHost {
            endpoint: endpoint.clone(),
            fingerprint: fingerprint.clone(),
        })
        .collect())
}

fn remove_known_host_with_path(
    endpoint: &str,
    path_override: Option<&Path>,
) -> Result<bool, AppError> {
    let key = endpoint.trim().to_ascii_lowercase();
    if key.is_empty() {
        return Err(AppError::InvalidInput(
            "SSH host endpoint cannot be empty".into(),
        ));
    }
    let mut map = known_hosts_store()
        .lock()
        .map_err(|_| AppError::Storage("SSH known_hosts lock poisoned".into()))?;
    let removed = map.remove(&key).is_some() || map.remove(endpoint.trim()).is_some();
    if removed {
        if let Some(p) = path_override.or_else(|| KNOWN_HOSTS_PATH.get().map(PathBuf::as_path)) {
            persist_known_hosts(p, &map);
        }
    }
    Ok(removed)
}

pub fn remove_known_host(endpoint: &str) -> Result<bool, AppError> {
    remove_known_host_with_path(endpoint, None)
}

fn clear_known_hosts_with_path(path_override: Option<&Path>) -> Result<usize, AppError> {
    let mut map = known_hosts_store()
        .lock()
        .map_err(|_| AppError::Storage("SSH known_hosts lock poisoned".into()))?;
    let count = map.len();
    map.clear();
    if let Some(p) = path_override.or_else(|| KNOWN_HOSTS_PATH.get().map(PathBuf::as_path)) {
        persist_known_hosts(p, &map);
    }
    Ok(count)
}

pub fn clear_known_hosts() -> Result<usize, AppError> {
    clear_known_hosts_with_path(None)
}

struct ClientHandler {
    endpoint: String,
    mismatch_error: Arc<std::sync::Mutex<Option<String>>>,
}

impl Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fp = match server_public_key {
            russh::keys::PublicKeyOrCertificate::PublicKey { key: pk, .. } => {
                pk.fingerprint(HashAlg::Sha256).to_string()
            }
            russh::keys::PublicKeyOrCertificate::Certificate(cert) => {
                cert.public_key().fingerprint(HashAlg::Sha256).to_string()
            }
        };
        match verify_or_record_host_key(&self.endpoint, &fp, None) {
            Ok(()) => Ok(true),
            Err(msg) => {
                tracing::warn!("{msg}");
                if let Ok(mut guard) = self.mismatch_error.lock() {
                    *guard = Some(msg);
                }
                Ok(false)
            }
        }
    }
}

pub struct TunnelHandle {
    pub local_port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl TunnelHandle {
    pub async fn last_error(&self) -> Option<String> {
        self.last_error.lock().await.clone()
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut self.task).await;
    }
}

impl Drop for TunnelHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

async fn establish_ssh_session(
    config: &ConnectionConfig,
    timeout: Duration,
) -> Result<Arc<Handle<ClientHandler>>, AppError> {
    let ssh = &config.options.ssh;
    if ssh.host.trim().is_empty() || ssh.port == 0 || ssh.username.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "SSH host, port, and username are required".into(),
        ));
    }

    let mut ssh_cfg = client::Config::default();
    ssh_cfg.inactivity_timeout = Some(Duration::from_secs(600));
    ssh_cfg.keepalive_interval = Some(Duration::from_secs(30));
    let ssh_cfg = Arc::new(ssh_cfg);

    let endpoint = format!("{}:{}", ssh.host.trim().to_ascii_lowercase(), ssh.port);
    let mismatch_error: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let handler = ClientHandler {
        endpoint,
        mismatch_error: mismatch_error.clone(),
    };

    let map_conn_err = |prefix: &str, e: russh::Error| {
        if let Ok(guard) = mismatch_error.lock() {
            if let Some(ref msg) = *guard {
                return AppError::Driver(msg.clone());
            }
        }
        AppError::Driver(format!("{prefix}: {e}"))
    };

    let mut session = if config.options.proxy.enabled {
        let proxied = proxy::connect_via_proxy(
            &config.options.proxy,
            config.proxy_password.as_deref(),
            ssh.host.trim(),
            ssh.port,
            timeout,
        )
        .await?;
        tokio::time::timeout(
            timeout,
            client::connect_stream(ssh_cfg, proxied, handler),
        )
        .await
        .map_err(|_| AppError::Driver(format!("SSH handshake timed out after {}s", timeout.as_secs())))?
        .map_err(|e| map_conn_err("SSH connection over proxy failed", e))?
    } else {
        let addr = (ssh.host.trim(), ssh.port);
        tokio::time::timeout(timeout, client::connect(ssh_cfg, addr, handler))
            .await
            .map_err(|_| {
                AppError::Driver(format!("SSH connection timed out after {}s", timeout.as_secs()))
            })?
            .map_err(|e| map_conn_err("SSH connection failed", e))?
    };

    let auth_res = match ssh.auth_type {
        SshAuthType::Password => {
            let password = config.ssh_secret.as_deref().unwrap_or("");
            session
                .authenticate_password(ssh.username.trim(), password)
                .await
                .map_err(|e| AppError::Driver(format!("SSH password auth error: {e}")))?
        }
        SshAuthType::PrivateKey => {
            let key_path = ssh
                .private_key_path
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| {
                    AppError::InvalidInput("SSH private key path is required".into())
                })?
                .trim()
                .to_string();
            let passphrase = config
                .ssh_secret
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let key_pair = tokio::task::spawn_blocking(move || {
                load_secret_key(&key_path, passphrase.as_deref())
            })
            .await
            .map_err(|e| AppError::Driver(format!("SSH key loader task failed: {e}")))?
            .map_err(|e| AppError::Driver(format!("Failed to load SSH private key: {e}")))?;
            let hash_alg = session
                .best_supported_rsa_hash()
                .await
                .map_err(|e| AppError::Driver(format!("SSH RSA hash query failed: {e}")))?
                .flatten();
            let key_with_hash = PrivateKeyWithHashAlg::new(Arc::new(key_pair), hash_alg);
            session
                .authenticate_publickey(ssh.username.trim(), key_with_hash)
                .await
                .map_err(|e| AppError::Driver(format!("SSH publickey auth error: {e}")))?
        }
    };

    if !auth_res.success() {
        return Err(AppError::Driver("SSH authentication rejected".into()));
    }

    Ok(Arc::new(session))
}

/// Starts a local TCP forwarder on `127.0.0.1:0` when Proxy and/or SSH Tunnel is enabled.
/// - Proxy only: forwards every accepted local socket through HTTP/HTTPS/SOCKS5 proxy to DB.
/// - SSH only: establishes SSH session and forwards via `direct-tcpip`.
/// - Both enabled: chains SSH session through the Proxy, then forwards DB via `direct-tcpip`.
pub async fn start_forwarder(config: &ConnectionConfig) -> Result<Option<TunnelHandle>, AppError> {
    let use_proxy = config.options.proxy.enabled;
    let use_ssh = config.options.ssh.enabled;

    if !use_proxy && !use_ssh {
        return Ok(None);
    }

    if use_proxy {
        proxy::validate_proxy_host(
            config.options.proxy.host.trim(),
            config.options.proxy.port,
            "Proxy",
        )?;
    }

    let timeout = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let target_host = config.host.trim().to_string();
    let target_port = config.port;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| AppError::Driver(format!("Failed to bind local forwarder port: {e}")))?;
    let local_port = listener
        .local_addr()
        .map_err(|e| AppError::Driver(format!("Failed to read local forwarder port: {e}")))?
        .port();

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let err_slot = last_error.clone();

    if use_ssh {
        let session = establish_ssh_session(config, timeout).await?;
        let sem = Arc::new(Semaphore::new(MAX_FORWARD_CONNS));
        let task = tokio::spawn(async move {
            let mut relays = JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        relays.abort_all();
                        let _ = session.disconnect(russh::Disconnect::ByApplication, "", "en").await;
                        break;
                    }
                    Some(_) = relays.join_next(), if !relays.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((mut inbound, _)) = accepted else { break; };
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            continue;
                        };
                        let _ = inbound.set_nodelay(true);
                        let sess = session.clone();
                        let host = target_host.clone();
                        let err_ref = err_slot.clone();
                        relays.spawn(async move {
                            let _permit = permit;
                            let open_res = tokio::time::timeout(
                                DIRECT_TCPIP_TIMEOUT,
                                sess.channel_open_direct_tcpip(host, target_port as u32, "127.0.0.1", 0),
                            )
                            .await;
                            match open_res {
                                Ok(Ok(channel)) => {
                                    let mut stream = channel.into_stream();
                                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut stream).await;
                                }
                                Ok(Err(e)) => {
                                    let msg = format!("SSH tunnel forward failed: {e}");
                                    tracing::warn!("{msg}");
                                    let mut guard = err_ref.lock().await;
                                    if guard.is_none() {
                                        *guard = Some(msg);
                                    }
                                }
                                Err(_) => {
                                    let msg = "SSH tunnel direct-tcpip timed out".to_string();
                                    tracing::warn!("{msg}");
                                    let mut guard = err_ref.lock().await;
                                    if guard.is_none() {
                                        *guard = Some(msg);
                                    }
                                }
                            }
                        });
                    }
                }
            }
        });

        Ok(Some(TunnelHandle {
            local_port,
            shutdown_tx: Some(shutdown_tx),
            task,
            last_error,
        }))
    } else {
        let proxy_cfg = config.options.proxy.clone();
        let proxy_password = config.proxy_password.clone();
        let sem = Arc::new(Semaphore::new(MAX_FORWARD_CONNS));
        let task = tokio::spawn(async move {
            let mut relays = JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        relays.abort_all();
                        break;
                    }
                    Some(_) = relays.join_next(), if !relays.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((mut inbound, _)) = accepted else { break; };
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            continue;
                        };
                        let _ = inbound.set_nodelay(true);
                        let pcfg = proxy_cfg.clone();
                        let ppw = proxy_password.clone();
                        let host = target_host.clone();
                        let err_ref = err_slot.clone();
                        relays.spawn(async move {
                            let _permit = permit;
                            match proxy::connect_via_proxy(
                                &pcfg,
                                ppw.as_deref(),
                                &host,
                                target_port,
                                timeout,
                            )
                            .await
                            {
                                Ok(mut remote) => {
                                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut remote).await;
                                }
                                Err(e) => {
                                    let msg = format!("Proxy forward failed: {e}");
                                    tracing::warn!("{msg}");
                                    let mut guard = err_ref.lock().await;
                                    if guard.is_none() {
                                        *guard = Some(msg);
                                    }
                                }
                            }
                        });
                    }
                }
            }
        });

        Ok(Some(TunnelHandle {
            local_port,
            shutdown_tx: Some(shutdown_tx),
            task,
            last_error,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn tofu_known_hosts_accepts_first_use_and_rejects_mismatch() {
        let dir = std::env::temp_dir().join(format!("dbcat-tofu-{}", Uuid::new_v4()));
        let file = dir.join("ssh_known_hosts.json");
        let ep = format!("test-host-{}:22", Uuid::new_v4());
        assert!(verify_or_record_host_key(&ep, "SHA256:abc", Some(&file)).is_ok());
        assert!(verify_or_record_host_key(&ep, "SHA256:abc", Some(&file)).is_ok());
        let err = verify_or_record_host_key(&ep, "SHA256:MITM", Some(&file)).unwrap_err();
        assert!(err.contains("mismatch"));
        assert!(file.exists());
        let listed = list_known_hosts().unwrap();
        assert!(listed.iter().any(|h| h.endpoint == ep && h.fingerprint == "SHA256:abc"));
        assert!(remove_known_host_with_path(&ep, Some(&file)).unwrap());
        assert!(!remove_known_host_with_path(&ep, Some(&file)).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }
}
