//! Pure-Rust embedded Hysteria 2 client + local HTTP proxy (`quinn` + `h3` + `rustls`).
//!
//! - Eliminates the external 25 MB `hysteria.exe` binary across Windows, macOS, and Linux.
//! - Reads `data/bin/hysteria.yaml` (or `data/hysteria.yaml`), supporting both YAML fields and
//!   `hysteria2://auth@host:port/?insecure=1&sni=...` share URIs.
//! - **Zero conflict with external Hysteria2**: if `http.listen` (default `127.0.0.1:10809`) is
//!   already bound by an existing Hysteria2/proxy process, gracefully skips starting the embedded
//!   proxy and lets PianKu seamlessly reuse the existing tunnel.

use anyhow::{Context, Result, bail};
use bytes::Buf;
use pianku_core::config::ClientSettings;
use quinn::congestion::BbrConfig;
use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const HY2_TCP_REQUEST_ID: u64 = 0x401;
const HY2_AUTH_OK_STATUS: u16 = 233;

#[derive(Debug, Clone)]
pub struct Hy2Config {
    pub server_host: String,
    pub server_port: u16,
    pub auth: String,
    pub http_listen: String,
    pub sni: String,
    pub insecure: bool,
    pub cc_rx: u64,
}

impl Hy2Config {
    /// Build config from unified `settings.json` (`ClientSettings`), falling back to legacy
    /// `data/bin/hysteria.yaml` / `data/hysteria.yaml` if `hy2_server` is not configured in settings.
    pub fn from_settings_or_yaml(settings: &ClientSettings) -> Option<Self> {
        if let Ok(Some(cfg)) = Self::from_settings(settings) {
            return Some(cfg);
        }
        Self::load_portable()
    }

    pub fn from_settings(settings: &ClientSettings) -> Result<Option<Self>> {
        let server = settings.hy2_server.trim();
        if server.is_empty() || server.contains("YOUR_SERVER") {
            return Ok(None);
        }
        let listen = extract_listen_addr(&settings.hy2_proxy_url)
            .unwrap_or_else(|| "127.0.0.1:10809".to_string());
        Self::from_fields(
            server,
            settings.hy2_auth.trim(),
            &listen,
            settings.hy2_sni.trim(),
            settings.hy2_insecure,
            0,
        )
    }

    /// Locate and parse `data/bin/hysteria.yaml` (or `data/hysteria.yaml`).
    /// Returns `None` if no config exists or if it still contains placeholder values.
    pub fn load_portable() -> Option<Self> {
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let candidates = [
            exe_dir.join("data").join("bin").join("hysteria.yaml"),
            exe_dir.join("data").join("hysteria.yaml"),
        ];
        for path in candidates {
            if path.is_file() {
                match Self::parse_yaml_file(&path) {
                    Ok(Some(cfg)) => return Some(cfg),
                    Ok(None) => return None,
                    Err(e) => {
                        tracing::warn!("failed to parse {}: {e}", path.display());
                        return None;
                    }
                }
            }
        }
        None
    }

    pub fn parse_yaml_file(path: &Path) -> Result<Option<Self>> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read {}", path.display()))?;
        Self::parse_yaml(&raw)
    }

    pub fn parse_yaml(raw: &str) -> Result<Option<Self>> {
        let mut server = String::new();
        let mut auth = String::new();
        let mut http_listen = "127.0.0.1:10809".to_string();
        let mut sni = String::new();
        let mut insecure = false;
        let mut cc_rx: u64 = 0;

        let mut section = "";
        for line in raw.lines() {
            // Strip comments outside quotes
            let stripped = strip_yaml_comment(line);
            let trimmed = stripped.trim();
            if trimmed.is_empty() {
                continue;
            }
            let indent = stripped.len() - stripped.trim_start().len();
            let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
                continue;
            };
            let k = k_raw.trim();
            let v = unquote(v_raw.trim());

            if indent == 0 {
                if v.is_empty() {
                    section = match k {
                        "http" => "http",
                        "tls" => "tls",
                        "bandwidth" => "bandwidth",
                        _ => "",
                    };
                    continue;
                }
                section = "";
                match k {
                    "server" => server = v.to_string(),
                    "auth" => auth = v.to_string(),
                    _ => {}
                }
            } else {
                match (section, k) {
                    ("http", "listen") if !v.is_empty() => http_listen = v.to_string(),
                    ("tls", "sni") if !v.is_empty() => sni = v.to_string(),
                    ("tls", "insecure") => {
                        insecure = matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes");
                    }
                    ("bandwidth", "down") => {
                        cc_rx = parse_bandwidth_bps(v);
                    }
                    _ => {}
                }
            }
        }

        Self::from_fields(&server, &auth, &http_listen, &sni, insecure, cc_rx)
    }

    fn from_fields(
        server: &str,
        auth_in: &str,
        http_listen: &str,
        sni_in: &str,
        mut insecure: bool,
        cc_rx: u64,
    ) -> Result<Option<Self>> {
        let mut auth = auth_in.to_string();
        let mut sni = sni_in.to_string();

        if server.is_empty()
            || server.contains("YOUR_SERVER")
            || auth.contains("YOUR_AUTH_PASSWORD")
        {
            return Ok(None);
        }

        // Support full `hysteria2://` / `hy2://` share URI in `server:`
        let (server_host, server_port) = if let Some(rest) = server
            .strip_prefix("hysteria2://")
            .or_else(|| server.strip_prefix("hy2://"))
        {
            let rest = rest.split('#').next().unwrap_or(rest);
            let (authority_and_path, query) = rest.split_once('?').unwrap_or((rest, ""));
            let authority = authority_and_path
                .split('/')
                .next()
                .unwrap_or(authority_and_path);
            let host_port = if let Some((userinfo, hp)) = authority.rsplit_once('@') {
                if auth.is_empty() {
                    auth = urlencoding::decode(userinfo)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| userinfo.to_string());
                }
                hp
            } else {
                authority
            };
            for pair in query.split('&') {
                if let Some((qk, qv)) = pair.split_once('=') {
                    let qv_dec = urlencoding::decode(qv)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| qv.to_string());
                    match qk {
                        "insecure" => {
                            insecure = matches!(
                                qv_dec.to_ascii_lowercase().as_str(),
                                "1" | "true" | "yes"
                            );
                        }
                        "sni" if sni.is_empty() && !qv_dec.is_empty() => sni = qv_dec,
                        _ => {}
                    }
                }
            }
            split_host_port(host_port, 443)?
        } else {
            split_host_port(server, 443)?
        };

        if sni.is_empty() {
            sni = server_host.clone();
        }

        Ok(Some(Self {
            server_host,
            server_port,
            auth,
            http_listen: http_listen.to_string(),
            sni,
            insecure,
            cc_rx,
        }))
    }
}

fn extract_listen_addr(proxy_url: &str) -> Option<String> {
    let s = proxy_url.trim();
    let rest = s
        .strip_prefix("http://")
        .or_else(|| s.strip_prefix("https://"))
        .or_else(|| s.strip_prefix("HTTP://"))
        .unwrap_or(s);
    let authority = rest.split('/').next()?.trim();
    if authority.is_empty() {
        return None;
    }
    if authority.contains(':') {
        Some(authority.to_string())
    } else {
        Some(format!("{authority}:10809"))
    }
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..i],
            _ => {}
        }
    }
    line
}

fn unquote(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn split_host_port(raw: &str, default_port: u16) -> Result<(String, u16)> {
    let s = raw.trim();
    if s.starts_with('[') {
        // IPv6 `[::1]:443` or `[::1]`
        let Some(end) = s.find(']') else {
            bail!("invalid IPv6 host: {s}");
        };
        let host = s[1..end].to_string();
        let rest = &s[end + 1..];
        let port = if let Some(p) = rest.strip_prefix(':') {
            p.parse::<u16>().context("invalid port")?
        } else {
            default_port
        };
        Ok((host, port))
    } else if let Some((h, p)) = s.rsplit_once(':') {
        let port = p.parse::<u16>().context("invalid port")?;
        Ok((h.to_string(), port))
    } else {
        Ok((s.to_string(), default_port))
    }
}

fn parse_bandwidth_bps(raw: &str) -> u64 {
    let lower = raw.trim().to_ascii_lowercase();
    let num_end = lower
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(lower.len());
    let Ok(val) = lower[..num_end].trim().parse::<f64>() else {
        return 0;
    };
    let unit = lower[num_end..].trim();
    let bits_per_sec = match unit {
        "gbps" | "g" => val * 1_000_000_000.0,
        "mbps" | "m" | "" => val * 1_000_000.0,
        "kbps" | "k" => val * 1_000.0,
        "bps" | "b" => val,
        _ => val * 1_000_000.0,
    };
    (bits_per_sec / 8.0).max(0.0) as u64
}

/// Handle to the running embedded Hysteria 2 local proxy; stops cleanly on `Drop` / `stop()`.
pub struct EmbeddedHy2Guard {
    cancel: CancellationToken,
}

impl EmbeddedHy2Guard {
    pub fn stop(&self) {
        self.cancel.cancel();
    }
}

impl Drop for EmbeddedHy2Guard {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Start the embedded pure-Rust Hysteria 2 client + local HTTP proxy from unified `ClientSettings`
/// (with legacy `data/bin/hysteria.yaml` fallback) if configured AND if `http.listen` is not
/// already in use by an external Hysteria 2 process.
pub fn start_embedded_hy2(
    rt: &tokio::runtime::Handle,
    settings: &ClientSettings,
) -> Option<EmbeddedHy2Guard> {
    let cfg = Hy2Config::from_settings_or_yaml(settings)?;
    let listen_addr = cfg.http_listen.clone();

    // Non-conflicting check: try binding the local HTTP proxy port first.
    // If another Hysteria2/proxy is already running on this port, do NOT conflict — reuse it!
    let std_listener = match std::net::TcpListener::bind(&listen_addr) {
        Ok(l) => {
            if let Err(e) = l.set_nonblocking(true) {
                tracing::warn!("embedded hy2 set_nonblocking failed: {e}");
                return None;
            }
            l
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            tracing::info!(
                "Hysteria2 port {listen_addr} already in use (external hysteria running), reusing existing proxy without conflict"
            );
            return None;
        }
        Err(e) => {
            tracing::warn!("embedded hy2 failed to bind {listen_addr}: {e}");
            return None;
        }
    };

    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    let cfg_arc = Arc::new(cfg);

    rt.spawn(async move {
        let listener = match TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("embedded hy2 tokio TcpListener failed: {e}");
                return;
            }
        };
        tracing::info!(
            "started embedded pure-Rust Hysteria2 proxy on {} -> {}:{}",
            cfg_arc.http_listen,
            cfg_arc.server_host,
            cfg_arc.server_port
        );

        let client = Arc::new(Hy2Client::new(cfg_arc));
        // Warm up the QUIC + HTTP/3 auth connection in the background
        {
            let c = Arc::clone(&client);
            tokio::spawn(async move {
                if let Err(e) = c.ensure_connected().await {
                    tracing::warn!("embedded hy2 initial connect failed (will retry on demand): {e:#}");
                }
            });
        }

        loop {
            tokio::select! {
                _ = cancel_bg.cancelled() => {
                    tracing::info!("embedded Hysteria2 proxy stopped");
                    break;
                }
                res = listener.accept() => {
                    match res {
                        Ok((stream, _peer)) => {
                            let c = Arc::clone(&client);
                            tokio::spawn(async move {
                                if let Err(e) = handle_http_proxy_conn(stream, c).await {
                                    tracing::debug!("hy2 proxy conn ended: {e:#}");
                                }
                            });
                        }
                        Err(e) => {
                            tracing::warn!("embedded hy2 accept error: {e}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
    });

    Some(EmbeddedHy2Guard { cancel })
}

// ============================================================================
// Hysteria 2 QUIC + HTTP/3 Client
// ============================================================================

struct Hy2ConnState {
    conn: quinn::Connection,
    _h3_guard: tokio::task::JoinHandle<()>,
}

struct Hy2Client {
    cfg: Arc<Hy2Config>,
    state: Mutex<Option<Hy2ConnState>>,
}

impl Hy2Client {
    fn new(cfg: Arc<Hy2Config>) -> Self {
        Self {
            cfg,
            state: Mutex::new(None),
        }
    }

    async fn ensure_connected(&self) -> Result<quinn::Connection> {
        let mut guard = self.state.lock().await;
        if let Some(st) = guard.as_ref()
            && st.conn.close_reason().is_none()
        {
            return Ok(st.conn.clone());
        }
        *guard = None;

        let (conn, h3_guard) = connect_and_auth(&self.cfg).await?;
        let ret = conn.clone();
        *guard = Some(Hy2ConnState {
            conn,
            _h3_guard: h3_guard,
        });
        Ok(ret)
    }

    async fn open_tcp(&self, target_addr: &str) -> Result<Hy2Stream> {
        let conn = self.ensure_connected().await?;
        match open_hy2_tcp_stream(&conn, target_addr).await {
            Ok(s) => Ok(s),
            Err(first_err) => {
                // Retry once on a fresh connection if the QUIC session went stale
                {
                    let mut guard = self.state.lock().await;
                    *guard = None;
                }
                let conn2 = self
                    .ensure_connected()
                    .await
                    .with_context(|| format!("reconnect after: {first_err:#}"))?;
                open_hy2_tcp_stream(&conn2, target_addr).await
            }
        }
    }
}

#[derive(Debug)]
struct NoServerVerification;

impl ServerCertVerifier for NoServerVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn connect_and_auth(cfg: &Hy2Config) -> Result<(quinn::Connection, tokio::task::JoinHandle<()>)> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls_cfg = if cfg.insecure {
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoServerVerification))
            .with_no_client_auth()
    } else {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth()
    };
    tls_cfg.alpn_protocols = vec![b"h3".to_vec()];

    let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_cfg)
        .context("build quinn rustls config")?;

    let mut transport = quinn::TransportConfig::default();
    transport.congestion_controller_factory(Arc::new(BbrConfig::default()));
    transport.keep_alive_interval(Some(Duration::from_secs(15)));
    transport.max_idle_timeout(Some(
        Duration::from_secs(60).try_into().expect("valid idle timeout"),
    ));
    transport.stream_receive_window((16u32 * 1024 * 1024).into());
    transport.receive_window((64u32 * 1024 * 1024).into());
    transport.send_window(64 * 1024 * 1024);

    let mut client_cfg = quinn::ClientConfig::new(Arc::new(quic_crypto));
    client_cfg.transport_config(Arc::new(transport));

    let addr: SocketAddr = tokio::net::lookup_host((cfg.server_host.as_str(), cfg.server_port))
        .await
        .with_context(|| format!("resolve {}:{}", cfg.server_host, cfg.server_port))?
        .next()
        .context("no DNS results for Hysteria2 server")?;

    let bind_addr = if addr.is_ipv6() {
        SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0)
    } else {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
    };
    let mut endpoint = quinn::Endpoint::client(bind_addr).context("bind UDP socket")?;
    endpoint.set_default_client_config(client_cfg);

    let conn = tokio::time::timeout(
        Duration::from_secs(15),
        endpoint.connect(addr, &cfg.sni)?,
    )
    .await
    .context("Hysteria2 QUIC connect timed out")??;

    // HTTP/3 authentication: POST https://hysteria/auth -> status 233
    let h3_conn = h3_quinn::Connection::new(conn.clone());
    let (mut driver, mut send_request) = h3::client::new(h3_conn)
        .await
        .context("init Hysteria2 HTTP/3 client")?;

    let driver_task = tokio::spawn(async move {
        let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
    });

    let padding: String = (0..64)
        .map(|i| (b'a' + ((i * 7 + 13) % 26) as u8) as char)
        .collect();
    let req = http::Request::builder()
        .method(http::Method::POST)
        .uri("https://hysteria/auth")
        .header("Hysteria-Auth", &cfg.auth)
        .header("Hysteria-CC-RX", cfg.cc_rx.to_string())
        .header("Hysteria-Padding", padding)
        .body(())
        .context("build Hysteria2 auth request")?;

    let mut req_stream = send_request
        .send_request(req)
        .await
        .context("send Hysteria2 auth request")?;
    req_stream.finish().await.context("finish auth request")?;

    let resp = tokio::time::timeout(Duration::from_secs(10), req_stream.recv_response())
        .await
        .context("Hysteria2 auth response timed out")?
        .context("read Hysteria2 auth response")?;

    if resp.status().as_u16() != HY2_AUTH_OK_STATUS {
        driver_task.abort();
        bail!(
            "Hysteria2 authentication rejected (HTTP/3 status {})",
            resp.status().as_u16()
        );
    }

    // Drain any optional response body
    while let Ok(Some(mut chunk)) = req_stream.recv_data().await {
        chunk.advance(chunk.remaining());
    }

    tracing::info!(
        "embedded Hysteria2 authenticated to {}:{} (SNI={})",
        cfg.server_host,
        cfg.server_port,
        cfg.sni
    );

    // Keep send_request & endpoint alive as long as driver_task runs
    let guard = tokio::spawn(async move {
        let _keep_ep = endpoint;
        let _keep_sr = send_request;
        let _ = driver_task.await;
    });

    Ok((conn, guard))
}

async fn open_hy2_tcp_stream(conn: &quinn::Connection, target_addr: &str) -> Result<Hy2Stream> {
    let (mut send, mut recv) = conn.open_bi().await.context("open QUIC bi stream")?;

    let mut req_buf = Vec::with_capacity(16 + target_addr.len() + 32);
    write_quic_varint(&mut req_buf, HY2_TCP_REQUEST_ID);
    write_quic_varint(&mut req_buf, target_addr.len() as u64);
    req_buf.extend_from_slice(target_addr.as_bytes());
    let pad = b"pianku-hy2-pad";
    write_quic_varint(&mut req_buf, pad.len() as u64);
    req_buf.extend_from_slice(pad);

    send.write_all(&req_buf)
        .await
        .context("write Hysteria2 TCPRequest")?;

    let status = recv
        .read_u8()
        .await
        .context("read Hysteria2 TCPResponse status")?;
    let msg_len = read_quic_varint(&mut recv).await? as usize;
    let mut msg_bytes = vec![0u8; msg_len.min(4096)];
    if msg_len > 0 {
        if msg_len <= msg_bytes.len() {
            recv.read_exact(&mut msg_bytes).await?;
        } else {
            let mut left = msg_len;
            while left > 0 {
                let n = left.min(msg_bytes.len());
                recv.read_exact(&mut msg_bytes[..n]).await?;
                left -= n;
            }
        }
    }
    let pad_len = read_quic_varint(&mut recv).await? as usize;
    if pad_len > 0 {
        let mut discard = [0u8; 256];
        let mut left = pad_len;
        while left > 0 {
            let n = left.min(discard.len());
            recv.read_exact(&mut discard[..n]).await?;
            left -= n;
        }
    }

    if status != 0 {
        let msg = String::from_utf8_lossy(&msg_bytes);
        bail!("Hysteria2 TCP connect to {target_addr} failed (status={status}): {msg}");
    }

    Ok(Hy2Stream { send, recv })
}

struct Hy2Stream {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

impl AsyncRead for Hy2Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for Hy2Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.send)
            .poll_write(cx, buf)
            .map_err(std::io::Error::other)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.send).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.send).poll_shutdown(cx)
    }
}

// RFC 9000 Section 16 Variable-Length Integer Encoding
fn write_quic_varint(buf: &mut Vec<u8>, v: u64) {
    if v < (1 << 6) {
        buf.push(v as u8);
    } else if v < (1 << 14) {
        let x = (v as u16) | (0b01 << 14);
        buf.extend_from_slice(&x.to_be_bytes());
    } else if v < (1 << 30) {
        let x = (v as u32) | (0b10 << 30);
        buf.extend_from_slice(&x.to_be_bytes());
    } else {
        let x = v | (0b11 << 62);
        buf.extend_from_slice(&x.to_be_bytes());
    }
}

async fn read_quic_varint<R: AsyncRead + Unpin>(r: &mut R) -> Result<u64> {
    let first = r.read_u8().await.context("read varint first byte")?;
    let prefix = first >> 6;
    let mut val = (first & 0x3F) as u64;
    let extra = (1usize << prefix) - 1;
    for _ in 0..extra {
        let b = r.read_u8().await.context("read varint continuation")?;
        val = (val << 8) | (b as u64);
    }
    Ok(val)
}

// ============================================================================
// Local HTTP Proxy (CONNECT + Plain HTTP Proxy Forwarding)
// ============================================================================

async fn handle_http_proxy_conn(mut client: TcpStream, hy2: Arc<Hy2Client>) -> Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let n = client.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 * 1024 {
            bail!("HTTP proxy header too large");
        }
    };

    let head_str = std::str::from_utf8(&buf[..header_end]).context("non-UTF8 HTTP header")?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().context("empty HTTP request line")?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().context("missing HTTP method")?;
    let target = parts.next().context("missing HTTP target")?;
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let host_port = if target.contains(':') {
            target.to_string()
        } else {
            format!("{target}:443")
        };
        let mut upstream = match hy2.open_tcp(&host_port).await {
            Ok(s) => s,
            Err(e) => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                    .await;
                return Err(e);
            }
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if header_end < buf.len() {
            upstream.write_all(&buf[header_end..]).await?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    } else {
        // Plain HTTP proxy request (e.g. `GET http://127.0.0.1:18888/api/... HTTP/1.1`)
        let (host_port, origin_path) = parse_http_proxy_uri(target, &head_str)?;
        let mut upstream = match hy2.open_tcp(&host_port).await {
            Ok(s) => s,
            Err(e) => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                    .await;
                return Err(e);
            }
        };

        let mut out = format!("{method} {origin_path} {version}\r\n");
        for hline in lines {
            if hline.is_empty() {
                continue;
            }
            if hline.len() >= 16 && hline[..16].eq_ignore_ascii_case("proxy-connection") {
                continue;
            }
            out.push_str(hline);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        upstream.write_all(out.as_bytes()).await?;
        if header_end < buf.len() {
            upstream.write_all(&buf[header_end..]).await?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    }

    Ok(())
}

fn parse_http_proxy_uri(target: &str, full_headers: &str) -> Result<(String, String)> {
    if let Some(rest) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
    {
        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let (host, port) = split_host_port(authority, 80)?;
        let hp = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        return Ok((hp, path.to_string()));
    }

    // Fallback: origin-form URI with `Host:` header
    for line in full_headers.split("\r\n").skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("host")
        {
            let (host, port) = split_host_port(v.trim(), 80)?;
            let hp = if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            };
            return Ok((hp, target.to_string()));
        }
    }
    bail!("cannot determine upstream host for HTTP proxy target: {target}")
}

#[allow(dead_code)]
pub fn default_config_path() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    Some(exe_dir.join("data").join("bin").join("hysteria.yaml"))
}
