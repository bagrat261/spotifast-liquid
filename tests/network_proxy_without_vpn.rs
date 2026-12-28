//! Targeted local-mock verification for connecting Spotifast without a
//! system-wide VPN (via per-app SOCKS5 such as Cloudflare WARP local proxy
//! mode, or an authenticated HTTP proxy).
//!
//! Separately verifies:
//! 1. Sign-in (token endpoint client over SOCKS5 with remote DNS + loopback OAuth callback)
//! 2. Catalogue & unified third-party lyrics over SOCKS5 (remote DNS, token-free lyrics)
//! 3. Local playback engine (`librespot` HTTP client and Access Point socket) over
//!    the loopback HTTP CONNECT -> SOCKS5 / authenticated HTTP bridge with end-to-end TLS
//! 4. Fail-closed behavior, SSRF/port defenses, credential redaction, teardown, and
//!    extension sandbox isolation from the loopback bridge.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use spotifast::http::{Http, build_client};
use spotifast::lyrics_engine::build_lyrics_http_client_with_proxy;
use spotifast::proxy_bridge::{EngineProxyTarget, ProxyBridge, UpstreamProxy};
use spotifast::settings::{ProxyConfig, ProxyMode, Settings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct MockSocks5Request {
    host: String,
    port: u16,
    stream: TcpStream,
}

/// Accepts one SOCKS5 connection, asserts remote DNS (`ATYP = 0x03`), and
/// returns the established tunnel stream along with observed metadata.
async fn accept_mock_socks5(
    listener: &TcpListener,
    require_auth: Option<(&str, &str)>,
) -> MockSocks5Request {
    let (mut sock, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .expect("timed out waiting for SOCKS5 client")
        .unwrap();

    let mut greeting = [0u8; 2];
    sock.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting[0], 0x05, "must speak SOCKS5");
    let mut methods = vec![0u8; usize::from(greeting[1])];
    sock.read_exact(&mut methods).await.unwrap();

    if let Some((expected_user, expected_pass)) = require_auth {
        assert!(
            methods.contains(&0x02),
            "client must offer RFC 1929 username/password auth"
        );
        sock.write_all(&[0x05, 0x02]).await.unwrap();

        let mut head = [0u8; 2];
        sock.read_exact(&mut head).await.unwrap();
        assert_eq!(head[0], 0x01, "RFC 1929 auth version must be 1");
        let mut user = vec![0u8; usize::from(head[1])];
        sock.read_exact(&mut user).await.unwrap();
        let mut plen = [0u8; 1];
        sock.read_exact(&mut plen).await.unwrap();
        let mut pass = vec![0u8; usize::from(plen[0])];
        sock.read_exact(&mut pass).await.unwrap();

        let user = String::from_utf8(user).unwrap();
        let pass = String::from_utf8(pass).unwrap();
        assert_eq!(user, expected_user);
        assert_eq!(pass, expected_pass);
        sock.write_all(&[0x01, 0x00]).await.unwrap();
    } else {
        assert!(methods.contains(&0x00), "client must offer NO_AUTH");
        sock.write_all(&[0x05, 0x00]).await.unwrap();
    }

    let mut req = [0u8; 4];
    sock.read_exact(&mut req).await.unwrap();
    assert_eq!(
        req,
        [0x05, 0x01, 0x00, 0x03],
        "client must request CONNECT with ATYP=0x03 (remote DNS at proxy)"
    );
    let mut hlen = [0u8; 1];
    sock.read_exact(&mut hlen).await.unwrap();
    let mut host_bytes = vec![0u8; usize::from(hlen[0])];
    sock.read_exact(&mut host_bytes).await.unwrap();
    let mut port_bytes = [0u8; 2];
    sock.read_exact(&mut port_bytes).await.unwrap();

    sock.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
        .await
        .unwrap();

    MockSocks5Request {
        host: String::from_utf8(host_bytes).unwrap(),
        port: u16::from_be_bytes(port_bytes),
        stream: sock,
    }
}

async fn read_http_request_head(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut byte).await.unwrap();
        assert!(n > 0, "unexpected EOF reading HTTP head");
        buf.push(byte[0]);
        assert!(buf.len() < 8192);
    }
    String::from_utf8(buf).unwrap()
}

/// 1. Sign-in path: OAuth token client uses SOCKS5 with remote DNS (`socks5h://`)
/// while the local loopback OAuth callback remains reachable directly on `127.0.0.1`.
#[tokio::test]
async fn signin_token_client_and_loopback_callback_work_with_socks5_proxy() {
    let socks = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks_addr = socks.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let mut req = accept_mock_socks5(&socks, None).await;
        assert_eq!(req.host, "accounts.spotify.invalid");
        assert_eq!(req.port, 80);

        let head = read_http_request_head(&mut req.stream).await;
        assert!(head.starts_with("POST /api/token HTTP/1.1\r\n"));
        // Drain the POST form body before responding so Windows TCP does not send RST.
        let content_length: usize = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut req_body = vec![0u8; content_length];
        req.stream.read_exact(&mut req_body).await.unwrap();
        let form = String::from_utf8(req_body).unwrap();
        assert!(form.contains("grant_type=authorization_code") && form.contains("code=abc"));

        let body = r#"{"access_token":"tok","refresh_token":"ref","expires_in":3600}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        req.stream.write_all(response.as_bytes()).await.unwrap();
        let _ = req.stream.shutdown().await;
    });

    let proxy = Settings {
        proxy_mode: ProxyMode::Socks,
        proxy_host: socks_addr.ip().to_string(),
        proxy_port: socks_addr.port().to_string(),
        ..Default::default()
    }
    .proxy_config()
    .unwrap();

    let client = build_client(&proxy).unwrap();
    let resp = client
        .post("http://accounts.spotify.invalid/api/token")
        .form(&[("grant_type", "authorization_code"), ("code", "abc")])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let token: spotifast::auth::TokenResponse = resp.json().await.unwrap();
    assert_eq!(token.access_token, "tok");
    assert_eq!(token.refresh_token.as_deref(), Some("ref"));
    server.await.unwrap();

    // Verify local OAuth redirect listener still works on loopback independently of SOCKS5.
    let listener = spotifast::auth::listen_for_redirect(0).unwrap();
    let callback_port = listener.local_addr().unwrap().port();
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let wait = tokio::spawn(async move {
        spotifast::auth::wait_for_code_on_listener(listener, "expected-state", cancel_rx).await
    });
    let mut browser = TcpStream::connect(("127.0.0.1", callback_port))
        .await
        .unwrap();
    browser
        .write_all(b"GET /login?code=oauth-code-1&state=expected-state HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let code = tokio::time::timeout(Duration::from_secs(3), wait)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(code, "oauth-code-1");
}

/// 2. Catalogue & unified lyrics path: Web API client and token-free LRCLIB client
/// both follow Spotifast's SOCKS5 proxy with remote DNS and fail closed on invalid proxy.
#[tokio::test]
async fn catalogue_and_lyrics_clients_route_through_socks5_with_remote_dns() {
    let socks = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks_addr = socks.local_addr().unwrap();

    let server = tokio::spawn(async move {
        // First connection: Web API catalogue search.
        let mut api_req = accept_mock_socks5(&socks, Some(("warp-u", "warp-p"))).await;
        assert_eq!(api_req.host, "api.spotify.invalid");
        assert_eq!(api_req.port, 80);
        let api_head = read_http_request_head(&mut api_req.stream).await;
        assert!(api_head.starts_with("GET /v1/search?q=test HTTP/1.1\r\n"));
        api_req
            .stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{\"tracks\":[]}")
            .await
            .unwrap();

        // Second connection: token-free third-party lyrics lookup.
        let mut lyrics_req = accept_mock_socks5(&socks, Some(("warp-u", "warp-p"))).await;
        assert_eq!(lyrics_req.host, "lrclib.invalid");
        assert_eq!(lyrics_req.port, 80);
        let lyrics_head = read_http_request_head(&mut lyrics_req.stream).await;
        assert!(lyrics_head.starts_with("GET /api/get HTTP/1.1\r\n"));
        assert!(
            !lyrics_head.to_ascii_lowercase().contains("authorization:"),
            "third-party lyrics HTTP client must remain token-free"
        );
        lyrics_req
            .stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .await
            .unwrap();
    });

    let proxy = Settings {
        proxy_mode: ProxyMode::Socks,
        proxy_host: socks_addr.ip().to_string(),
        proxy_port: socks_addr.port().to_string(),
        proxy_username: "warp-u".into(),
        proxy_password: "warp-p".into(),
        ..Default::default()
    }
    .proxy_config()
    .unwrap();

    let api_http = Http::from_proxy(&proxy).unwrap().client().unwrap();
    let catalogue = api_http
        .get("http://api.spotify.invalid/v1/search?q=test")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(catalogue, "{\"tracks\":[]}");

    let lyrics_http = build_lyrics_http_client_with_proxy(&proxy).unwrap();
    let lyrics_body = lyrics_http
        .get("http://lrclib.invalid/api/get")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(lyrics_body, "{}");

    server.await.unwrap();

    // Invalid proxy must block lyrics HTTP client creation (no silent direct fallback).
    assert!(build_lyrics_http_client_with_proxy(&ProxyConfig::Invalid("bad port".into())).is_err());
}

/// 3. Playback engine path: `librespot` `HttpClient` (apresolve/login5/spclient/CDN)
/// and `librespot` Access Point connector both tunnel through `ProxyBridge` over
/// SOCKS5 with remote DNS and end-to-end TLS intact.
#[tokio::test]
async fn librespot_http_and_ap_tunnel_through_socks5_bridge_with_remote_dns_and_e2e_tls() {
    let socks = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks_addr = socks.local_addr().unwrap();

    let socks_proxy = Settings {
        proxy_mode: ProxyMode::Socks,
        proxy_host: socks_addr.ip().to_string(),
        proxy_port: socks_addr.port().to_string(),
        ..Default::default()
    }
    .proxy_config()
    .unwrap();

    let upstream = match EngineProxyTarget::resolve(&socks_proxy) {
        EngineProxyTarget::Bridge(upstream) => upstream,
        other => panic!("expected SOCKS5 to resolve to Bridge, got {other:?}"),
    };
    let bridge = ProxyBridge::start(upstream).await.unwrap();
    let bridge_url = bridge.local_url();
    assert_eq!(bridge_url.scheme(), "http");
    assert_eq!(bridge_url.host_str(), Some("127.0.0.1"));
    assert!(bridge_url.username().is_empty());
    assert!(bridge_url.password().is_none());

    // (3a + 3b) Exercise the real `librespot_core::Session::connect` end-to-end:
    // 1. `apresolve` (`HttpClient`) tunnels `https://apresolve.spotify.com/` over
    //    `ProxyBridge` -> SOCKS5 (`ATYP = 0x03`, remote DNS) with an end-to-end
    //    TLS ClientHello (SNI `apresolve.spotify.com`) that `librespot` validates.
    // 2. Access Point (`socket::connect` + `proxytunnel`) tunnels `ap.spotify.com:443`
    //    over `ProxyBridge` -> SOCKS5 (`ATYP = 0x03`, remote DNS) and writes its
    //    real AP ClientHello bytes.
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, u16, Vec<u8>)>::new()));
    let observed_server = std::sync::Arc::clone(&observed);
    let socks_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = socks.accept().await else {
                break;
            };
            let observed = std::sync::Arc::clone(&observed_server);
            tokio::spawn(async move {
                let mut greeting = [0u8; 2];
                if sock.read_exact(&mut greeting).await.is_err() {
                    return;
                }
                assert_eq!(greeting[0], 0x05);
                let mut methods = vec![0u8; usize::from(greeting[1])];
                if sock.read_exact(&mut methods).await.is_err() {
                    return;
                }
                if sock.write_all(&[0x05, 0x00]).await.is_err() {
                    return;
                }
                let mut req = [0u8; 4];
                if sock.read_exact(&mut req).await.is_err() {
                    return;
                }
                assert_eq!(
                    req,
                    [0x05, 0x01, 0x00, 0x03],
                    "librespot tunnel must use SOCKS5 CONNECT with ATYP=0x03 (remote DNS)"
                );
                let mut hlen = [0u8; 1];
                if sock.read_exact(&mut hlen).await.is_err() {
                    return;
                }
                let mut host_bytes = vec![0u8; usize::from(hlen[0])];
                if sock.read_exact(&mut host_bytes).await.is_err() {
                    return;
                }
                let mut port_bytes = [0u8; 2];
                if sock.read_exact(&mut port_bytes).await.is_err() {
                    return;
                }
                let host = String::from_utf8(host_bytes).unwrap();
                let port = u16::from_be_bytes(port_bytes);
                if sock
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .is_err()
                {
                    return;
                }
                let mut first = [0u8; 256];
                let n = sock.read(&mut first).await.unwrap_or(0);
                observed
                    .lock()
                    .unwrap()
                    .push((host, port, first[..n].to_vec()));
                // Reply with non-TLS garbage so TLS/AP handshakes fail fast and verify
                // librespot rejects untrusted/invalid peers.
                let _ = sock.write_all(b"not-a-valid-spotify-peer").await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let session_config = librespot_core::config::SessionConfig {
        proxy: Some(bridge_url),
        ..librespot_core::config::SessionConfig::default()
    };
    let session = librespot_core::session::Session::new(session_config, None);
    let credentials =
        librespot_core::authentication::Credentials::with_password("test-user", "test-pass");
    let connect_result =
        tokio::time::timeout(Duration::from_secs(10), session.connect(credentials, false))
            .await
            .expect("mocked librespot session connect should fail promptly");
    assert!(
        connect_result.is_err(),
        "invalid/non-TLS mock peer must be rejected"
    );
    socks_task.abort();

    let records = observed.lock().unwrap();
    let apresolve = records
        .iter()
        .find(|(host, port, _)| host == "apresolve.spotify.com" && *port == 443)
        .expect("librespot apresolve must tunnel through SOCKS5 with remote DNS");
    assert!(
        apresolve.2.len() >= 5 && apresolve.2[0] == 0x16 && apresolve.2[1] == 0x03,
        "bridge must preserve end-to-end TLS ClientHello for apresolve"
    );
    assert!(
        apresolve
            .2
            .windows(b"apresolve.spotify.com".len())
            .any(|w| w == b"apresolve.spotify.com"),
        "TLS ClientHello SNI must carry apresolve.spotify.com end-to-end"
    );

    let ap = records
        .iter()
        .find(|(host, port, _)| host == "ap.spotify.com" && *port == 443)
        .expect("librespot AP socket must tunnel through SOCKS5 on port 443 with remote DNS");
    assert!(
        !ap.2.is_empty(),
        "librespot AP socket must send ClientHello bytes through the SOCKS5 tunnel"
    );
}

/// 3c. Playback engine path over authenticated HTTP CONNECT proxy:
/// credentials stay inside `ProxyBridge` and are injected upstream without
/// appearing in `librespot`'s proxy URL or logs.
#[tokio::test]
async fn librespot_http_client_tunnels_through_authenticated_http_proxy_bridge() {
    let upstream_http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_http.local_addr().unwrap();
    let expected_auth = format!(
        "Proxy-Authorization: Basic {}",
        STANDARD.encode("proxy-user:proxy-pass")
    );

    let server = tokio::spawn(async move {
        let (mut sock, _) = upstream_http.accept().await.unwrap();
        let head = read_http_request_head(&mut sock).await;
        assert!(head.starts_with("CONNECT login5.spotify.com:443 HTTP/1.1\r\n"));
        assert!(
            head.lines().any(|line| line == expected_auth),
            "upstream HTTP proxy must receive Basic auth header"
        );
        sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .unwrap();
        let mut tls_bytes = [0u8; 64];
        let n = sock.read(&mut tls_bytes).await.unwrap();
        assert!(n >= 2 && tls_bytes[0] == 0x16 && tls_bytes[1] == 0x03);
        let _ = sock.shutdown().await;
    });

    let proxy = Settings {
        proxy_mode: ProxyMode::Http,
        proxy_host: upstream_addr.ip().to_string(),
        proxy_port: upstream_addr.port().to_string(),
        proxy_username: "proxy-user".into(),
        proxy_password: "proxy-pass".into(),
        ..Default::default()
    }
    .proxy_config()
    .unwrap();

    let upstream = match EngineProxyTarget::resolve(&proxy) {
        EngineProxyTarget::Bridge(upstream) => upstream,
        other => panic!("expected authenticated HTTP to resolve to Bridge, got {other:?}"),
    };
    let bridge = ProxyBridge::start(upstream).await.unwrap();
    let bridge_url = bridge.local_url();
    assert!(!bridge_url.as_str().contains("proxy-user"));
    assert!(!bridge_url.as_str().contains("proxy-pass"));

    let librespot_http = librespot_core::http_client::HttpClient::new(Some(&bridge_url));
    let req = http::Request::builder()
        .method("POST")
        .uri("https://login5.spotify.com/v3/login")
        .body(Default::default())
        .unwrap();
    let _ = librespot_http.request(req).await;

    server.await.unwrap();
}

/// 4. Security boundaries: no hidden direct fallback on SOCKS5 auth failure,
/// clean listener shutdown on drop, and extension SSRF isolation from the bridge.
#[tokio::test]
async fn bridge_refuses_direct_fallback_cleans_up_on_drop_and_stays_isolated_from_extensions() {
    let socks = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks_addr = socks.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut sock, _) = socks.accept().await.unwrap();
        let mut greeting = [0u8; 2];
        sock.read_exact(&mut greeting).await.unwrap();
        let mut methods = vec![0u8; usize::from(greeting[1])];
        sock.read_exact(&mut methods).await.unwrap();
        // Reject all auth methods (0xFF).
        sock.write_all(&[0x05, 0xFF]).await.unwrap();
    });

    let bridge = ProxyBridge::start(UpstreamProxy::socks5(
        socks_addr.ip().to_string(),
        socks_addr.port(),
        None,
    ))
    .await
    .unwrap();
    let local_addr = bridge.local_addr();

    // Sandboxed JS extensions must never be able to reach the local proxy bridge,
    // even if a permissive HTTPS allowlist tried to name loopback.
    #[cfg(feature = "extensions")]
    {
        use spotifast::extensions::security::{
            NetworkDecision, NetworkPolicy, validate_network_url,
        };
        let bridge_url = bridge.local_url();
        let deny = NetworkPolicy::DenyByDefault;
        let loopback_allowlist = NetworkPolicy::HttpsAllowlist(vec!["127.0.0.1".into()]);
        assert!(
            matches!(
                validate_network_url(bridge_url.as_str(), &deny),
                NetworkDecision::Denied(_)
            ),
            "extension URL validator must block HTTP loopback bridge"
        );
        let https_bridge = format!("https://{local_addr}/");
        assert!(
            matches!(
                validate_network_url(&https_bridge, &loopback_allowlist),
                NetworkDecision::Denied(_)
            ),
            "extension SSRF guard must block loopback bridge even under an allowlist"
        );
    }

    let mut raw_client = TcpStream::connect(local_addr).await.unwrap();
    raw_client
        .write_all(b"CONNECT ap-gew4.spotify.com:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let reply = read_http_request_head(&mut raw_client).await;
    assert!(
        reply.starts_with("HTTP/1.1 407 "),
        "SOCKS5 auth rejection must fail closed with HTTP 407, got {reply:?}"
    );
    server.await.unwrap();

    // Dropping the bridge must immediately close the loopback listener.
    drop(bridge);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        TcpStream::connect(local_addr).await.is_err(),
        "dropped bridge must no longer accept connections"
    );
}
