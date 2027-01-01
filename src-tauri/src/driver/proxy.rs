use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureScheme};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use zeroize::Zeroize;

use crate::driver::{ProxyConfig, ProxyType};
use crate::error::AppError;

pub trait AsyncIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncIo for T {}

pub type BoxedStream = Box<dyn AsyncIo>;

/// Wraps an already-read prefix (e.g. bytes arriving right after an HTTP `CONNECT`
/// response header) so callers seamlessly read them before pulling from the inner stream.
struct PrefixedStream<S> {
    inner: S,
    prefix: Vec<u8>,
    offset: usize,
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.offset < self.prefix.len() {
            let remaining = &self.prefix[self.offset..];
            let to_copy = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..to_copy]);
            self.offset += to_copy;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[derive(Debug)]
pub(crate) struct NoCertificateVerification(pub(crate) Arc<rustls::crypto::CryptoProvider>);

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
    ) -> Result<HandshakeSignatureValid, RustlsError> {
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

// Keep the pure-Rust `ring` provider intentionally to avoid `aws-lc-rs`/cmake/nasm build requirements.
#[allow(deprecated)]
fn build_proxy_tls_connector(accept_invalid_certs: bool) -> Result<TlsConnector, AppError> {
    static VERIFIED: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    static INSECURE: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    let slot = if accept_invalid_certs { &INSECURE } else { &VERIFIED };
    let res = slot.get_or_init(|| {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = if accept_invalid_certs {
            ClientConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("TLS init failed: {e}"))?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(NoCertificateVerification(provider)))
                .with_no_client_auth()
        } else {
            let mut root_store = RootCertStore::empty();
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("TLS init failed: {e}"))?
                .with_root_certificates(root_store)
                .with_no_client_auth()
        };
        Ok(TlsConnector::from(Arc::new(config)))
    });
    res.clone().map_err(AppError::Driver)
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

fn format_host_port(host: &str, port: u16) -> String {
    let bare = strip_ipv6_brackets(host);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

pub(crate) fn validate_proxy_host(host: &str, port: u16, label: &str) -> Result<(), AppError> {
    if host.is_empty() || port == 0 {
        return Err(AppError::InvalidInput(format!(
            "{label} host and port are required"
        )));
    }
    if host.chars().any(|c| {
        c.is_whitespace()
            || c.is_ascii_control()
            || matches!(c, '@' | '/' | '?' | '#' | '\\')
    }) {
        return Err(AppError::InvalidInput(format!(
            "{label} host contains invalid characters"
        )));
    }
    Ok(())
}

/// Establishes a tunneled TCP stream to `(target_host, target_port)` through the
/// configured HTTP, HTTPS, or SOCKS5 proxy.
pub async fn connect_via_proxy(
    proxy: &ProxyConfig,
    proxy_password: Option<&str>,
    target_host: &str,
    target_port: u16,
    timeout: Duration,
) -> Result<BoxedStream, AppError> {
    let host = proxy.host.trim();
    let target_host = target_host.trim();
    validate_proxy_host(host, proxy.port, "Proxy")?;
    validate_proxy_host(target_host, target_port, "Target")?;

    let addr = format_host_port(host, proxy.port);
    let tcp = tokio::time::timeout(timeout, TcpStream::connect(&addr))
        .await
        .map_err(|_| AppError::Driver(format!("Proxy connection timed out after {}s", timeout.as_secs())))?
        .map_err(|e| AppError::Driver(format!("Failed to connect to proxy {addr}: {e}")))?;
    let _ = tcp.set_nodelay(true);

    let handshake = async {
        match proxy.proxy_type {
            ProxyType::Http => {
                http_connect_handshake(
                    tcp,
                    target_host,
                    target_port,
                    proxy.username.as_deref(),
                    proxy_password,
                )
                .await
            }
            ProxyType::Https => {
                let connector = build_proxy_tls_connector(proxy.accept_invalid_certs)?;
                let server_name = ServerName::try_from(strip_ipv6_brackets(host).to_string())
                    .map_err(|e| AppError::InvalidInput(format!("Invalid proxy TLS host: {e}")))?;
                let tls = connector
                    .connect(server_name, tcp)
                    .await
                    .map_err(|e| AppError::Driver(format!("HTTPS proxy TLS handshake failed: {e}")))?;
                http_connect_handshake(
                    tls,
                    target_host,
                    target_port,
                    proxy.username.as_deref(),
                    proxy_password,
                )
                .await
            }
            ProxyType::Socks5 => {
                socks5_handshake(
                    tcp,
                    target_host,
                    target_port,
                    proxy.username.as_deref(),
                    proxy_password,
                )
                .await
            }
        }
    };

    tokio::time::timeout(timeout, handshake)
        .await
        .map_err(|_| AppError::Driver(format!("Proxy handshake timed out after {}s", timeout.as_secs())))?
}

async fn http_connect_handshake<S>(
    mut stream: S,
    target_host: &str,
    target_port: u16,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<BoxedStream, AppError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    validate_proxy_host(target_host, target_port, "Target")?;
    let authority = format_host_port(target_host, target_port);
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");

    if let Some(user) = username.filter(|u| !u.is_empty()) {
        if user.contains(':') || user.chars().any(|c| c.is_ascii_control()) {
            return Err(AppError::InvalidInput(
                "HTTP proxy username cannot contain ':' or control characters".into(),
            ));
        }
        let pw = password.unwrap_or("");
        if pw.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
            return Err(AppError::InvalidInput(
                "HTTP proxy password contains invalid control characters".into(),
            ));
        }
        let mut cred = format!("{user}:{pw}");
        let mut encoded = BASE64.encode(cred.as_bytes());
        cred.zeroize();
        req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
        encoded.zeroize();
    }
    req.push_str("\r\n");

    let write_res = stream.write_all(req.as_bytes()).await;
    req.zeroize();
    write_res.map_err(|e| AppError::Driver(format!("Failed sending proxy CONNECT: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| AppError::Driver(format!("Failed flushing proxy CONNECT: {e}")))?;

    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 512];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 16 * 1024 {
            return Err(AppError::Driver("Proxy response header too large".into()));
        }
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| AppError::Driver(format!("Failed reading proxy response: {e}")))?;
        if n == 0 {
            return Err(AppError::Driver(
                "Proxy closed connection during CONNECT handshake".into(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let status_line = header_text.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);

    if !(200..300).contains(&status_code) {
        return Err(AppError::Driver(format!(
            "Proxy CONNECT rejected: {status_line}"
        )));
    }

    let leftover = buf.split_off(header_end);
    if leftover.is_empty() {
        Ok(Box::new(stream))
    } else {
        Ok(Box::new(PrefixedStream {
            inner: stream,
            prefix: leftover,
            offset: 0,
        }))
    }
}

async fn socks5_handshake(
    mut stream: TcpStream,
    target_host: &str,
    target_port: u16,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<BoxedStream, AppError> {
    let user = username.filter(|u| !u.is_empty());
    // RFC 1928 greeting
    if user.is_some() {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| AppError::Driver(format!("SOCKS5 greeting failed: {e}")))?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| AppError::Driver(format!("SOCKS5 greeting failed: {e}")))?;
    }

    let mut greeting_reply = [0u8; 2];
    stream
        .read_exact(&mut greeting_reply)
        .await
        .map_err(|e| AppError::Driver(format!("SOCKS5 greeting reply failed: {e}")))?;
    if greeting_reply[0] != 0x05 {
        return Err(AppError::Driver("Invalid SOCKS5 version from proxy".into()));
    }

    match greeting_reply[1] {
        0x00 => {}
        0x02 => {
            // RFC 1929 username/password auth
            let u = user.ok_or_else(|| {
                AppError::Driver("SOCKS5 proxy requires username/password authentication".into())
            })?;
            let p = password.unwrap_or("");
            if u.len() > 255 || p.len() > 255 {
                return Err(AppError::InvalidInput(
                    "SOCKS5 username/password exceeds 255 bytes".into(),
                ));
            }
            let mut auth = Vec::with_capacity(3 + u.len() + p.len());
            auth.push(0x01);
            auth.push(u.len() as u8);
            auth.extend_from_slice(u.as_bytes());
            auth.push(p.len() as u8);
            auth.extend_from_slice(p.as_bytes());
            let auth_write_res = stream.write_all(&auth).await;
            auth.zeroize();
            auth_write_res
                .map_err(|e| AppError::Driver(format!("SOCKS5 auth write failed: {e}")))?;

            let mut auth_reply = [0u8; 2];
            stream
                .read_exact(&mut auth_reply)
                .await
                .map_err(|e| AppError::Driver(format!("SOCKS5 auth reply failed: {e}")))?;
            if auth_reply[0] != 0x01 || auth_reply[1] != 0x00 {
                return Err(AppError::Driver("SOCKS5 authentication failed".into()));
            }
        }
        0xff => {
            return Err(AppError::Driver(
                "SOCKS5 proxy rejected authentication methods".into(),
            ));
        }
        other => {
            return Err(AppError::Driver(format!(
                "Unsupported SOCKS5 auth method: 0x{other:02x}"
            )));
        }
    }

    // RFC 1928 CONNECT request
    let mut req = vec![0x05, 0x01, 0x00];
    let bare_target = strip_ipv6_brackets(target_host);
    if let Ok(ip) = bare_target.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        if bare_target.len() > 255 {
            return Err(AppError::InvalidInput("Target hostname too long".into()));
        }
        req.push(0x03);
        req.push(bare_target.len() as u8);
        req.extend_from_slice(bare_target.as_bytes());
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|e| AppError::Driver(format!("SOCKS5 CONNECT write failed: {e}")))?;

    let mut reply_head = [0u8; 4];
    stream
        .read_exact(&mut reply_head)
        .await
        .map_err(|e| AppError::Driver(format!("SOCKS5 CONNECT reply failed: {e}")))?;
    if reply_head[0] != 0x05 {
        return Err(AppError::Driver("Invalid SOCKS5 reply version".into()));
    }
    if reply_head[1] != 0x00 {
        return Err(AppError::Driver(format!(
            "SOCKS5 CONNECT failed with code 0x{:02x}",
            reply_head[1]
        )));
    }

    // Drain BND.ADDR + BND.PORT
    match reply_head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| AppError::Driver(format!("SOCKS5 reply drain failed: {e}")))?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| AppError::Driver(format!("SOCKS5 reply drain failed: {e}")))?;
        }
        0x03 => {
            let mut len_buf = [0u8; 1];
            stream
                .read_exact(&mut len_buf)
                .await
                .map_err(|e| AppError::Driver(format!("SOCKS5 reply len failed: {e}")))?;
            let mut rest = vec![0u8; len_buf[0] as usize + 2];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| AppError::Driver(format!("SOCKS5 reply drain failed: {e}")))?;
        }
        other => {
            return Err(AppError::Driver(format!(
                "Invalid SOCKS5 address type in reply: 0x{other:02x}"
            )));
        }
    }

    Ok(Box::new(stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn http_connect_proxy_with_basic_auth_and_echo() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 1024];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT db.internal:3306 HTTP/1.1\r\n"));
            let expected = BASE64.encode("alice:s3cr3t");
            assert!(req.contains(&format!("Proxy-Authorization: Basic {expected}")));

            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();

            let mut echo = [0u8; 5];
            sock.read_exact(&mut echo).await.unwrap();
            sock.write_all(&echo).await.unwrap();
        });

        let cfg = ProxyConfig {
            enabled: true,
            proxy_type: ProxyType::Http,
            host: "127.0.0.1".into(),
            port,
            username: Some("alice".into()),
            accept_invalid_certs: false,
        };
        let mut stream = connect_via_proxy(
            &cfg,
            Some("s3cr3t"),
            "db.internal",
            3306,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        stream.write_all(b"hello").await.unwrap();
        let mut out = [0u8; 5];
        stream.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"hello");

        server.await.unwrap();
    }

    #[tokio::test]
    async fn socks5_proxy_with_auth_and_domain_echo() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut g = [0u8; 4];
            sock.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [0x05, 0x02, 0x00, 0x02]);
            sock.write_all(&[0x05, 0x02]).await.unwrap();

            let mut ver_ulen = [0u8; 2];
            sock.read_exact(&mut ver_ulen).await.unwrap();
            assert_eq!(ver_ulen[0], 0x01);
            let mut u = vec![0u8; ver_ulen[1] as usize];
            sock.read_exact(&mut u).await.unwrap();
            let mut plen = [0u8; 1];
            sock.read_exact(&mut plen).await.unwrap();
            let mut p = vec![0u8; plen[0] as usize];
            sock.read_exact(&mut p).await.unwrap();
            assert_eq!(u, b"bob");
            assert_eq!(p, b"pw123");
            sock.write_all(&[0x01, 0x00]).await.unwrap();

            let mut head = [0u8; 5];
            sock.read_exact(&mut head).await.unwrap();
            assert_eq!(&head[..4], &[0x05, 0x01, 0x00, 0x03]);
            let mut domain = vec![0u8; head[4] as usize];
            sock.read_exact(&mut domain).await.unwrap();
            assert_eq!(domain, b"mysql.internal");
            let mut dport = [0u8; 2];
            sock.read_exact(&mut dport).await.unwrap();
            assert_eq!(u16::from_be_bytes(dport), 3307);

            sock.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();

            let mut echo = [0u8; 4];
            sock.read_exact(&mut echo).await.unwrap();
            sock.write_all(&echo).await.unwrap();
        });

        let cfg = ProxyConfig {
            enabled: true,
            proxy_type: ProxyType::Socks5,
            host: "127.0.0.1".into(),
            port,
            username: Some("bob".into()),
            accept_invalid_certs: false,
        };
        let mut stream = connect_via_proxy(
            &cfg,
            Some("pw123"),
            "mysql.internal",
            3307,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        stream.write_all(b"ping").await.unwrap();
        let mut out = [0u8; 4];
        stream.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"ping");

        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_crlf_injection_in_http_connect_target() {
        let cfg = ProxyConfig {
            enabled: true,
            proxy_type: ProxyType::Http,
            host: "127.0.0.1".into(),
            port: 7890,
            username: None,
            accept_invalid_certs: false,
        };
        assert!(connect_via_proxy(
            &cfg,
            None,
            "db.internal:3306\r\nX-Injected: 1",
            3306,
            Duration::from_secs(2),
        )
        .await
        .is_err());
        assert!(connect_via_proxy(
            &cfg,
            None,
            "db.internal\n",
            3306,
            Duration::from_secs(2),
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn rejects_invalid_proxy_inputs() {
        let bad_host = ProxyConfig {
            enabled: true,
            proxy_type: ProxyType::Http,
            host: "127.0.0.1\r\n".into(),
            port: 7890,
            username: None,
            accept_invalid_certs: false,
        };
        assert!(
            connect_via_proxy(&bad_host, None, "db.internal", 3306, Duration::from_secs(2))
                .await
                .is_err()
        );
        let zero_port = ProxyConfig {
            enabled: true,
            proxy_type: ProxyType::Socks5,
            host: "127.0.0.1".into(),
            port: 0,
            username: None,
            accept_invalid_certs: false,
        };
        assert!(
            connect_via_proxy(&zero_port, None, "db.internal", 3306, Duration::from_secs(2))
                .await
                .is_err()
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let colon_user = ProxyConfig {
            enabled: true,
            proxy_type: ProxyType::Http,
            host: "127.0.0.1".into(),
            port,
            username: Some("bad:user".into()),
            accept_invalid_certs: false,
        };
        assert!(
            connect_via_proxy(
                &colon_user,
                Some("pw"),
                "db.internal",
                3306,
                Duration::from_secs(2),
            )
            .await
            .is_err()
        );
    }
}
