use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, Handle, Handler};
use russh::keys::{load_secret_key, PrivateKeyWithHashAlg};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex};
use tokio::task::{JoinHandle, JoinSet};

use crate::driver::proxy;
use crate::driver::{ConnectionConfig, SshAuthType};
use crate::error::AppError;

struct ClientHandler;

impl Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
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
            client::connect_stream(ssh_cfg, proxied, ClientHandler),
        )
        .await
        .map_err(|_| AppError::Driver(format!("SSH handshake timed out after {}s", timeout.as_secs())))?
        .map_err(|e| AppError::Driver(format!("SSH connection over proxy failed: {e}")))?
    } else {
        let addr = (ssh.host.trim(), ssh.port);
        tokio::time::timeout(timeout, client::connect(ssh_cfg, addr, ClientHandler))
            .await
            .map_err(|_| {
                AppError::Driver(format!("SSH connection timed out after {}s", timeout.as_secs()))
            })?
            .map_err(|e| AppError::Driver(format!("SSH connection failed: {e}")))?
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
                        let _ = inbound.set_nodelay(true);
                        let sess = session.clone();
                        let host = target_host.clone();
                        let err_ref = err_slot.clone();
                        relays.spawn(async move {
                            match sess
                                .channel_open_direct_tcpip(host, target_port as u32, "127.0.0.1", 0)
                                .await
                            {
                                Ok(channel) => {
                                    let mut stream = channel.into_stream();
                                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut stream).await;
                                }
                                Err(e) => {
                                    let msg = format!("SSH tunnel forward failed: {e}");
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
                        let _ = inbound.set_nodelay(true);
                        let pcfg = proxy_cfg.clone();
                        let ppw = proxy_password.clone();
                        let host = target_host.clone();
                        let err_ref = err_slot.clone();
                        relays.spawn(async move {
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
