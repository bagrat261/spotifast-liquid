//! Ephemeral loopback HTTP `CONNECT` bridge for `librespot`.
//!
//! `librespot` only speaks unauthenticated, plaintext HTTP `CONNECT` proxies.
//! When Spotifast is configured to use a SOCKS5 proxy (for example Cloudflare
//! WARP's local per-app proxy mode on `127.0.0.1:40000` or an SSH/local SOCKS5
//! tunnel) or an authenticated HTTP proxy, this module binds a private
//! `127.0.0.1:<ephemeral>` listener and tunnels `librespot`'s `CONNECT`
//! streams upstream without terminating TLS, without resolving Spotify
//! hostnames locally, and without passing credentials into `librespot`.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};

use crate::settings::ProxyConfig;

/// Upper bound on concurrent active tunnels through one bridge instance.
/// Covers AP, Dealer, apresolve, login5, spclient, and parallel audio CDN fetches.
const MAX_CONCURRENT_TUNNELS: usize = 64;

/// Maximum incoming `CONNECT` request head accepted from `librespot`.
const MAX_CONNECT_REQUEST_BYTES: usize = 8 * 1024;

/// Maximum response head accepted from an upstream HTTP proxy.
const MAX_UPSTREAM_RESPONSE_BYTES: usize = 8 * 1024;

/// Deadline covering local `CONNECT` parsing, upstream TCP dial, and proxy handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Ports Spotify's playback engine uses (`443` HTTPS/WSS/AP, `4070` AP, `80` AP fallback).
const ALLOWED_TARGET_PORTS: [u16; 3] = [80, 443, 4070];

/// Sensitive credential value that never appears in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
struct SecretString(String);

impl SecretString {
    fn new(value: String) -> Self {
        Self(value)
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Optional RFC 1929 username/password credentials for an upstream SOCKS5 proxy.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Socks5Auth {
    username: SecretString,
    password: SecretString,
}

impl Socks5Auth {
    /// Creates RFC 1929 SOCKS5 credentials.
    pub fn new(username: String, password: String) -> Self {
        Self {
            username: SecretString::new(username),
            password: SecretString::new(password),
        }
    }
}

/// Upstream proxy endpoint that [`ProxyBridge`] tunnels `librespot` traffic to.
#[derive(Clone, PartialEq, Eq)]
pub struct UpstreamProxy(UpstreamProxyKind);

#[derive(Clone, PartialEq, Eq)]
enum UpstreamProxyKind {
    /// Upstream SOCKS5 proxy (RFC 1928, optional RFC 1929 auth).
    /// Hostnames are always sent via `ATYP = 0x03` so DNS resolves at the proxy.
    Socks5 {
        host: String,
        port: u16,
        auth: Option<Socks5Auth>,
    },
    /// Upstream authenticated HTTP `CONNECT` proxy.
    HttpConnect {
        host: String,
        port: u16,
        /// Pre-encoded `Basic <base64>` header value.
        basic_auth: SecretString,
    },
    /// Experimental opt-in SNI direct mode: connects exact mapped Spotify hosts
    /// to their verified IP on port 443 (without terminating TLS or modifying OS
    /// DNS/hosts) and sends all other allowed Spotify playback hosts directly.
    SniDirect {
        route: Arc<crate::sni::SniRoute>,
    },
}

impl UpstreamProxy {
    /// Constructs an upstream SOCKS5 proxy target.
    pub fn socks5(host: impl Into<String>, port: u16, auth: Option<Socks5Auth>) -> Self {
        Self(UpstreamProxyKind::Socks5 {
            host: strip_ipv6_brackets(&host.into()).to_owned(),
            port,
            auth,
        })
    }

    /// Constructs an experimental SNI direct-pinning bridge target for `librespot`.
    pub fn sni_direct(route: Arc<crate::sni::SniRoute>) -> Self {
        Self(UpstreamProxyKind::SniDirect { route })
    }

    /// Constructs an upstream authenticated HTTP `CONNECT` proxy target.
    ///
    /// # Errors
    /// Returns an error if the encoded `Proxy-Authorization` value contains control characters.
    pub fn http_connect_basic(
        host: impl Into<String>,
        port: u16,
        username: &str,
        password: &str,
    ) -> Result<Self, String> {
        let encoded = STANDARD.encode(format!("{username}:{password}"));
        Self::http_connect_raw_header(host, port, format!("Basic {encoded}"))
    }

    fn http_connect_raw_header(
        host: impl Into<String>,
        port: u16,
        header_value: String,
    ) -> Result<Self, String> {
        if header_value.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err("proxy authorization header contains invalid control characters".into());
        }
        Ok(Self(UpstreamProxyKind::HttpConnect {
            host: strip_ipv6_brackets(&host.into()).to_owned(),
            port,
            basic_auth: SecretString::new(header_value),
        }))
    }
}

impl fmt::Debug for UpstreamProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            UpstreamProxyKind::Socks5 { host, port, auth } => f
                .debug_struct("Socks5")
                .field("host", host)
                .field("port", port)
                .field("authenticated", &auth.is_some())
                .finish(),
            UpstreamProxyKind::HttpConnect { host, port, .. } => f
                .debug_struct("HttpConnect")
                .field("host", host)
                .field("port", port)
                .field("authenticated", &true)
                .finish(),
            UpstreamProxyKind::SniDirect { route } => f
                .debug_struct("SniDirect")
                .field("route", &route.summary())
                .finish(),
        }
    }
}

/// Resolved proxy route for the `librespot` local playback engine.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub enum EngineProxyTarget {
    /// Direct connection (used only when proxy is `Off` or `System` has no matching proxy).
    #[default]
    Direct,
    /// Unauthenticated plaintext HTTP proxy supported natively by `librespot`.
    DirectHttp(reqwest::Url),
    /// Upstream SOCKS5 or authenticated HTTP proxy bridged via local `127.0.0.1` HTTP `CONNECT`.
    Bridge(UpstreamProxy),
    /// Configured proxy cannot be safely used by `librespot`; fail closed without direct fallback.
    Unsupported(String),
}

impl EngineProxyTarget {
    /// Resolves Spotifast's [`ProxyConfig`] into the exact transport route for `librespot`.
    ///
    /// Never silently falls back to [`Self::Direct`] when a proxy is configured in an
    /// invalid or unsupported mode.
    pub fn resolve(proxy: &ProxyConfig) -> Self {
        Self::resolve_with_sni(proxy, None)
    }

    /// Resolves Spotifast's transport route for `librespot`, honoring an optional
    /// experimental session-only SNI override ahead of the saved proxy settings.
    pub fn resolve_with_sni(
        proxy: &ProxyConfig,
        sni: Option<&crate::sni::SniRoute>,
    ) -> Self {
        if let Some(route) = sni {
            return Self::Bridge(UpstreamProxy::sni_direct(Arc::new(route.clone())));
        }
        match proxy {
            ProxyConfig::Invalid(error) => Self::Unsupported(error.clone()),
            ProxyConfig::Off => Self::Direct,
            ProxyConfig::System => resolve_system_proxy(),
            ProxyConfig::Http(manual) => {
                if let Some(url) = proxy.librespot_url() {
                    return Self::DirectHttp(url);
                }
                if let Some(cred) = proxy.password_record() {
                    return match UpstreamProxy::http_connect_basic(
                        cred.host,
                        cred.port,
                        &cred.username,
                        &cred.password,
                    ) {
                        Ok(upstream) => Self::Bridge(upstream),
                        Err(error) => Self::Unsupported(error),
                    };
                }
                // `ManualProxy` keeps `username` private when `password` is empty.
                // Fail closed rather than silently bypassing the configured HTTP proxy.
                let _ = manual;
                Self::Unsupported(
                    "Authenticated HTTP proxy requires a password for local playback".into(),
                )
            }
            ProxyConfig::Socks(manual) => {
                let endpoint = manual.redacted();
                let Some(host) = endpoint.host_str() else {
                    return Self::Unsupported("SOCKS5 proxy has no host".into());
                };
                let Some(port) = endpoint.port() else {
                    return Self::Unsupported("SOCKS5 proxy has no port".into());
                };
                let auth = proxy
                    .password_record()
                    .map(|cred| Socks5Auth::new(cred.username, cred.password));
                Self::Bridge(UpstreamProxy::socks5(host, port, auth))
            }
        }
    }
}

fn resolve_system_proxy() -> EngineProxyTarget {
    let matcher = hyper_util::client::proxy::matcher::Matcher::from_system();
    let dest = http::Uri::from_static("https://apresolve.spotify.com");
    match matcher.intercept(&dest) {
        Some(intercept) => resolve_system_intercept(&intercept),
        None => EngineProxyTarget::Direct,
    }
}

fn resolve_system_intercept(
    intercept: &hyper_util::client::proxy::matcher::Intercept,
) -> EngineProxyTarget {
    let uri = intercept.uri();
    let Some(raw_host) = uri.host() else {
        return EngineProxyTarget::Unsupported("System proxy address has no host".into());
    };
    let host = strip_ipv6_brackets(raw_host);
    match uri.scheme_str() {
        Some("http") => {
            if intercept.basic_auth().is_none() && intercept.raw_auth().is_none() {
                return match reqwest::Url::parse(&uri.to_string()) {
                    Ok(url) => EngineProxyTarget::DirectHttp(url),
                    Err(_) => EngineProxyTarget::Unsupported(
                        "System HTTP proxy address is not a valid URL".into(),
                    ),
                };
            }
            let port = uri.port_u16().unwrap_or(80);
            if let Some(basic) = intercept.basic_auth() {
                match basic.to_str() {
                    Ok(header) => {
                        match UpstreamProxy::http_connect_raw_header(host, port, header.to_owned())
                        {
                            Ok(upstream) => EngineProxyTarget::Bridge(upstream),
                            Err(error) => EngineProxyTarget::Unsupported(error),
                        }
                    }
                    Err(_) => EngineProxyTarget::Unsupported(
                        "System HTTP proxy credentials are not valid ASCII".into(),
                    ),
                }
            } else if let Some((username, password)) = intercept.raw_auth() {
                match UpstreamProxy::http_connect_basic(host, port, username, password) {
                    Ok(upstream) => EngineProxyTarget::Bridge(upstream),
                    Err(error) => EngineProxyTarget::Unsupported(error),
                }
            } else {
                EngineProxyTarget::Unsupported("System HTTP proxy credentials are invalid".into())
            }
        }
        Some("socks5" | "socks5h") => {
            let port = uri.port_u16().unwrap_or(1080);
            let auth = intercept
                .raw_auth()
                .map(|(u, p)| Socks5Auth::new(u.to_owned(), p.to_owned()));
            EngineProxyTarget::Bridge(UpstreamProxy::socks5(host, port, auth))
        }
        Some(scheme) => EngineProxyTarget::Unsupported(format!(
            "Local playback does not support {scheme} system proxies"
        )),
        None => EngineProxyTarget::Unsupported("System proxy is missing a scheme".into()),
    }
}

/// Running local loopback HTTP `CONNECT` bridge bound to `127.0.0.1:<ephemeral>`.
///
/// Dropping the handle immediately stops accepting new connections and terminates
/// active tunnel tasks without blocking.
pub struct ProxyBridge {
    upstream: Arc<UpstreamProxy>,
    local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ProxyBridge>();
    assert_send_sync::<EngineProxyTarget>();
    assert_send_sync::<UpstreamProxy>();
};

impl ProxyBridge {
    /// A carried player may still be reading an audio stream through this
    /// listener. Reuse it only when the proxy and credentials are unchanged.
    pub(crate) async fn for_session(
        upstream: UpstreamProxy,
        previous: Option<&Arc<Self>>,
    ) -> io::Result<Arc<Self>> {
        if let Some(bridge) = previous
            && *bridge.upstream == upstream
            && !*bridge.shutdown_tx.borrow()
        {
            return Ok(Arc::clone(bridge));
        }
        Self::start(upstream).await.map(Arc::new)
    }

    /// Starts an ephemeral loopback HTTP `CONNECT` bridge forwarding to `upstream`.
    ///
    /// # Errors
    /// Returns an I/O error if binding `127.0.0.1:0` fails.
    pub async fn start(upstream: UpstreamProxy) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let local_addr = listener.local_addr()?;
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let target = Arc::new(upstream);
        let upstream = Arc::clone(&target);
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_TUNNELS));

        tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        continue;
                    }
                    result = listener.accept() => result,
                };
                let (client, _) = match accepted {
                    Ok(pair) => pair,
                    Err(error) => {
                        log::debug!("proxy bridge accept failed: {error}");
                        continue;
                    }
                };
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    tokio::spawn(async move {
                        let mut client = client;
                        let _ =
                            send_http_error(&mut client, ConnectError::ServiceUnavailable).await;
                    });
                    continue;
                };
                let upstream = Arc::clone(&upstream);
                let tunnel_shutdown = shutdown_rx.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    handle_client(client, upstream, tunnel_shutdown).await;
                });
            }
        });

        Ok(Self {
            upstream: target,
            local_addr,
            shutdown_tx,
        })
    }

    /// Loopback socket address the bridge listens on (`127.0.0.1:<port>`).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Credential-free `http://127.0.0.1:<port>` URL suitable for `librespot`.
    pub fn local_url(&self) -> reqwest::Url {
        reqwest::Url::parse(&format!("http://{}", self.local_addr))
            .expect("loopback socket address is always a valid HTTP URL")
    }

    /// Signals the listener and all active tunnels to stop immediately.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for ProxyBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectError {
    BadRequest,
    Forbidden,
    MethodNotAllowed,
    ProxyAuthRequired,
    HeaderTooLarge,
    BadGateway,
    ServiceUnavailable,
    GatewayTimeout,
}

impl ConnectError {
    fn status_line(self) -> &'static [u8] {
        match self {
            Self::BadRequest => b"HTTP/1.1 400 Bad Request",
            Self::Forbidden => b"HTTP/1.1 403 Forbidden",
            Self::MethodNotAllowed => b"HTTP/1.1 405 Method Not Allowed",
            Self::ProxyAuthRequired => b"HTTP/1.1 407 Proxy Authentication Required",
            Self::HeaderTooLarge => b"HTTP/1.1 431 Request Header Fields Too Large",
            Self::BadGateway => b"HTTP/1.1 502 Bad Gateway",
            Self::ServiceUnavailable => b"HTTP/1.1 503 Service Unavailable",
            Self::GatewayTimeout => b"HTTP/1.1 504 Gateway Timeout",
        }
    }
}

async fn send_http_error(stream: &mut TcpStream, error: ConnectError) -> io::Result<()> {
    let mut response = Vec::with_capacity(96);
    response.extend_from_slice(error.status_line());
    response.extend_from_slice(b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(&response).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

async fn handle_client(
    mut client: TcpStream,
    upstream: Arc<UpstreamProxy>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let _ = client.set_nodelay(true);

    let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let (head, client_leftover) =
            read_http_head(&mut client, MAX_CONNECT_REQUEST_BYTES).await?;
        let target = parse_connect_request(&head)?;
        if let Err(reason) = validate_target(&target.host, target.port) {
            // Never log client-supplied hostnames, headers or credentials.
            log::debug!(
                "Playback proxy refused a destination outside the Spotify allowlist (port {})",
                target.port
            );
            return Err(reason);
        }
        let (upstream_stream, upstream_leftover) =
            dial_upstream(&upstream, &target.host, target.port).await?;
        Ok::<_, ConnectError>((upstream_stream, client_leftover, upstream_leftover))
    });

    let established = tokio::select! {
        biased;
        _ = shutdown_rx.changed() => {
            if *shutdown_rx.borrow() {
                return;
            }
            return;
        }
        result = handshake => result,
    };

    let (mut upstream_stream, client_leftover, upstream_leftover) = match established {
        Ok(Ok(parts)) => parts,
        Ok(Err(error)) => {
            let _ = send_http_error(&mut client, error).await;
            return;
        }
        Err(_) => {
            let _ = send_http_error(&mut client, ConnectError::GatewayTimeout).await;
            return;
        }
    };

    if client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .is_err()
    {
        return;
    }
    if !upstream_leftover.is_empty() && client.write_all(&upstream_leftover).await.is_err() {
        return;
    }
    if client.flush().await.is_err() {
        return;
    }
    if !client_leftover.is_empty()
        && (upstream_stream.write_all(&client_leftover).await.is_err()
            || upstream_stream.flush().await.is_err())
    {
        return;
    }

    tokio::select! {
        biased;
        _ = shutdown_rx.changed() => {}
        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream_stream) => {}
    }
}

async fn read_http_head(
    stream: &mut TcpStream,
    max_bytes: usize,
) -> Result<(Vec<u8>, Vec<u8>), ConnectError> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = find_header_end(&buf) {
            let leftover = buf.split_off(end);
            return Ok((buf, leftover));
        }
        if buf.len() >= max_bytes {
            return Err(ConnectError::HeaderTooLarge);
        }
        let read_limit = (max_bytes - buf.len()).min(chunk.len());
        let n = stream
            .read(&mut chunk[..read_limit])
            .await
            .map_err(|_| ConnectError::BadRequest)?;
        if n == 0 {
            return Err(ConnectError::BadRequest);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

#[derive(Debug, PartialEq, Eq)]
struct ConnectTarget {
    host: String,
    port: u16,
}

fn parse_connect_request(head: &[u8]) -> Result<ConnectTarget, ConnectError> {
    let text = std::str::from_utf8(head).map_err(|_| ConnectError::BadRequest)?;
    let (request_line, _) = text.split_once("\r\n").ok_or(ConnectError::BadRequest)?;
    let mut parts = request_line.split(' ');
    let method = parts.next().ok_or(ConnectError::BadRequest)?;
    let authority = parts.next().ok_or(ConnectError::BadRequest)?;
    let version = parts.next().ok_or(ConnectError::BadRequest)?;
    if parts.next().is_some() {
        return Err(ConnectError::BadRequest);
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(ConnectError::BadRequest);
    }
    if method != "CONNECT" {
        return Err(ConnectError::MethodNotAllowed);
    }
    parse_authority(authority)
}

fn parse_authority(authority: &str) -> Result<ConnectTarget, ConnectError> {
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'/' | b'?' | b'#' | b'@'))
    {
        return Err(ConnectError::BadRequest);
    }

    let (host, port_str) = if let Some(rest) = authority.strip_prefix('[') {
        let (ipv6, port_str) = rest.split_once("]:").ok_or(ConnectError::BadRequest)?;
        if ipv6.parse::<Ipv6Addr>().is_err() {
            return Err(ConnectError::BadRequest);
        }
        (ipv6, port_str)
    } else {
        let (host, port_str) = authority.rsplit_once(':').ok_or(ConnectError::BadRequest)?;
        if host.contains(':') {
            return Err(ConnectError::BadRequest);
        }
        (host, port_str)
    };

    if host.is_empty() || host.len() > u8::MAX as usize {
        return Err(ConnectError::BadRequest);
    }
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConnectError::BadRequest);
    }
    let port: u16 = port_str.parse().map_err(|_| ConnectError::BadRequest)?;
    if port == 0 {
        return Err(ConnectError::BadRequest);
    }

    if host.parse::<IpAddr>().is_err() && !is_valid_hostname(host) {
        return Err(ConnectError::BadRequest);
    }

    Ok(ConnectTarget {
        host: host.to_owned(),
        port,
    })
}

fn is_valid_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// The listener has no client authentication. Only tunnel playback hosts,
/// never arbitrary destinations using the user's proxy credentials. DNS is
/// resolved upstream, so checking literal private addresses alone is insufficient.
fn validate_target(host: &str, port: u16) -> Result<(), ConnectError> {
    let host = host.to_ascii_lowercase();
    let spotify = host.ends_with(".spotify.com");
    let audio = host.ends_with(".spotifycdn.com")
        || host.ends_with(".scdn.co")
        || host == "audio-ak-spotify-com.akamaized.net";
    if (spotify && ALLOWED_TARGET_PORTS.contains(&port)) || (audio && port == 443) {
        Ok(())
    } else {
        Err(ConnectError::Forbidden)
    }
}

async fn dial_upstream(
    upstream: &UpstreamProxy,
    target_host: &str,
    target_port: u16,
) -> Result<(TcpStream, Vec<u8>), ConnectError> {
    match &upstream.0 {
        UpstreamProxyKind::Socks5 { host, port, auth } => {
            let stream = dial_socks5(host, *port, auth.as_ref(), target_host, target_port).await?;
            Ok((stream, Vec::new()))
        }
        UpstreamProxyKind::HttpConnect {
            host,
            port,
            basic_auth,
        } => dial_http_connect(host, *port, basic_auth.as_str(), target_host, target_port).await,
        UpstreamProxyKind::SniDirect { route } => {
            let stream = if let Some(pinned) = route.resolve_host(target_host, target_port) {
                TcpStream::connect(pinned)
                    .await
                    .map_err(|_| ConnectError::BadGateway)?
            } else {
                TcpStream::connect((target_host, target_port))
                    .await
                    .map_err(|_| ConnectError::BadGateway)?
            };
            let _ = stream.set_nodelay(true);
            Ok((stream, Vec::new()))
        }
    }
}

async fn dial_socks5(
    proxy_host: &str,
    proxy_port: u16,
    auth: Option<&Socks5Auth>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, ConnectError> {
    if let Some(cred) = auth
        && (cred.username.as_str().len() > u8::MAX as usize
            || cred.password.as_str().len() > u8::MAX as usize)
    {
        return Err(ConnectError::ProxyAuthRequired);
    }

    let mut stream = TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    let _ = stream.set_nodelay(true);

    // RFC 1928 method negotiation.
    let greeting: &[u8] = if auth.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|_| ConnectError::BadGateway)?;

    let mut method_reply = [0u8; 2];
    stream
        .read_exact(&mut method_reply)
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    if method_reply[0] != 0x05 {
        return Err(ConnectError::BadGateway);
    }

    match method_reply[1] {
        0x00 => {}
        0x02 => {
            let Some(cred) = auth else {
                return Err(ConnectError::ProxyAuthRequired);
            };
            let user_bytes = cred.username.as_str().as_bytes();
            let pass_bytes = cred.password.as_str().as_bytes();
            let mut auth_req = Vec::with_capacity(3 + user_bytes.len() + pass_bytes.len());
            auth_req.push(0x01);
            auth_req.push(user_bytes.len() as u8);
            auth_req.extend_from_slice(user_bytes);
            auth_req.push(pass_bytes.len() as u8);
            auth_req.extend_from_slice(pass_bytes);
            stream
                .write_all(&auth_req)
                .await
                .map_err(|_| ConnectError::BadGateway)?;

            let mut auth_reply = [0u8; 2];
            stream
                .read_exact(&mut auth_reply)
                .await
                .map_err(|_| ConnectError::BadGateway)?;
            if auth_reply[0] != 0x01 || auth_reply[1] != 0x00 {
                return Err(ConnectError::ProxyAuthRequired);
            }
        }
        0xFF => return Err(ConnectError::ProxyAuthRequired),
        _ => return Err(ConnectError::BadGateway),
    }

    // RFC 1928 CONNECT request. Hostnames always use ATYP 0x03 (remote DNS).
    let mut connect_req = Vec::with_capacity(7 + target_host.len());
    connect_req.extend_from_slice(&[0x05, 0x01, 0x00]);
    let len = u8::try_from(target_host.len()).map_err(|_| ConnectError::BadRequest)?;
    connect_req.extend_from_slice(&[0x03, len]);
    connect_req.extend_from_slice(target_host.as_bytes());
    connect_req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&connect_req)
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    stream.flush().await.map_err(|_| ConnectError::BadGateway)?;

    let mut reply_head = [0u8; 4];
    stream
        .read_exact(&mut reply_head)
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    if reply_head[0] != 0x05 {
        return Err(ConnectError::BadGateway);
    }
    match reply_head[1] {
        0x00 => {}
        0x02 => return Err(ConnectError::Forbidden),
        0x06 => return Err(ConnectError::GatewayTimeout),
        _ => return Err(ConnectError::BadGateway),
    }

    // Drain BND.ADDR + BND.PORT before handing the stream to the tunnel.
    match reply_head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|_| ConnectError::BadGateway)?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|_| ConnectError::BadGateway)?;
            let mut rest = vec![0u8; usize::from(len[0]) + 2];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|_| ConnectError::BadGateway)?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|_| ConnectError::BadGateway)?;
        }
        _ => return Err(ConnectError::BadGateway),
    }

    Ok(stream)
}

async fn dial_http_connect(
    proxy_host: &str,
    proxy_port: u16,
    basic_auth_header: &str,
    target_host: &str,
    target_port: u16,
) -> Result<(TcpStream, Vec<u8>), ConnectError> {
    let mut stream = TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    let _ = stream.set_nodelay(true);

    let authority = format!("{target_host}:{target_port}");
    let request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: {basic_auth_header}\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    stream.flush().await.map_err(|_| ConnectError::BadGateway)?;

    let (head, leftover) = read_http_head(&mut stream, MAX_UPSTREAM_RESPONSE_BYTES)
        .await
        .map_err(|_| ConnectError::BadGateway)?;
    let status = parse_http_status(&head).ok_or(ConnectError::BadGateway)?;
    match status {
        200 => Ok((stream, leftover)),
        403 => Err(ConnectError::Forbidden),
        407 => Err(ConnectError::ProxyAuthRequired),
        504 => Err(ConnectError::GatewayTimeout),
        _ => Err(ConnectError::BadGateway),
    }
}

fn parse_http_status(head: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(head).ok()?;
    let (status_line, _) = text.split_once("\r\n")?;
    let rest = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))?;
    let code_str = rest.get(..3)?;
    if !code_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    code_str.parse().ok()
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.trim_start_matches('[').trim_end_matches(']')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ProxyMode, Settings};

    #[test]
    fn debug_output_never_exposes_proxy_credentials() {
        let socks = UpstreamProxy::socks5(
            "127.0.0.1",
            40000,
            Some(Socks5Auth::new("alice-secret".into(), "pass-secret".into())),
        );
        let http =
            UpstreamProxy::http_connect_basic("127.0.0.1", 8080, "alice-secret", "pass-secret")
                .unwrap();
        let socks_debug = format!("{socks:?}");
        let http_debug = format!("{http:?}");
        assert!(!socks_debug.contains("alice-secret"));
        assert!(!socks_debug.contains("pass-secret"));
        assert!(!http_debug.contains("alice-secret"));
        assert!(!http_debug.contains("pass-secret"));
        assert!(!http_debug.contains("Basic "));
    }

    #[test]
    fn resolve_maps_manual_and_system_proxy_modes_without_silent_fallback() {
        assert_eq!(
            EngineProxyTarget::resolve(&ProxyConfig::Off),
            EngineProxyTarget::Direct
        );
        assert!(matches!(
            EngineProxyTarget::resolve(&ProxyConfig::Invalid("bad port".into())),
            EngineProxyTarget::Unsupported(_)
        ));

        let unauth_http = Settings {
            proxy_mode: ProxyMode::Http,
            proxy_host: "127.0.0.1".into(),
            proxy_port: "8080".into(),
            ..Default::default()
        }
        .proxy_config()
        .unwrap();
        assert!(matches!(
            EngineProxyTarget::resolve(&unauth_http),
            EngineProxyTarget::DirectHttp(_)
        ));

        let auth_http = Settings {
            proxy_mode: ProxyMode::Http,
            proxy_host: "127.0.0.1".into(),
            proxy_port: "8080".into(),
            proxy_username: "user".into(),
            proxy_password: "secret".into(),
            ..Default::default()
        }
        .proxy_config()
        .unwrap();
        assert!(matches!(
            EngineProxyTarget::resolve(&auth_http),
            EngineProxyTarget::Bridge(UpstreamProxy(UpstreamProxyKind::HttpConnect {
                port: 8080,
                ..
            }))
        ));

        let user_only_http = Settings {
            proxy_mode: ProxyMode::Http,
            proxy_host: "127.0.0.1".into(),
            proxy_port: "8080".into(),
            proxy_username: "user".into(),
            ..Default::default()
        }
        .proxy_config()
        .unwrap();
        assert!(
            matches!(
                EngineProxyTarget::resolve(&user_only_http),
                EngineProxyTarget::Unsupported(_)
            ),
            "authenticated HTTP without password must fail closed instead of falling back direct"
        );

        let warp_socks = Settings {
            proxy_mode: ProxyMode::Socks,
            proxy_host: "127.0.0.1".into(),
            proxy_port: "40000".into(),
            ..Default::default()
        }
        .proxy_config()
        .unwrap();
        assert_eq!(
            EngineProxyTarget::resolve(&warp_socks),
            EngineProxyTarget::Bridge(UpstreamProxy::socks5("127.0.0.1", 40000, None))
        );

        let auth_socks = Settings {
            proxy_mode: ProxyMode::Socks,
            proxy_host: "::1".into(),
            proxy_port: "1080".into(),
            proxy_username: "user".into(),
            proxy_password: "secret".into(),
            ..Default::default()
        }
        .proxy_config()
        .unwrap();
        assert_eq!(
            EngineProxyTarget::resolve(&auth_socks),
            EngineProxyTarget::Bridge(UpstreamProxy::socks5(
                "::1",
                1080,
                Some(Socks5Auth::new("user".into(), "secret".into()))
            ))
        );
    }

    #[test]
    fn resolve_system_intercept_covers_socks5_auth_http_and_rejects_unsupported_schemes() {
        let dest = http::Uri::from_static("https://apresolve.spotify.com");

        let plain_http = hyper_util::client::proxy::matcher::Matcher::builder()
            .https("http://127.0.0.1:8080")
            .build()
            .intercept(&dest)
            .unwrap();
        assert!(matches!(
            resolve_system_intercept(&plain_http),
            EngineProxyTarget::DirectHttp(_)
        ));

        let auth_http = hyper_util::client::proxy::matcher::Matcher::builder()
            .https("http://alice:secret@127.0.0.1:8080")
            .build()
            .intercept(&dest)
            .unwrap();
        assert!(matches!(
            resolve_system_intercept(&auth_http),
            EngineProxyTarget::Bridge(UpstreamProxy(UpstreamProxyKind::HttpConnect {
                port: 8080,
                ..
            }))
        ));

        let socks5 = hyper_util::client::proxy::matcher::Matcher::builder()
            .all("socks5://127.0.0.1:40000")
            .build()
            .intercept(&dest)
            .unwrap();
        assert_eq!(
            resolve_system_intercept(&socks5),
            EngineProxyTarget::Bridge(UpstreamProxy::socks5("127.0.0.1", 40000, None))
        );

        let socks5h_auth = hyper_util::client::proxy::matcher::Matcher::builder()
            .all("socks5h://alice:secret@[::1]:1080")
            .build()
            .intercept(&dest)
            .unwrap();
        assert_eq!(
            resolve_system_intercept(&socks5h_auth),
            EngineProxyTarget::Bridge(UpstreamProxy::socks5(
                "::1",
                1080,
                Some(Socks5Auth::new("alice".into(), "secret".into()))
            ))
        );

        let https_proxy = hyper_util::client::proxy::matcher::Matcher::builder()
            .https("https://proxy.example:8443")
            .build()
            .intercept(&dest)
            .unwrap();
        assert!(matches!(
            resolve_system_intercept(&https_proxy),
            EngineProxyTarget::Unsupported(_)
        ));
    }

    #[test]
    fn target_policy_allows_spotify_endpoints_and_blocks_ssrf_or_arbitrary_ports() {
        assert!(validate_target("apresolve.spotify.com", 443).is_ok());
        assert!(validate_target("ap-gew4.spotify.com", 4070).is_ok());
        assert!(validate_target("ap-gew4.spotify.com", 80).is_ok());
        assert!(validate_target("audio-cf.spotifycdn.com", 443).is_ok());

        assert!(validate_target("audio4-fa.scdn.co", 443).is_ok());
        assert!(validate_target("audio-ak-spotify-com.akamaized.net", 443).is_ok());
        assert!(validate_target("AP.SPOTIFY.COM", 443).is_ok());
        assert!(validate_target("audio-cf.spotifycdn.com", 4070).is_err());

        // Non-Spotify ports are refused.
        assert_eq!(
            validate_target("apresolve.spotify.com", 22),
            Err(ConnectError::Forbidden)
        );
        assert_eq!(
            validate_target("apresolve.spotify.com", 8989),
            Err(ConnectError::Forbidden)
        );

        // Localhost, LAN, metadata, NAT64, and single-label hosts are refused.
        for blocked in [
            "example.org",
            "other.akamaized.net",
            "spotify.com.example.org",
            "nonspotify.com",
            "203.1.2.3",
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "64:ff9b::127.0.0.1",
            "2002:7f00:1::1",
            "localhost",
            "api.localhost",
            "printer.local",
            "metadata.internal",
            "intranet",
        ] {
            assert_eq!(
                validate_target(blocked, 443),
                Err(ConnectError::Forbidden),
                "target {blocked} must be blocked"
            );
        }
    }

    #[test]
    fn connect_request_parser_rejects_malformed_and_non_connect_methods() {
        let ok =
            parse_connect_request(b"CONNECT apresolve.spotify.com:443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(
            ok,
            ConnectTarget {
                host: "apresolve.spotify.com".into(),
                port: 443
            }
        );

        assert_eq!(
            parse_connect_request(b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n"),
            Err(ConnectError::MethodNotAllowed)
        );
        assert_eq!(
            parse_connect_request(b"CONNECT bad/host:443 HTTP/1.1\r\n\r\n"),
            Err(ConnectError::BadRequest)
        );
        assert_eq!(
            parse_connect_request(b"CONNECT example.com:0 HTTP/1.1\r\n\r\n"),
            Err(ConnectError::BadRequest)
        );
    }

    #[tokio::test]
    async fn bridge_tunnels_librespot_connect_over_socks5_with_remote_dns_and_auth() {
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();

        let socks_server = tokio::spawn(async move {
            let (mut sock, _) = socks_listener.accept().await.unwrap();
            let mut head = [0u8; 2];
            sock.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], 0x05);
            let mut methods = vec![0u8; usize::from(head[1])];
            sock.read_exact(&mut methods).await.unwrap();
            assert!(methods.contains(&0x02));
            sock.write_all(&[0x05, 0x02]).await.unwrap();

            // Verify RFC 1929 credentials.
            let mut auth_head = [0u8; 2];
            sock.read_exact(&mut auth_head).await.unwrap();
            assert_eq!(auth_head[0], 0x01);
            let mut user = vec![0u8; usize::from(auth_head[1])];
            sock.read_exact(&mut user).await.unwrap();
            let mut plen = [0u8; 1];
            sock.read_exact(&mut plen).await.unwrap();
            let mut pass = vec![0u8; usize::from(plen[0])];
            sock.read_exact(&mut pass).await.unwrap();
            assert_eq!(user, b"warp-user");
            assert_eq!(pass, b"warp-pass");
            sock.write_all(&[0x01, 0x00]).await.unwrap();

            // Verify remote DNS (ATYP = 0x03 DOMAINNAME).
            let mut req = [0u8; 4];
            sock.read_exact(&mut req).await.unwrap();
            assert_eq!(req, [0x05, 0x01, 0x00, 0x03]);
            let mut hlen = [0u8; 1];
            sock.read_exact(&mut hlen).await.unwrap();
            let mut host = vec![0u8; usize::from(hlen[0])];
            sock.read_exact(&mut host).await.unwrap();
            let mut port = [0u8; 2];
            sock.read_exact(&mut port).await.unwrap();
            assert_eq!(host, b"ap-gew4.spotify.com");
            assert_eq!(u16::from_be_bytes(port), 443);

            sock.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();

            // Echo tunneled bytes end-to-end.
            let mut payload = [0u8; 11];
            sock.read_exact(&mut payload).await.unwrap();
            assert_eq!(&payload, b"hello-ap-43");
            sock.write_all(b"ap-ack-0001").await.unwrap();
        });

        let upstream = UpstreamProxy::socks5(
            socks_addr.ip().to_string(),
            socks_addr.port(),
            Some(Socks5Auth::new("warp-user".into(), "warp-pass".into())),
        );
        let bridge = ProxyBridge::for_session(upstream.clone(), None)
            .await
            .unwrap();

        let mut client = TcpStream::connect(bridge.local_addr()).await.unwrap();
        client
            .write_all(b"CONNECT ap-gew4.spotify.com:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let (resp, _) = read_http_head(&mut client, 1024).await.unwrap();
        assert_eq!(parse_http_status(&resp), Some(200));

        // The old engine disappears while the player keeps the active stream.
        let kept = Arc::clone(&bridge);
        drop(bridge);
        let bridge = ProxyBridge::for_session(upstream, Some(&kept))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&bridge, &kept));
        let different = UpstreamProxy::socks5("127.0.0.1", socks_addr.port(), None);
        let replacement = ProxyBridge::for_session(different, Some(&kept))
            .await
            .unwrap();
        assert_ne!(replacement.local_addr(), kept.local_addr());
        drop(kept);
        client.write_all(b"hello-ap-43").await.unwrap();
        let mut reply = [0u8; 11];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"ap-ack-0001");

        socks_server.await.unwrap();
    }

    #[tokio::test]
    async fn bridge_tunnels_authenticated_http_connect_without_leaking_credentials_locally() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let expected_auth = format!(
            "Proxy-Authorization: Basic {}",
            STANDARD.encode("corp-user:corp secret")
        );

        let upstream_server = tokio::spawn(async move {
            let (mut sock, _) = proxy_listener.accept().await.unwrap();
            let (head, _) = read_http_head(&mut sock, 4096).await.unwrap();
            let text = String::from_utf8(head).unwrap();
            assert!(text.starts_with("CONNECT dealer.spotify.com:443 HTTP/1.1\r\n"));
            assert!(
                text.lines().any(|l| l == expected_auth),
                "upstream HTTP proxy did not receive expected Basic auth: {text:?}"
            );
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut ping = [0u8; 4];
            sock.read_exact(&mut ping).await.unwrap();
            assert_eq!(&ping, b"ping");
            sock.write_all(b"pong").await.unwrap();
        });

        let bridge = ProxyBridge::start(
            UpstreamProxy::http_connect_basic(
                proxy_addr.ip().to_string(),
                proxy_addr.port(),
                "corp-user",
                "corp secret",
            )
            .unwrap(),
        )
        .await
        .unwrap();

        // Local URL passed to librespot carries no credentials.
        let local_url = bridge.local_url();
        assert!(local_url.username().is_empty());
        assert!(local_url.password().is_none());

        let mut client = TcpStream::connect(bridge.local_addr()).await.unwrap();
        client
            .write_all(
                b"CONNECT dealer.spotify.com:443 HTTP/1.1\r\nHost: dealer.spotify.com:443\r\n\r\n",
            )
            .await
            .unwrap();
        let (resp, _) = read_http_head(&mut client, 1024).await.unwrap();
        assert_eq!(parse_http_status(&resp), Some(200));

        client.write_all(b"ping").await.unwrap();
        let mut pong = [0u8; 4];
        client.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"pong");

        upstream_server.await.unwrap();
    }

    #[tokio::test]
    async fn bridge_fails_closed_on_blocked_targets_non_connect_and_dead_upstream() {
        // Keep the port reserved. Dropping the listener before dialing lets
        // another test reuse it and can turn a refusal into a timeout.
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead.local_addr().unwrap();
        let refuse = tokio::spawn(async move {
            let (mut sock, _) = dead.accept().await.unwrap();
            let mut greeting = [0u8; 2];
            sock.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting[0], 5);
            // Close before the SOCKS handshake can complete.
        });

        let bridge = ProxyBridge::start(UpstreamProxy::socks5(
            dead_addr.ip().to_string(),
            dead_addr.port(),
            None,
        ))
        .await
        .unwrap();

        for (request, expected_status) in [
            ("GET http://apresolve.spotify.com/ HTTP/1.1\r\n\r\n", 405),
            ("CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT localhost:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT example.org:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT apresolve.spotify.com:22 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT apresolve.spotify.com:443 HTTP/1.1\r\n\r\n", 502),
        ] {
            let mut client = TcpStream::connect(bridge.local_addr()).await.unwrap();
            client.write_all(request.as_bytes()).await.unwrap();
            let (resp, _) = read_http_head(&mut client, 1024).await.unwrap();
            assert_eq!(
                parse_http_status(&resp),
                Some(expected_status),
                "request {request:?}"
            );
        }
        refuse.await.unwrap();
    }
}
