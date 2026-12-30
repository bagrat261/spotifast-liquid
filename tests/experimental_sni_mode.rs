//! Targeted offline integration tests for Experimental SNI Mode (without WARP).
//!
//! Uses a pure-Rust `ring` P-256 X.509 v3 test CA and real `rustls` TLS 1.3
//! listeners on loopback addresses to verify:
//! 1. Automatic route selection from a candidate IP list (skipping refused ports,
//!    wrong-hostname TLS certs, and HTTP 503/451 responses).
//! 2. Standard TLS verification enforcement (hostname mismatch and untrusted
//!    self-signed certificates are rejected; never disabled).
//! 3. Token-free probing (no Authorization, Cookie, or Client ID sent; exact
//!    Spotify TLS SNI observed).
//! 4. Latency-based selection between working candidates.
//! 5. Fail-closed refusal when no candidate succeeds.
//! 6. Exact Spotify allowlist + direct passthrough for non-Spotify hosts while
//!    temporarily overriding a saved WARP SOCKS5 proxy without modifying settings.
//! 7. `ProxyBridge` SNI direct tunneling for `librespot` (end-to-end raw tunnel,
//!    SSRF/non-Spotify rejection, and clean restoration of saved WARP route).
//! 8. CLI `--sni-check` validation and non-GUI exit behavior.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use spotifast::http::build_client_with_sni;
use spotifast::proxy_bridge::{EngineProxyTarget, ProxyBridge, UpstreamProxy};
use spotifast::settings::{ProxyConfig, ProxyMode, Settings};
use spotifast::sni::{
    ProbeOptions, SniRoute, SniSpec, probe_and_select_with_options,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// ---------------------------------------------------------------------------
// Minimal pure-Rust ASN.1 DER / X.509 v3 P-256 certificate builder (test only)
// ---------------------------------------------------------------------------

fn der_len(len: usize) -> Vec<u8> {
    if len < 0x80 {
        vec![len as u8]
    } else if len <= 0xff {
        vec![0x81, len as u8]
    } else {
        vec![0x82, (len >> 8) as u8, (len & 0xff) as u8]
    }
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 3 + content.len());
    out.push(tag);
    out.extend_from_slice(&der_len(content.len()));
    out.extend_from_slice(content);
    out
}

fn der_seq(items: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend_from_slice(item);
    }
    der_tlv(0x30, &body)
}

fn der_set(items: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend_from_slice(item);
    }
    der_tlv(0x31, &body)
}

fn der_int_u64(val: u64) -> Vec<u8> {
    let bytes = val.to_be_bytes();
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    let slice = &bytes[start..];
    let mut body = Vec::new();
    if slice[0] & 0x80 != 0 {
        body.push(0x00);
    }
    body.extend_from_slice(slice);
    der_tlv(0x02, &body)
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(1 + bytes.len());
    body.push(0x00);
    body.extend_from_slice(bytes);
    der_tlv(0x03, &body)
}

fn der_octet_string(bytes: &[u8]) -> Vec<u8> {
    der_tlv(0x04, bytes)
}

fn der_oid(arcs: &[u32]) -> Vec<u8> {
    let mut body = Vec::new();
    body.push((arcs[0] * 40 + arcs[1]) as u8);
    for &arc in &arcs[2..] {
        let mut tmp = Vec::new();
        let mut v = arc;
        tmp.push((v & 0x7f) as u8);
        v >>= 7;
        while v > 0 {
            tmp.push(((v & 0x7f) as u8) | 0x80);
            v >>= 7;
        }
        tmp.reverse();
        body.extend_from_slice(&tmp);
    }
    der_tlv(0x06, &body)
}

fn der_utf8(s: &str) -> Vec<u8> {
    der_tlv(0x0c, s.as_bytes())
}

fn der_generalized_time(s: &str) -> Vec<u8> {
    der_tlv(0x18, s.as_bytes())
}

fn der_name(cn: &str) -> Vec<u8> {
    let atv = der_seq(&[&der_oid(&[2, 5, 4, 3]), &der_utf8(cn)]);
    let rdn = der_set(&[&atv]);
    der_seq(&[&rdn])
}

fn der_ecdsa_sha256_alg() -> Vec<u8> {
    // 1.2.840.10045.4.3.2 (ecdsa-with-SHA256)
    der_seq(&[&der_oid(&[1, 2, 840, 10045, 4, 3, 2])])
}

fn der_p256_spki(pub_bytes: &[u8]) -> Vec<u8> {
    // id-ecPublicKey (1.2.840.10045.2.1), prime256v1 (1.2.840.10045.3.1.7)
    let alg = der_seq(&[
        &der_oid(&[1, 2, 840, 10045, 2, 1]),
        &der_oid(&[1, 2, 840, 10045, 3, 1, 7]),
    ]);
    let spk = der_bit_string(pub_bytes);
    der_seq(&[&alg, &spk])
}

fn der_ext(oid: &[u32], critical: bool, value_der: &[u8]) -> Vec<u8> {
    let oid_der = der_oid(oid);
    let oct = der_octet_string(value_der);
    if critical {
        let crit = der_tlv(0x01, &[0xff]);
        der_seq(&[&oid_der, &crit, &oct])
    } else {
        der_seq(&[&oid_der, &oct])
    }
}

struct TestCert {
    cert_der: Vec<u8>,
    key_pkcs8: Vec<u8>,
}

fn generate_p256_key() -> (Vec<u8>, EcdsaKeyPair) {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
    let pair =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).unwrap();
    (pkcs8.as_ref().to_vec(), pair)
}

fn build_cert(
    serial: u64,
    subject_cn: &str,
    issuer_cn: &str,
    subject_pub: &[u8],
    issuer_key: &EcdsaKeyPair,
    is_ca: bool,
    dns_sans: &[&str],
) -> Vec<u8> {
    let version = der_tlv(0xa0, &der_int_u64(2)); // v3
    let serial_der = der_int_u64(serial);
    let sig_alg = der_ecdsa_sha256_alg();
    let issuer = der_name(issuer_cn);
    let validity = der_seq(&[
        &der_generalized_time("20200101000000Z"),
        &der_generalized_time("20491231235959Z"),
    ]);
    let subject = der_name(subject_cn);
    let spki = der_p256_spki(subject_pub);

    let mut exts = Vec::new();
    if is_ca {
        // BasicConstraints: cA = TRUE
        let bc = der_seq(&[&der_tlv(0x01, &[0xff])]);
        exts.push(der_ext(&[2, 5, 29, 19], true, &bc));
        // KeyUsage: keyCertSign (bit 5) | cRLSign (bit 6)
        let ku = der_tlv(0x03, &[0x01, 0x06]);
        exts.push(der_ext(&[2, 5, 29, 15], true, &ku));
    } else {
        // BasicConstraints: cA = FALSE
        let bc = der_seq(&[]);
        exts.push(der_ext(&[2, 5, 29, 19], true, &bc));
        // KeyUsage: digitalSignature (bit 0)
        let ku = der_tlv(0x03, &[0x07, 0x80]);
        exts.push(der_ext(&[2, 5, 29, 15], true, &ku));
        // ExtendedKeyUsage: id-kp-serverAuth (1.3.6.1.5.5.7.3.1)
        let eku = der_seq(&[&der_oid(&[1, 3, 6, 1, 5, 5, 7, 3, 1])]);
        exts.push(der_ext(&[2, 5, 29, 37], false, &eku));
    }
    if !dns_sans.is_empty() {
        let mut san_items = Vec::new();
        for dns in dns_sans {
            san_items.push(der_tlv(0x82, dns.as_bytes()));
        }
        let san_refs: Vec<&[u8]> = san_items.iter().map(Vec::as_slice).collect();
        let san_seq = der_seq(&san_refs);
        exts.push(der_ext(&[2, 5, 29, 17], false, &san_seq));
    }
    let ext_refs: Vec<&[u8]> = exts.iter().map(Vec::as_slice).collect();
    let exts_wrapped = der_tlv(0xa3, &der_seq(&ext_refs));

    let tbs = der_seq(&[
        &version,
        &serial_der,
        &sig_alg,
        &issuer,
        &validity,
        &subject,
        &spki,
        &exts_wrapped,
    ]);

    let rng = SystemRandom::new();
    let sig = issuer_key.sign(&rng, &tbs).unwrap();
    let sig_bits = der_bit_string(sig.as_ref());
    der_seq(&[&tbs, &sig_alg, &sig_bits])
}

struct TestPki {
    ca_der: Vec<u8>,
    spotify_leaf: TestCert,
    wrong_host_leaf: TestCert,
    untrusted_spotify_leaf: TestCert,
}

fn generate_test_pki() -> TestPki {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (_ca_pkcs8, ca_key) = generate_p256_key();
    let ca_der = build_cert(
        1,
        "Spotifast Test Root CA",
        "Spotifast Test Root CA",
        ca_key.public_key().as_ref(),
        &ca_key,
        true,
        &[],
    );

    let (leaf_pkcs8, leaf_key) = generate_p256_key();
    let spotify_leaf = TestCert {
        cert_der: build_cert(
            2,
            "api.spotify.com",
            "Spotifast Test Root CA",
            leaf_key.public_key().as_ref(),
            &ca_key,
            false,
            &[
                "api.spotify.com",
                "accounts.spotify.com",
                "spclient.wg.spotify.com",
                "apresolve.spotify.com",
            ],
        ),
        key_pkcs8: leaf_pkcs8,
    };

    let (wrong_pkcs8, wrong_key) = generate_p256_key();
    let wrong_host_leaf = TestCert {
        cert_der: build_cert(
            3,
            "wrong.example.test",
            "Spotifast Test Root CA",
            wrong_key.public_key().as_ref(),
            &ca_key,
            false,
            &["wrong.example.test"],
        ),
        key_pkcs8: wrong_pkcs8,
    };

    let (untrusted_pkcs8, untrusted_key) = generate_p256_key();
    let untrusted_spotify_leaf = TestCert {
        cert_der: build_cert(
            4,
            "api.spotify.com",
            "Untrusted Self-Signed",
            untrusted_key.public_key().as_ref(),
            &untrusted_key,
            false,
            &[
                "api.spotify.com",
                "accounts.spotify.com",
                "spclient.wg.spotify.com",
                "apresolve.spotify.com",
            ],
        ),
        key_pkcs8: untrusted_pkcs8,
    };

    TestPki {
        ca_der,
        spotify_leaf,
        wrong_host_leaf,
        untrusted_spotify_leaf,
    }
}

#[derive(Default)]
struct ObservedTlsRequests {
    snis: Vec<String>,
    raw_heads: Vec<String>,
}

struct MockResponse {
    status_line: &'static str,
    extra_headers: &'static str,
    body: &'static str,
}

/// Spawns a real `rustls` TLS 1.3 HTTP/1.1 server on `listener`, recording every
/// observed TLS SNI and raw HTTP request head.
fn spawn_tls_http_server(
    listener: TcpListener,
    cert: &TestCert,
    status_line: &'static str,
    body: &'static str,
    delay: Duration,
) -> (Arc<Mutex<ObservedTlsRequests>>, tokio::task::JoinHandle<()>) {
    spawn_tls_http_server_with_handler(
        listener,
        cert,
        move |_sni, _head| MockResponse {
            status_line,
            extra_headers: "",
            body,
        },
        delay,
    )
}

fn spawn_tls_http_server_with_handler<F>(
    listener: TcpListener,
    cert: &TestCert,
    handler: F,
    delay: Duration,
) -> (Arc<Mutex<ObservedTlsRequests>>, tokio::task::JoinHandle<()>)
where
    F: Fn(&str, &str) -> MockResponse + Send + Sync + 'static,
{
    let config = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pkcs8.clone())),
            )
            .expect("valid test TLS server config"),
    );
    let observed = Arc::new(Mutex::new(ObservedTlsRequests::default()));
    let observed_clone = Arc::clone(&observed);
    let handler = Arc::new(handler);

    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = Arc::clone(&config);
            let observed = Arc::clone(&observed_clone);
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let _ = serve_one_tls_conn(stream, config, observed, handler, delay).await;
            });
        }
    });
    (observed, handle)
}

async fn serve_one_tls_conn<F>(
    mut stream: TcpStream,
    config: Arc<rustls::ServerConfig>,
    observed: Arc<Mutex<ObservedTlsRequests>>,
    handler: Arc<F>,
    delay: Duration,
) -> std::io::Result<()>
where
    F: Fn(&str, &str) -> MockResponse + Send + Sync + 'static,
{
    let mut conn = rustls::ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut read_buf = [0u8; 4096];

    // Complete TLS handshake
    while conn.is_handshaking() {
        while conn.wants_write() {
            let mut out = Vec::new();
            conn.write_tls(&mut out)?;
            if !out.is_empty() {
                stream.write_all(&out).await?;
            }
        }
        if conn.wants_read() {
            let n = stream.read(&mut read_buf).await?;
            if n == 0 {
                return Ok(());
            }
            let mut slice = &read_buf[..n];
            conn.read_tls(&mut slice)?;
            if conn.process_new_packets().is_err() {
                while conn.wants_write() {
                    let mut out = Vec::new();
                    let _ = conn.write_tls(&mut out);
                    if !out.is_empty() {
                        let _ = stream.write_all(&out).await;
                    }
                }
                return Ok(());
            }
        }
    }
    while conn.wants_write() {
        let mut out = Vec::new();
        conn.write_tls(&mut out)?;
        if !out.is_empty() {
            stream.write_all(&out).await?;
        }
    }

    let sni = conn.server_name().unwrap_or_default().to_owned();
    if !sni.is_empty() {
        observed.lock().unwrap().snis.push(sni.clone());
    }

    // Read HTTP request head over TLS (drain any application data already
    // coalesced with the TLS 1.3 Finished flight before reading more TCP bytes).
    let mut req_bytes = Vec::new();
    let mut plain = [0u8; 4096];
    loop {
        loop {
            match std::io::Read::read(&mut conn.reader(), &mut plain) {
                Ok(0) => break,
                Ok(m) => req_bytes.extend_from_slice(&plain[..m]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return Ok(()),
            }
        }
        if req_bytes.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        let n = stream.read(&mut read_buf).await?;
        if n == 0 {
            break;
        }
        let mut slice = &read_buf[..n];
        conn.read_tls(&mut slice)?;
        if conn.process_new_packets().is_err() {
            return Ok(());
        }
    }
    let head = String::from_utf8_lossy(&req_bytes).into_owned();
    observed.lock().unwrap().raw_heads.push(head.clone());

    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }

    let mock = handler(&sni, &head);
    let is_head = head.starts_with("HEAD ");
    let response = if is_head {
        format!(
            "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
            mock.status_line,
            mock.extra_headers,
            mock.body.len()
        )
    } else {
        format!(
            "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            mock.status_line,
            mock.extra_headers,
            mock.body.len(),
            mock.body
        )
    };
    std::io::Write::write_all(&mut conn.writer(), response.as_bytes())?;
    conn.send_close_notify();
    while conn.wants_write() {
        let mut out = Vec::new();
        conn.write_tls(&mut out)?;
        if !out.is_empty() {
            stream.write_all(&out).await?;
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

/// Reserves a port that is free across multiple distinct `127.0.0.X` loopback
/// addresses so we can run simultaneous candidate servers on the same TLS port.
async fn bind_loopback_set(ips: &[Ipv4Addr]) -> (u16, Vec<TcpListener>) {
    for _ in 0..32 {
        let first = TcpListener::bind((ips[0], 0)).await.unwrap();
        let port = first.local_addr().unwrap().port();
        let mut listeners = vec![first];
        let mut all_ok = true;
        for &ip in &ips[1..] {
            match TcpListener::bind((ip, port)).await {
                Ok(l) => listeners.push(l),
                Err(_) => {
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            return (port, listeners);
        }
    }
    panic!("unable to bind shared ephemeral port across loopback addresses");
}

// ---------------------------------------------------------------------------
// 1. Automatic route selection + standard TLS verification + token-free probe
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sni_probe_selects_working_verified_tls_candidate_and_sends_no_secrets() {
    let pki = generate_test_pki();
    // 127.0.0.2 = wrong-hostname cert, 127.0.0.3 = HTTP 503, 127.0.0.4 = healthy Spotify TLS,
    // 127.0.0.5 = reserved then dropped (connection refused).
    let (port, mut listeners) = bind_loopback_set(&[
        Ipv4Addr::new(127, 0, 0, 2),
        Ipv4Addr::new(127, 0, 0, 3),
        Ipv4Addr::new(127, 0, 0, 4),
        Ipv4Addr::new(127, 0, 0, 5),
    ])
    .await;
    let dead_listener = listeners.pop().unwrap();
    let good_listener = listeners.pop().unwrap();
    let err503_listener = listeners.pop().unwrap();
    let wrong_cert_listener = listeners.pop().unwrap();
    drop(dead_listener);

    let (_obs_wrong, h1) = spawn_tls_http_server(
        wrong_cert_listener,
        &pki.wrong_host_leaf,
        "200 OK",
        "wrong-host",
        Duration::ZERO,
    );
    let (_obs_503, h2) = spawn_tls_http_server(
        err503_listener,
        &pki.spotify_leaf,
        "503 Service Unavailable",
        "unavailable",
        Duration::ZERO,
    );
    let (obs_good, h3) = spawn_tls_http_server_with_handler(
        good_listener,
        &pki.spotify_leaf,
        |sni, head| {
            if sni == "accounts.spotify.com" && head.starts_with("HEAD /en/login ") {
                MockResponse {
                    status_line: "200 OK",
                    extra_headers: "",
                    body: "login-page",
                }
            } else {
                MockResponse {
                    status_line: "401 Unauthorized",
                    extra_headers: "",
                    body: "no-token-expected",
                }
            }
        },
        Duration::ZERO,
    );

    let spec = SniSpec::parse_text("127.0.0.5, 127.0.0.2, 127.0.0.3, 127.0.0.4", &[]).unwrap();
    let opts = ProbeOptions::for_local_tls_test(Duration::from_secs(3), port, &pki.ca_der).unwrap();

    let selection = probe_and_select_with_options(&spec, &opts)
        .await
        .expect("probe must select the healthy verified-TLS candidate");

    for host in [
        "api.spotify.com",
        "accounts.spotify.com",
        "spclient.wg.spotify.com",
    ] {
        assert_eq!(
            selection.route.resolve_host(host, port),
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 4)), port)),
            "expected {host} to route to 127.0.0.4"
        );
    }

    // Verify exact SNI values and strictly token-free HEAD requests.
    let guard = obs_good.lock().unwrap();
    let seen_snis: BTreeSet<&str> = guard.snis.iter().map(String::as_str).collect();
    assert!(seen_snis.contains("api.spotify.com"));
    assert!(seen_snis.contains("accounts.spotify.com"));
    assert!(seen_snis.contains("spclient.wg.spotify.com"));
    assert!(!guard.raw_heads.is_empty());
    assert!(
        guard.raw_heads.iter().any(|h| h.starts_with("HEAD /en/login ")),
        "expected accounts.spotify.com probe to request HEAD /en/login, got {:?}",
        guard.raw_heads
    );
    assert!(
        guard.raw_heads.iter().any(|h| h.starts_with("HEAD /v1/me ")),
        "expected api.spotify.com probe to request HEAD /v1/me, got {:?}",
        guard.raw_heads
    );
    for head in &guard.raw_heads {
        assert!(head.starts_with("HEAD "), "probe must use HEAD: {head:?}");
        let lower = head.to_ascii_lowercase();
        assert!(!lower.contains("authorization:"), "probe leaked auth header");
        assert!(!lower.contains("cookie:"), "probe leaked cookie header");
        assert!(!lower.contains("client_id"), "probe leaked client_id");
    }

    h1.abort();
    h2.abort();
    h3.abort();
}

// ---------------------------------------------------------------------------
// 1b. Geo-blocked accounts.spotify.com redirect rejected in favor of unblocked candidate
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sni_probe_rejects_geoblocked_accounts_redirect_and_selects_unblocked_candidate() {
    let pki = generate_test_pki();
    let (port, mut listeners) = bind_loopback_set(&[
        Ipv4Addr::new(127, 0, 0, 30),
        Ipv4Addr::new(127, 0, 0, 31),
    ])
    .await;
    let unblocked_listener = listeners.pop().unwrap();
    let geoblocked_listener = listeners.pop().unwrap();

    // Candidate 1: api.spotify.com returns 401, spclient returns 200, but accounts redirects to why-not-available.
    let (_, h_geo) = spawn_tls_http_server_with_handler(
        geoblocked_listener,
        &pki.spotify_leaf,
        |sni, _head| match sni {
            "accounts.spotify.com" => MockResponse {
                status_line: "301 Moved Permanently",
                extra_headers: "Location: https://www.spotify.com/int/why-not-available/\r\n",
                body: "",
            },
            "api.spotify.com" => MockResponse {
                status_line: "401 Unauthorized",
                extra_headers: "",
                body: "",
            },
            _ => MockResponse {
                status_line: "200 OK",
                extra_headers: "",
                body: "",
            },
        },
        Duration::ZERO,
    );

    // Candidate 2: accounts HEAD /en/login returns 200 OK.
    let (_, h_ok) = spawn_tls_http_server_with_handler(
        unblocked_listener,
        &pki.spotify_leaf,
        |sni, head| match sni {
            "accounts.spotify.com" if head.starts_with("HEAD /en/login ") => MockResponse {
                status_line: "200 OK",
                extra_headers: "",
                body: "",
            },
            "api.spotify.com" => MockResponse {
                status_line: "401 Unauthorized",
                extra_headers: "",
                body: "",
            },
            _ => MockResponse {
                status_line: "200 OK",
                extra_headers: "",
                body: "",
            },
        },
        Duration::ZERO,
    );

    let spec = SniSpec::parse_text("127.0.0.30, 127.0.0.31", &[]).unwrap();
    let opts = ProbeOptions::for_local_tls_test(Duration::from_secs(3), port, &pki.ca_der).unwrap();
    let selection = probe_and_select_with_options(&spec, &opts)
        .await
        .expect("probe must skip geo-blocked candidate and select unblocked candidate");

    let geo_accounts = selection
        .probes
        .iter()
        .find(|p| {
            p.host == "accounts.spotify.com"
                && p.ip == IpAddr::V4(Ipv4Addr::new(127, 0, 0, 30))
        })
        .expect("expected probe record for geo-blocked accounts candidate");
    assert!(!geo_accounts.ok, "geo-blocked candidate must be rejected");
    assert_eq!(geo_accounts.status_code, Some(301));
    assert!(
        geo_accounts
            .error
            .as_deref()
            .is_some_and(|e| e.contains("geo-blocked redirect to") && e.contains("why-not-available")),
        "unexpected error message: {:?}",
        geo_accounts.error
    );

    let winner = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 31)), port);
    for host in [
        "api.spotify.com",
        "accounts.spotify.com",
        "spclient.wg.spotify.com",
    ] {
        assert_eq!(
            selection.route.resolve_host(host, port),
            Some(winner),
            "expected {host} to select unblocked candidate 127.0.0.31"
        );
    }

    h_geo.abort();
    h_ok.abort();
}

// ---------------------------------------------------------------------------
// 1c. apresolve.spotify.com requires GET /?type=accesspoint -> 200 valid JSON
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sni_probe_validates_apresolve_json_with_accesspoint_field() {
    let pki = generate_test_pki();
    let (port, mut listeners) = bind_loopback_set(&[
        Ipv4Addr::new(127, 0, 0, 40),
        Ipv4Addr::new(127, 0, 0, 41),
        Ipv4Addr::new(127, 0, 0, 42),
    ])
    .await;
    let good_listener = listeners.pop().unwrap();
    let missing_field_listener = listeners.pop().unwrap();
    let invalid_json_listener = listeners.pop().unwrap();

    let (_, h1) = spawn_tls_http_server(
        invalid_json_listener,
        &pki.spotify_leaf,
        "200 OK",
        "not-json",
        Duration::ZERO,
    );
    let (_, h2) = spawn_tls_http_server(
        missing_field_listener,
        &pki.spotify_leaf,
        "200 OK",
        r#"{"spclient":[]}"#,
        Duration::ZERO,
    );
    let (obs_good, h3) = spawn_tls_http_server(
        good_listener,
        &pki.spotify_leaf,
        "200 OK",
        r#"{"accesspoint":["ap-gew1.spotify.com:4070"]}"#,
        Duration::ZERO,
    );

    let spec = SniSpec::parse_text(
        "127.0.0.40, 127.0.0.41, 127.0.0.42",
        &["apresolve.spotify.com".into()],
    )
    .unwrap();
    let opts = ProbeOptions::for_local_tls_test(Duration::from_secs(3), port, &pki.ca_der).unwrap();
    let selection = probe_and_select_with_options(&spec, &opts)
        .await
        .expect("probe must select valid apresolve JSON candidate");

    assert_eq!(
        selection.route.resolve_host("apresolve.spotify.com", port),
        Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 42)), port))
    );
    let guard = obs_good.lock().unwrap();
    assert!(
        guard
            .raw_heads
            .iter()
            .any(|h| h.starts_with("GET /?type=accesspoint ")),
        "expected GET /?type=accesspoint, got {:?}",
        guard.raw_heads
    );

    h1.abort();
    h2.abort();
    h3.abort();
}

// ---------------------------------------------------------------------------
// 2. Latency selection between two healthy verified-TLS candidates
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sni_probe_prefers_faster_verified_candidate() {
    let pki = generate_test_pki();
    let (port, mut listeners) = bind_loopback_set(&[
        Ipv4Addr::new(127, 0, 0, 10),
        Ipv4Addr::new(127, 0, 0, 11),
    ])
    .await;
    let fast_listener = listeners.pop().unwrap();
    let slow_listener = listeners.pop().unwrap();

    let (_, h_slow) = spawn_tls_http_server(
        slow_listener,
        &pki.spotify_leaf,
        "200 OK",
        "slow",
        Duration::from_millis(160),
    );
    let (_, h_fast) = spawn_tls_http_server(
        fast_listener,
        &pki.spotify_leaf,
        "200 OK",
        "fast",
        Duration::ZERO,
    );

    let spec = SniSpec::parse_text("127.0.0.10, 127.0.0.11", &[]).unwrap();
    let opts = ProbeOptions::for_local_tls_test(Duration::from_secs(3), port, &pki.ca_der).unwrap();
    let selection = probe_and_select_with_options(&spec, &opts).await.unwrap();

    assert_eq!(
        selection.route.resolve_host("api.spotify.com", port),
        Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 11)), port)),
        "expected faster candidate 127.0.0.11 to win over delayed 127.0.0.10"
    );

    h_slow.abort();
    h_fast.abort();
}

// ---------------------------------------------------------------------------
// 3. Fail-closed on untrusted cert, hostname mismatch, and HTTP 451/503
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sni_probe_fails_closed_when_tls_verification_or_status_fails() {
    let pki = generate_test_pki();
    let (port, mut listeners) = bind_loopback_set(&[
        Ipv4Addr::new(127, 0, 0, 20),
        Ipv4Addr::new(127, 0, 0, 21),
        Ipv4Addr::new(127, 0, 0, 22),
    ])
    .await;
    let geo451_listener = listeners.pop().unwrap();
    let untrusted_listener = listeners.pop().unwrap();
    let wrong_host_listener = listeners.pop().unwrap();

    let (_, h1) = spawn_tls_http_server(
        wrong_host_listener,
        &pki.wrong_host_leaf,
        "200 OK",
        "wrong",
        Duration::ZERO,
    );
    let (_, h2) = spawn_tls_http_server(
        untrusted_listener,
        &pki.untrusted_spotify_leaf,
        "200 OK",
        "self-signed",
        Duration::ZERO,
    );
    let (_, h3) = spawn_tls_http_server(
        geo451_listener,
        &pki.spotify_leaf,
        "451 Unavailable For Legal Reasons",
        "blocked",
        Duration::ZERO,
    );

    let spec = SniSpec::parse_text("127.0.0.20, 127.0.0.21, 127.0.0.22", &[]).unwrap();
    let opts = ProbeOptions::for_local_tls_test(Duration::from_secs(3), port, &pki.ca_der).unwrap();

    let err = probe_and_select_with_options(&spec, &opts)
        .await
        .expect_err("probe must fail closed when no candidate passes standard TLS + status");
    assert!(
        err.reason.contains("failed closed"),
        "expected fail-closed diagnostic, got: {}",
        err.reason
    );

    // Also verify standard system trust store rejects the test-CA leaf (proving TLS verification is active).
    let sys_opts = ProbeOptions::for_local_port_with_system_roots_test(Duration::from_secs(3), port);
    let sys_spec = SniSpec::parse_text("127.0.0.21", &[]).unwrap();
    assert!(
        probe_and_select_with_options(&sys_spec, &sys_opts)
            .await
            .is_err(),
        "standard system trust store must reject untrusted self-signed Spotify certificate"
    );

    h1.abort();
    h2.abort();
    h3.abort();
}

// ---------------------------------------------------------------------------
// 4. Temporary override of saved WARP proxy + direct passthrough for non-Spotify
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sni_route_overrides_saved_warp_without_mutating_settings_and_keeps_other_hosts_direct() {
    let pki = generate_test_pki();

    // Trap listener standing in for a saved WARP SOCKS5 proxy; must NOT be contacted!
    let warp_trap = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let warp_addr = warp_trap.local_addr().unwrap();
    let warp_touched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let warp_touched_bg = Arc::clone(&warp_touched);
    let h_warp = tokio::spawn(async move {
        if warp_trap.accept().await.is_ok() {
            warp_touched_bg.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });

    // Direct non-Spotify HTTP server (must be reached directly, bypassing both SNI and WARP)
    let direct_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_addr = direct_origin.local_addr().unwrap();
    let h_direct = tokio::spawn(async move {
        let (mut stream, _) = direct_origin.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\ndirect-ok!")
            .await
            .unwrap();
    });

    // Pinned SNI TLS server for api.spotify.com
    let sni_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sni_addr = sni_listener.local_addr().unwrap();
    let (obs_sni, h_sni) = spawn_tls_http_server(
        sni_listener,
        &pki.spotify_leaf,
        "200 OK",
        r#"{"id":"sni-user"}"#,
        Duration::ZERO,
    );

    let saved_settings = Settings {
        proxy_mode: ProxyMode::Socks,
        proxy_host: warp_addr.ip().to_string(),
        proxy_port: warp_addr.port().to_string(),
        ..Default::default()
    };
    let saved_warp: ProxyConfig = saved_settings.proxy_config().unwrap();
    let sni_route = SniRoute::from_host_addrs_for_test([(
        "api.spotify.com".into(),
        sni_addr,
    )])
    .unwrap();

    // 1. Standard build_client_with_sni temporarily overrides saved WARP for non-Spotify direct call
    let client = build_client_with_sni(&saved_warp, Some(&sni_route)).unwrap();
    let direct_body = client
        .get(format!("http://{direct_addr}/ping"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(direct_body, "direct-ok!");

    // 2. Same SniRoute applied to a client trusting the test CA reaches api.spotify.com via pinned IP
    let test_ca = reqwest::Certificate::from_der(&pki.ca_der).unwrap();
    let tls_client = sni_route
        .apply_to_reqwest(
            reqwest::Client::builder()
                .tls_certs_only([test_ca])
                .timeout(Duration::from_secs(3)),
        )
        .build()
        .unwrap();
    let api_body = tls_client
        .get(format!("https://api.spotify.com:{}/v1/me", sni_addr.port()))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(api_body, r#"{"id":"sni-user"}"#);
    assert_eq!(obs_sni.lock().unwrap().snis, vec!["api.spotify.com"]);

    // Saved WARP proxy was never contacted and Settings stayed intact.
    assert!(
        !warp_touched.load(std::sync::atomic::Ordering::SeqCst),
        "saved WARP proxy must not be contacted while SNI override is active"
    );
    assert_eq!(saved_settings.proxy_mode, ProxyMode::Socks);
    assert_eq!(saved_settings.proxy_port, warp_addr.port().to_string());

    // Engine target resolution switches cleanly between SNI bridge and restored WARP SOCKS5.
    let sni_engine = EngineProxyTarget::resolve_with_sni(&saved_warp, Some(&sni_route));
    assert!(format!("{sni_engine:?}").contains("SniDirect"));
    let restored_engine = EngineProxyTarget::resolve_with_sni(&saved_warp, None);
    assert!(format!("{restored_engine:?}").contains("Socks5"));

    h_warp.abort();
    h_direct.abort();
    h_sni.abort();
}

// ---------------------------------------------------------------------------
// 5. ProxyBridge SNI direct tunneling for librespot + SSRF protection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn proxy_bridge_sni_direct_tunnels_mapped_spotify_host_and_blocks_non_spotify() {
    let pinned_target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pinned_addr = pinned_target.local_addr().unwrap();
    let h_target = tokio::spawn(async move {
        let (mut stream, _) = pinned_target.accept().await.unwrap();
        let mut buf = [0u8; 32];
        let n = stream.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"raw-tls-client-hello");
        stream.write_all(b"raw-tls-server-hello").await.unwrap();
    });

    let route = SniRoute::from_host_addrs_for_test([(
        "spclient.wg.spotify.com".into(),
        pinned_addr,
    )])
    .unwrap();
    let bridge = ProxyBridge::start(UpstreamProxy::sni_direct(Arc::new(route)))
        .await
        .unwrap();

    // 1. Allowed mapped Spotify host connects to pinned address without TLS termination
    let mut client = TcpStream::connect(bridge.local_addr()).await.unwrap();
    client
        .write_all(
            b"CONNECT spclient.wg.spotify.com:443 HTTP/1.1\r\nHost: spclient.wg.spotify.com:443\r\n\r\n",
        )
        .await
        .unwrap();
    let mut head = [0u8; 64];
    let n = client.read(&mut head).await.unwrap();
    assert!(
        String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 200 Connection Established"),
        "expected 200 Connection Established, got {:?}",
        String::from_utf8_lossy(&head[..n])
    );
    client.write_all(b"raw-tls-client-hello").await.unwrap();
    let mut reply = [0u8; 32];
    let m = client.read(&mut reply).await.unwrap();
    assert_eq!(&reply[..m], b"raw-tls-server-hello");

    // 2. Non-Spotify host and IP literal are still refused with 403 Forbidden
    for forbidden in ["example.com:443", "127.0.0.1:443", "api.github.com:443"] {
        let mut c = TcpStream::connect(bridge.local_addr()).await.unwrap();
        let req = format!("CONNECT {forbidden} HTTP/1.1\r\nHost: {forbidden}\r\n\r\n");
        c.write_all(req.as_bytes()).await.unwrap();
        let mut resp = [0u8; 128];
        let k = c.read(&mut resp).await.unwrap();
        assert!(
            String::from_utf8_lossy(&resp[..k]).starts_with("HTTP/1.1 403 Forbidden"),
            "expected 403 for {forbidden}, got {:?}",
            String::from_utf8_lossy(&resp[..k])
        );
    }

    bridge.shutdown();
    h_target.await.unwrap();
}

// ---------------------------------------------------------------------------
// 6. CLI --sni-check argument validation (non-GUI, fail-closed)
// ---------------------------------------------------------------------------

#[test]
fn cli_sni_check_rejects_missing_or_disallowed_inputs_without_launching_gui() {
    let bin = env!("CARGO_BIN_EXE_spotifast");

    // An explicit missing list must fail even if a packaged list is present.
    let missing = std::env::temp_dir().join(format!("spotifast-missing-sni-{}.txt", std::process::id()));
    assert!(!missing.exists());
    let out = Command::new(bin)
        .args(["--sni-check", "--sni-list"])
        .arg(missing)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unable to read SNI list"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Non-Spotify domain rejected
    let out = Command::new(bin)
        .args(["--sni-ip", "example.com=203.0.113.10", "--sni-check"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unsupported SNI host"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Unspecified / link-local IPs rejected
    let out = Command::new(bin)
        .args(["--sni-ip", "169.254.169.254", "--sni-check"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
