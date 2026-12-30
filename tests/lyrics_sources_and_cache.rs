//! Offline regression tests for `fix_sources`:
//! - Strict LRCLIB `Retry-After` handling across `/get` and `/search` (including base-title search & cooldown)
//! - Streaming chunked response body size cap (512 KiB) for LRCLIB and NetEase
//! - Safe redirects: blocking redirects to local/private/link-local/HTTP/Spotify targets
//! - Non-blocking `CustomLrclib` URL & DNS validation
//! - Settings-aware cache invalidation (`provider_order`, `prefer_authentic_word_sync`,
//!   `duration_tolerance_secs`, `custom_lrclib_url`) with zero secret leakage
//! - Soloist-only invariant preserved end-to-end

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spotifast::lyrics::Query;
use spotifast::lyrics_engine::providers::{
    AttemptStatus, LyricsLookupInput, LyricsProviderConfig, LyricsProviderKind,
    build_lyrics_http_client, fetch_lrclib_rich, fetch_netease_rich, lyrics_cache_key,
    resolve_lyrics_unified, resolve_lyrics_unified_streaming_with_endpoints,
    resolve_lyrics_unified_with_endpoints, validate_custom_lrclib_url,
    validate_custom_lrclib_url_async,
};
use spotifast::lyrics_engine::{
    AUTOMATIC_CACHE_DIR_NAME, BoundedLyricsCache, CacheLookup, LyricsFormatHint, LyricsSource,
    TimingPrecision, TrackLyricsOverride, UserLyricsStore, parse_auto,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "spotifast-fix-sources-{}-{}-{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn read_request_path(sock: &mut tokio::net::TcpStream) -> String {
    let mut buf = vec![0u8; 4096];
    let n = sock.read(&mut buf).await.unwrap_or(0);
    let req = String::from_utf8_lossy(&buf[..n]);
    req.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("")
        .to_string()
}

#[tokio::test]
async fn lrclib_retry_after_stops_step2_and_search_and_honors_cooldown() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let paths_srv = paths.clone();

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            paths_srv.lock().unwrap().push(path);
            let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let api_base = format!("http://{addr}/api");
    let query = Query {
        artist: "Nova Pulse, Guest".into(),
        title: "Midnight Signal (Pixel Wave Remix)".into(),
        album: "Night Signals".into(),
        duration_ms: 205_000,
    };

    let t0 = Instant::now();
    let err = fetch_lrclib_rich(&http, &api_base, &query, 5, LyricsSource::Lrclib)
        .await
        .unwrap_err();
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert!(err.contains("Retry-After") || err.contains("rate-limited"), "got {err}");

    {
        let seen = paths.lock().unwrap();
        assert_eq!(
            seen.len(),
            1,
            "429 Retry-After: 60 on step-1 /get must not trigger step-2 /get or /search: {seen:?}"
        );
        assert!(seen[0].starts_with("/api/get?"));
    }

    // Immediate follow-up lookup to the same endpoint must honor cooldown without hitting network
    let err2 = fetch_lrclib_rich(&http, &api_base, &query, 5, LyricsSource::Lrclib)
        .await
        .unwrap_err();
    assert!(err2.contains("cooldown") || err2.contains("Retry-After"), "got {err2}");
    assert_eq!(
        paths.lock().unwrap().len(),
        1,
        "cooldown must suppress subsequent requests during Retry-After window"
    );

    srv.abort();
}

#[tokio::test]
async fn lrclib_retry_after_on_search_and_base_title_search_is_honored_and_never_negative_cached() {
    // Case A: /get returns 404, first /search returns 429 Retry-After: 60 -> must NOT issue base-title /search
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let paths_srv = paths.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let path = read_request_path(&mut sock).await;
                paths_srv.lock().unwrap().push(path.clone());
                let resp = if path.starts_with("/api/search?") {
                    "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let http = build_lyrics_http_client().unwrap();
        let api_base = format!("http://{addr}/api");
        let query = Query {
            artist: "Nova Pulse".into(),
            title: "Midnight Signal — Pixel Wave Remix".into(),
            album: String::new(),
            duration_ms: 205_000,
        };

        let started = Instant::now();
        let res = fetch_lrclib_rich(&http, &api_base, &query, 5, LyricsSource::Lrclib).await;
        assert!(res.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));

        let seen = paths.lock().unwrap();
        let search_hits: Vec<_> = seen.iter().filter(|p| p.starts_with("/api/search?")).collect();
        assert_eq!(
            search_hits.len(),
            1,
            "first /search 429 Retry-After: 60 must not retry early or issue base-title /search: {seen:?}"
        );
        srv.abort();
    }

    // Case B: /get 404, first /search returns 200 [], second (base-title) /search returns 429 Retry-After: 60
    // Must return Err (NOT swallowed as Ok(None)) and MUST NOT write a negative cache entry!
    {
        let dir = TempDir::new("search-base-title-429");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let search_count = Arc::new(AtomicUsize::new(0));
        let sc_srv = search_count.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let path = read_request_path(&mut sock).await;
                let resp = if path.starts_with("/api/search?") {
                    let idx = sc_srv.fetch_add(1, Ordering::SeqCst);
                    if idx == 0 {
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]"
                    } else {
                        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: Wed, 21 Oct 2026 07:28:00 GMT\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let http = build_lyrics_http_client().unwrap();
        let mut cfg = LyricsProviderConfig::default();
        cfg.set_enabled(LyricsProviderKind::LocalFiles, false);
        cfg.set_enabled(LyricsProviderKind::SpotifySession, false);
        cfg.set_enabled(LyricsProviderKind::Netease, false);

        let query = Query {
            artist: "Nova Pulse".into(),
            title: "Midnight Signal — Pixel Wave Remix".into(),
            album: String::new(),
            duration_ms: 205_000,
        };
        let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);
        let out = resolve_lyrics_unified(
            LyricsLookupInput {
                uri: "spotify:track:search_429_no_neg_cache".into(),
                query: query.clone(),
                local_file: None,
                config: cfg.clone(),
                bypass_cache: false,
            },
            Some(&http),
            dir.0.join("overrides"),
            cache_dir.clone(),
            Some(format!("http://{addr}/api")),
            false,
            |_| async { Err("no-session".into()) },
        )
        .await;

        assert!(out.lyrics.is_none());
        assert!(
            out.fatal_error.is_some(),
            "base-title /search 429 must propagate as transient error, not clean miss"
        );
        assert_eq!(
            search_count.load(Ordering::SeqCst),
            2,
            "second /search must honor HTTP-date Retry-After without retrying early"
        );
        let key = lyrics_cache_key("spotify:track:search_429_no_neg_cache", &query, None, &cfg);
        let mut cache = BoundedLyricsCache::new(cache_dir);
        assert!(
            matches!(cache.lookup(&key), CacheLookup::Miss),
            "rate-limited base-title /search must never write a negative cache entry"
        );

        srv.abort();
    }
}

#[tokio::test]
async fn chunked_response_body_exceeding_512kib_is_aborted_for_lrclib_and_netease() {
    // Server streams 64 KiB chunks via Transfer-Encoding: chunked with NO Content-Length
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let chunks_sent = Arc::new(AtomicUsize::new(0));
    let chunks_srv = chunks_sent.clone();

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            if sock.write_all(header.as_bytes()).await.is_err() {
                continue;
            }
            // Stream up to 64 chunks * 64 KiB = 4 MiB; client MUST abort once > 512 KiB.
            let chunk_data = vec![b' '; 64 * 1024];
            let chunk_head = format!("{:x}\r\n", chunk_data.len());
            for _ in 0..64 {
                if sock.write_all(chunk_head.as_bytes()).await.is_err()
                    || sock.write_all(&chunk_data).await.is_err()
                    || sock.write_all(b"\r\n").await.is_err()
                {
                    break;
                }
                chunks_srv.fetch_add(1, Ordering::SeqCst);
            }
            let _ = sock.write_all(b"0\r\n\r\n").await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let query = Query {
        artist: "Echo Band".into(),
        title: "Chunked Stream".into(),
        album: String::new(),
        duration_ms: 180_000,
    };

    let lrc_err = fetch_lrclib_rich(
        &http,
        &format!("http://{addr}/api"),
        &query,
        5,
        LyricsSource::Lrclib,
    )
    .await
    .unwrap_err();
    assert!(
        lrc_err.contains("512 KiB"),
        "expected 512 KiB chunked cap error for LRCLIB, got: {lrc_err}"
    );

    let ne_err = fetch_netease_rich(&http, &format!("http://{addr}"), &query, 5)
        .await
        .unwrap_err();
    assert!(
        ne_err.contains("512 KiB"),
        "expected 512 KiB chunked cap error for NetEase, got: {ne_err}"
    );

    srv.abort();
}

#[tokio::test]
async fn redirects_to_local_and_private_addresses_are_blocked_and_target_never_contacted() {
    // Target "internal" local service that MUST NEVER receive any request
    let secret_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let secret_addr = secret_listener.local_addr().unwrap();
    let secret_hits = Arc::new(AtomicUsize::new(0));
    let secret_hits_srv = secret_hits.clone();
    let secret_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = secret_listener.accept().await {
            secret_hits_srv.fetch_add(1, Ordering::SeqCst);
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        }
    });

    // Malicious mock server returning 302 redirects to various forbidden targets
    let redirect_target: Arc<Mutex<String>> =
        Arc::new(Mutex::new(format!("http://{secret_addr}/internal")));
    let redir_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redir_addr = redir_listener.local_addr().unwrap();
    let target_srv = redirect_target.clone();
    let redir_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = redir_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            let loc = target_srv.lock().unwrap().clone();
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let query = Query {
        artist: "Echo Band".into(),
        title: "Redirect Test".into(),
        album: String::new(),
        duration_ms: 180_000,
    };

    // 1. Direct client usage must not auto-follow redirect to local target
    let raw_resp = http
        .get(format!("http://{redir_addr}/api/get"))
        .send()
        .await
        .unwrap();
    assert_eq!(raw_resp.status(), reqwest::StatusCode::FOUND);
    assert_eq!(secret_hits.load(Ordering::SeqCst), 0);

    // 2. LRCLIB & NetEase must block every unsafe redirect target
    for bad_location in [
        format!("http://{secret_addr}/internal"),
        format!("http://localhost:{}/internal", secret_addr.port()),
        "https://127.0.0.1/secret".to_string(),
        "https://[::1]/secret".to_string(),
        "https://169.254.169.254/latest/meta-data/".to_string(),
        "https://10.0.0.5/internal".to_string(),
        "https://192.168.1.1/admin".to_string(),
        "https://printer.local/api".to_string(),
        "https://api.spotify.com/v1/me".to_string(),
        "http://lrclib.net/api/get".to_string(),
    ] {
        *redirect_target.lock().unwrap() = bad_location.clone();
        let err = fetch_lrclib_rich(
            &http,
            &format!("http://{redir_addr}/api"),
            &query,
            5,
            LyricsSource::Lrclib,
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("blocked unsafe redirect"),
            "LRCLIB must block redirect to {bad_location}, got: {err}"
        );
        // Must not leak the redirect target URL/path in error message
        assert!(!err.contains("/internal"), "error leaked redirect path: {err}");
        assert!(!err.contains("/secret"), "error leaked redirect path: {err}");
    }

    *redirect_target.lock().unwrap() = format!("http://{secret_addr}/internal");
    let ne_err = fetch_netease_rich(&http, &format!("http://{redir_addr}"), &query, 5)
        .await
        .unwrap_err();
    assert!(
        ne_err.contains("blocked unsafe redirect"),
        "NetEase must block local redirect, got: {ne_err}"
    );

    assert_eq!(
        secret_hits.load(Ordering::SeqCst),
        0,
        "local redirect target must never be contacted"
    );

    redir_srv.abort();
    secret_srv.abort();
}

#[tokio::test]
async fn custom_lrclib_async_validation_blocks_ssrf_without_blocking_and_never_leaks_secrets() {
    assert!(validate_custom_lrclib_url("https://localhost/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://localhost./api", false).is_err());
    assert!(validate_custom_lrclib_url("https://sub.localhost/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://[::ffff:127.0.0.1]/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://[64:ff9b::127.0.0.1]/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://100.64.0.1/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://fc00::1/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://fe80::1/api", false).is_err());

    assert!(validate_custom_lrclib_url_async("https://127.0.0.1/api", false).await.is_err());
    assert!(validate_custom_lrclib_url_async("https://localhost/api", false).await.is_err());

    // Path secret on a CustomLrclib endpoint that fails (connection refused) must NEVER appear
    // in report, fatal_error, cache key, or any cache file on disk.
    let dir = TempDir::new("custom-url-no-secret-leak");
    let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = unused.local_addr().unwrap().port();
    drop(unused);

    let secret = "PRIVATE_PATH_SECRET_TOKEN_777";
    let custom_url = format!("http://127.0.0.1:{dead_port}/{secret}/api");
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::CustomLrclib];
    cfg.enabled_providers = vec![LyricsProviderKind::CustomLrclib];
    cfg.custom_lrclib_url = Some(custom_url);

    let query = Query {
        artist: "Echo Band".into(),
        title: "Secret Guard".into(),
        album: String::new(),
        duration_ms: 180_000,
    };
    let key = lyrics_cache_key("spotify:track:secret_guard", &query, None, &cfg);
    assert!(!key.contains(secret), "cache key leaked secret: {key}");

    let http = build_lyrics_http_client().unwrap();
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);
    let out = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:secret_guard".into(),
            query,
            local_file: None,
            config: cfg,
            bypass_cache: false,
        },
        Some(&http),
        dir.0.join("overrides"),
        cache_dir.clone(),
        None,
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;

    let report_json = serde_json::to_string(&out.report).unwrap();
    assert!(!report_json.contains(secret), "report leaked secret: {report_json}");
    if let Some(err) = &out.fatal_error {
        assert!(!err.contains(secret), "fatal_error leaked secret: {err}");
    }
    assert!(out.report.attempts.iter().any(|a| {
        a.provider == LyricsProviderKind::CustomLrclib && matches!(a.status, AttemptStatus::Error(_))
    }));
}

#[tokio::test]
async fn cache_invalidates_on_priority_word_sync_tolerance_and_custom_url_changes_without_leaks() {
    let dir = TempDir::new("settings-cache-invalidation");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);

    // 1. Mock LRCLIB server returning line-synced lyrics (exact 200s for A/B/C, 203s for D tolerance check)
    let lrc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc_addr = lrc_listener.local_addr().unwrap();
    let lrc_hits = Arc::new(AtomicUsize::new(0));
    let lrc_duration_secs = Arc::new(AtomicU64::new(200));
    let lrc_hits_srv = lrc_hits.clone();
    let lrc_dur_srv = lrc_duration_secs.clone();
    let lrc_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            lrc_hits_srv.fetch_add(1, Ordering::SeqCst);
            let dur = lrc_dur_srv.load(Ordering::SeqCst) as f64;
            let body = serde_json::json!({
                "trackName": "Starlight",
                "artistName": "Echoes",
                "albumName": "Horizon",
                "duration": dur,
                "instrumental": false,
                "syncedLyrics": "[00:05.00]LRCLIB line one\n[00:10.00]LRCLIB line two"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // 2. Mock NetEase server returning authentic YRC word-synced lyrics with duration 200s
    let ne_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne_addr = ne_listener.local_addr().unwrap();
    let ne_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne_listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let body = if path.starts_with("/api/search/get/web?") {
                serde_json::json!({
                    "code": 200,
                    "result": {
                        "songs": [{
                            "id": 5001,
                            "name": "Starlight",
                            "artists": [{ "name": "Echoes" }],
                            "album": { "name": "Horizon" },
                            "duration": 200000,
                            "alias": []
                        }]
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "code": 200,
                    "pureMusic": false,
                    "yrc": {
                        "lyric": "[5000,3000](5000,1500,0)NetEase (6500,1500,0)word\n"
                    }
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // 3. Two distinct CustomLrclib servers returning different lyrics
    async fn spawn_custom_server(line: &'static str) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let _ = read_request_path(&mut sock).await;
                let body = serde_json::json!({
                    "trackName": "Starlight",
                    "artistName": "Echoes",
                    "albumName": "Horizon",
                    "duration": 200.0,
                    "instrumental": false,
                    "syncedLyrics": format!("[00:05.00]{line}")
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        (addr, handle)
    }

    let (custom_a_addr, custom_a_srv) = spawn_custom_server("Custom Server A lyric").await;
    let (custom_b_addr, custom_b_srv) = spawn_custom_server("Custom Server B lyric").await;

    let http = build_lyrics_http_client().unwrap();
    let query = Query {
        artist: "Echoes".into(),
        title: "Starlight".into(),
        album: "Horizon".into(),
        duration_ms: 200_000,
    };

    // A. `prefer_authentic_word_sync = false` with order [Lrclib, Netease] -> caches LRCLIB line-synced
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.enabled_providers = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.prefer_authentic_word_sync = false;
    cfg.duration_tolerance_secs = 5;

    let out_line = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_settings_1".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert_eq!(out_line.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert_eq!(out_line.lyrics.as_ref().unwrap().precision, TimingPrecision::Line);
    assert!(!out_line.report.from_cache);

    // Repeating same settings hits cache cleanly
    let hits_before = lrc_hits.load(Ordering::SeqCst);
    let out_cached = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_settings_1".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert!(out_cached.report.from_cache);
    assert_eq!(lrc_hits.load(Ordering::SeqCst), hits_before);

    // B. Flipping `prefer_authentic_word_sync = true` MUST invalidate cache and upgrade to NetEase YRC
    cfg.prefer_authentic_word_sync = true;
    let out_word = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_settings_1".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert!(!out_word.report.from_cache);
    assert_eq!(out_word.report.selected_provider, Some(LyricsProviderKind::Netease));
    assert_eq!(out_word.lyrics.as_ref().unwrap().precision, TimingPrecision::Word);

    // C. Changing `provider_order` from [Lrclib, Netease] to [Netease, Lrclib] with prefer_authentic_word_sync=false
    //    MUST invalidate cache and pick NetEase first!
    cfg.prefer_authentic_word_sync = false;
    cfg.provider_order = vec![LyricsProviderKind::Netease, LyricsProviderKind::Lrclib];
    let out_reordered = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_settings_1".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert!(!out_reordered.report.from_cache);
    assert_eq!(out_reordered.report.selected_provider, Some(LyricsProviderKind::Netease));

    // D. Changing `duration_tolerance_secs` from 1s (rejects 3s-delta LRCLIB -> negative cache)
    //    to 5s (accepts 3s-delta LRCLIB) MUST invalidate cache!
    lrc_duration_secs.store(203, Ordering::SeqCst);
    let mut tol_cfg = LyricsProviderConfig::default();
    tol_cfg.provider_order = vec![LyricsProviderKind::Lrclib];
    tol_cfg.enabled_providers = vec![LyricsProviderKind::Lrclib];
    tol_cfg.duration_tolerance_secs = 1;

    let out_strict = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_tol_1".into(),
            query: query.clone(),
            local_file: None,
            config: tol_cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(String::new()),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert!(out_strict.lyrics.is_none(), "3s delta must be rejected at 1s tolerance");

    tol_cfg.duration_tolerance_secs = 5;
    let out_relaxed = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_tol_1".into(),
            query: query.clone(),
            local_file: None,
            config: tol_cfg,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(String::new()),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert!(!out_relaxed.report.from_cache);
    assert!(out_relaxed.lyrics.is_some(), "3s delta must match at 5s tolerance");

    // E. Changing `custom_lrclib_url` (with path secrets) MUST invalidate cache AND never leak secrets
    let secret_a = "SECRET_PATH_ALPHA_111";
    let secret_b = "SECRET_PATH_BETA_222";
    let mut custom_cfg = LyricsProviderConfig::default();
    custom_cfg.provider_order = vec![LyricsProviderKind::CustomLrclib];
    custom_cfg.enabled_providers = vec![LyricsProviderKind::CustomLrclib];
    custom_cfg.custom_lrclib_url = Some(format!("http://{custom_a_addr}/{secret_a}/api"));

    let key_a = lyrics_cache_key("spotify:track:cache_custom_1", &query, None, &custom_cfg);
    assert!(!key_a.contains(secret_a));

    let out_a = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_custom_1".into(),
            query: query.clone(),
            local_file: None,
            config: custom_cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(String::new()),
        Some(String::new()),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert_eq!(out_a.lyrics.as_ref().unwrap().lines[0].text, "Custom Server A lyric");

    custom_cfg.custom_lrclib_url = Some(format!("http://{custom_b_addr}/{secret_b}/api"));
    let key_b = lyrics_cache_key("spotify:track:cache_custom_1", &query, None, &custom_cfg);
    assert_ne!(key_a, key_b);
    assert!(!key_b.contains(secret_b));

    let out_b = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_custom_1".into(),
            query: query.clone(),
            local_file: None,
            config: custom_cfg,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(String::new()),
        Some(String::new()),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert!(!out_b.report.from_cache);
    assert_eq!(out_b.lyrics.as_ref().unwrap().lines[0].text, "Custom Server B lyric");

    // Verify no secret appears in ANY disk cache filename or file contents
    for entry in std::fs::read_dir(&cache_dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        assert!(!name.contains(secret_a) && !name.contains(secret_b));
        let body = std::fs::read_to_string(entry.path()).unwrap_or_default();
        assert!(!body.contains(secret_a) && !body.contains(secret_b));
    }

    // F. Non-first UserEdits is NOT masked by a cached lower-priority provider
    let store = UserLyricsStore::new(overrides_dir.clone());
    let edited = parse_auto(
        "[00:05.00]My personal user edit\n",
        LyricsFormatHint::Lrc,
        LyricsSource::UserImport,
    )
    .unwrap();
    store
        .save(
            "spotify:track:cache_user_order_1",
            &TrackLyricsOverride {
                offset_ms: 0,
                imported: Some(edited),
                ..Default::default()
            },
        )
        .unwrap();

    // First populate cache when UserEdits is disabled and NetEase wins
    let mut ue_cfg = LyricsProviderConfig::default();
    ue_cfg.provider_order = vec![
        LyricsProviderKind::LocalFiles,
        LyricsProviderKind::UserEdits,
        LyricsProviderKind::Netease,
    ];
    ue_cfg.enabled_providers = vec![LyricsProviderKind::Netease];
    ue_cfg.prefer_authentic_word_sync = false;
    let first = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_user_order_1".into(),
            query: query.clone(),
            local_file: None,
            config: ue_cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(String::new()),
        Some(format!("http://{ne_addr}")),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert_eq!(first.report.selected_provider, Some(LyricsProviderKind::Netease));

    // Now enable UserEdits (ranked above Netease even though LocalFiles is first & disabled)
    ue_cfg.set_enabled(LyricsProviderKind::UserEdits, true);
    let second = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:cache_user_order_1".into(),
            query,
            local_file: None,
            config: ue_cfg,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(String::new()),
        Some(format!("http://{ne_addr}")),
        true,
        |_| async { Err("no-session".into()) },
    )
    .await;
    assert_eq!(second.report.selected_provider, Some(LyricsProviderKind::UserEdits));
    assert_eq!(second.lyrics.as_ref().unwrap().lines[0].text, "My personal user edit");

    lrc_srv.abort();
    ne_srv.abort();
    custom_a_srv.abort();
    custom_b_srv.abort();
}

#[tokio::test]
async fn fast_first_result_streams_before_slow_netease_and_upgrades_in_background() {
    let dir = TempDir::new("fast-first-upgrade");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);

    // Fast LRCLIB mock (~10ms) returning Line-synced lyrics
    let lrc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc_addr = lrc_listener.local_addr().unwrap();
    let lrc_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            let body = serde_json::json!({
                "trackName": "Harbor Drift",
                "artistName": "Nova Pulse",
                "albumName": "Night Tide",
                "duration": 200.0,
                "instrumental": false,
                "syncedLyrics": "[00:05.00]Fast LRCLIB line one\n[00:10.00]Fast LRCLIB line two"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // Slow NetEase mock (350ms delay) returning Word-synced YRC lyrics
    let ne_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne_addr = ne_listener.local_addr().unwrap();
    let ne_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne_listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let body = if path.starts_with("/api/search/get/web?") {
                tokio::time::sleep(Duration::from_millis(350)).await;
                serde_json::json!({
                    "code": 200,
                    "result": {
                        "songs": [{
                            "id": 9101,
                            "name": "Harbor Drift",
                            "artists": [{ "name": "Nova Pulse" }],
                            "album": { "name": "Night Tide" },
                            "duration": 200000,
                            "alias": []
                        }]
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "code": 200,
                    "pureMusic": false,
                    "yrc": {
                        "lyric": "[5000,3000](5000,1400,0)NetEase (6400,1600,0)karaoke\n"
                    }
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.enabled_providers = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.prefer_authentic_word_sync = true;

    let query = Query {
        artist: "Nova Pulse".into(),
        title: "Harbor Drift".into(),
        album: "Night Tide".into(),
        duration_ms: 200_000,
    };

    let started = Instant::now();
    let mut progress_events: Vec<(Duration, LyricsProviderKind, TimingPrecision, bool)> = Vec::new();
    let final_out = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:fast_first_1".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir,
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |partial| {
            progress_events.push((
                started.elapsed(),
                partial.report.selected_provider.unwrap(),
                partial.lyrics.as_ref().unwrap().precision,
                partial.report.searching_for_better,
            ));
        },
    )
    .await;
    let total_elapsed = started.elapsed();

    assert!(
        !progress_events.is_empty(),
        "expected provisional LRCLIB callback before slow NetEase completed"
    );
    let (first_at, first_prov, first_prec, first_pending) = progress_events[0];
    assert_eq!(first_prov, LyricsProviderKind::Lrclib);
    assert_eq!(first_prec, TimingPrecision::Line);
    assert!(first_pending, "provisional report must indicate searching_for_better");
    assert!(
        first_at + Duration::from_millis(120) < total_elapsed,
        "first result ({first_at:?}) must arrive well before slow background provider finishes ({total_elapsed:?})"
    );

    assert_eq!(final_out.report.selected_provider, Some(LyricsProviderKind::Netease));
    assert_eq!(final_out.lyrics.as_ref().unwrap().precision, TimingPrecision::Word);
    assert!(!final_out.report.searching_for_better);
    assert_eq!(final_out.alternatives.len(), 2);

    // Verify v5 cache persisted the upgraded NetEase Word result
    let key = lyrics_cache_key("spotify:track:fast_first_1", &query, None, &cfg);
    let mut cache = BoundedLyricsCache::new(cache_dir);
    match cache.lookup(&key) {
        CacheLookup::Hit(cached) => {
            assert_eq!(cached.source, LyricsSource::Netease);
            assert_eq!(cached.precision, TimingPrecision::Word);
        }
        other => panic!("expected NetEase Word cached in v5, got {other:?}"),
    }

    lrc_srv.abort();
    ne_srv.abort();
}

#[tokio::test]
async fn fast_netease_arrives_immediately_when_lrclib_is_delayed_and_errors_and_vice_versa() {
    let dir = TempDir::new("delayed-error-isolation");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);

    // Case 1: LRCLIB delayed 350ms + 503 error; NetEase fast (~10ms) with Word YRC
    let lrc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc_addr = lrc_listener.local_addr().unwrap();
    let lrc_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            tokio::time::sleep(Duration::from_millis(350)).await;
            let resp = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let ne_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne_addr = ne_listener.local_addr().unwrap();
    let ne_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne_listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let body = if path.starts_with("/api/search/get/web?") {
                serde_json::json!({
                    "code": 200,
                    "result": {
                        "songs": [{
                            "id": 9201,
                            "name": "Signal Glow",
                            "artists": [{ "name": "Nova Pulse" }],
                            "duration": 195000
                        }]
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "code": 200,
                    "yrc": {
                        "lyric": "[4000,2500](4000,1200,0)Fast (5200,1300,0)NetEase\n"
                    }
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.enabled_providers = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.prefer_authentic_word_sync = true;

    let query = Query {
        artist: "Nova Pulse".into(),
        title: "Signal Glow".into(),
        album: String::new(),
        duration_ms: 195_000,
    };

    let started = Instant::now();
    let mut first_provisional: Option<(Duration, LyricsProviderKind)> = None;
    let out1 = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:slow_lrc_fast_ne".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: true,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |partial| {
            if first_provisional.is_none() {
                first_provisional = Some((started.elapsed(), partial.report.selected_provider.unwrap()));
            }
        },
    )
    .await;
    let total1 = started.elapsed();

    let (first_at, first_prov) = first_provisional.expect("fast NetEase must emit before slow LRCLIB fails");
    assert_eq!(first_prov, LyricsProviderKind::Netease);
    assert!(
        first_at + Duration::from_millis(120) < total1,
        "NetEase ({first_at:?}) must not wait for failing LRCLIB ({total1:?})"
    );
    assert_eq!(out1.report.selected_provider, Some(LyricsProviderKind::Netease));
    assert!(out1.fatal_error.is_none());
    assert!(
        out1.report.attempts.iter().any(|a| {
            a.provider == LyricsProviderKind::Lrclib && matches!(a.status, AttemptStatus::Error(_))
        }),
        "LRCLIB error must be recorded in diagnostics: {:?}",
        out1.report.attempts
    );

    lrc_srv.abort();
    ne_srv.abort();

    // Case 2: LRCLIB fast (~10ms) Line-synced; NetEase delayed 300ms then returns anti-bot code -460
    let lrc2_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc2_addr = lrc2_listener.local_addr().unwrap();
    let lrc2_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc2_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            let body = serde_json::json!({
                "trackName": "Signal Glow",
                "artistName": "Nova Pulse",
                "duration": 195.0,
                "syncedLyrics": "[00:04.00]Fast LRCLIB line"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let ne2_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne2_addr = ne2_listener.local_addr().unwrap();
    let ne2_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne2_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            let body = serde_json::json!({ "code": -460, "msg": "Cheating" }).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let started2 = Instant::now();
    let mut first2: Option<Duration> = None;
    let out2 = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:fast_lrc_err_ne".into(),
            query,
            local_file: None,
            config: cfg,
            bypass_cache: true,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(format!("http://{lrc2_addr}/api")),
        Some(format!("http://{ne2_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {
            if first2.is_none() {
                first2 = Some(started2.elapsed());
            }
        },
    )
    .await;
    let total2 = started2.elapsed();

    let first2_at = first2.expect("LRCLIB must emit before slow NetEase errors");
    assert!(first2_at + Duration::from_millis(100) < total2);
    assert_eq!(out2.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert!(out2.fatal_error.is_none());
    assert!(
        out2.report.attempts.iter().any(|a| {
            a.provider == LyricsProviderKind::Netease
                && matches!(&a.status, AttemptStatus::Error(msg) if msg.contains("-460") && msg.contains("Cheating"))
        }),
        "NetEase anti-bot code and message must appear in diagnostics: {:?}",
        out2.report.attempts
    );

    lrc2_srv.abort();
    ne2_srv.abort();
}

#[tokio::test]
async fn netease_synthetic_checks_version_neg_one_null_fields_nolyric_and_abort() {
    let seen_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mode: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("null_fields_and_yrc"));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let paths_srv = seen_paths.clone();
    let mode_srv = mode.clone();
    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            paths_srv.lock().unwrap().push(path.clone());
            let cur_mode = *mode_srv.lock().unwrap();
            let body = if path.starts_with("/api/search/get/web?") {
                match cur_mode {
                    "null_songs" => serde_json::json!({
                        "code": 200,
                        "result": { "songs": null }
                    })
                    .to_string(),
                    "anti_bot" => serde_json::json!({
                        "code": -460,
                        "message": "Cheating"
                    })
                    .to_string(),
                    _ => serde_json::json!({
                        "code": 200,
                        "result": {
                            "songs": [{
                                "id": 9301,
                                "name": "Glass Horizon",
                                "artists": [{ "name": "Nova Pulse" }],
                                "album": { "name": null },
                                "duration": 200000,
                                "alias": null
                            }]
                        }
                    })
                    .to_string(),
                }
            } else {
                match cur_mode {
                    "null_fields_and_yrc" => {
                        // Only return YRC when client sends yv=-1 & lv=-1 (not yv=1!)
                        if path.contains("yv=-1") && path.contains("lv=-1") {
                            serde_json::json!({
                                "code": 200,
                                "pureMusic": null,
                                "nolyric": null,
                                "yrc": { "lyric": "[6000,2200](6000,1100,0)Glass (7100,1100,0)horizon\n" },
                                "lrc": { "lyric": null }
                            })
                            .to_string()
                        } else {
                            serde_json::json!({
                                "code": 200,
                                "yrc": { "lyric": "" },
                                "lrc": { "lyric": "" }
                            })
                            .to_string()
                        }
                    }
                    "nolyric_only" => serde_json::json!({
                        "code": 200,
                        "pureMusic": false,
                        "nolyric": true
                    })
                    .to_string(),
                    "pure_music" => serde_json::json!({
                        "code": 200,
                        "pureMusic": true,
                        "nolyric": true
                    })
                    .to_string(),
                    _ => serde_json::json!({ "code": 404 }).to_string(),
                }
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let api = format!("http://{addr}");
    let query = Query {
        artist: "Nova Pulse".into(),
        title: "Glass Horizon".into(),
        album: String::new(),
        duration_ms: 200_000,
    };

    // 1. Nullable JSON fields + yv=-1/lv=-1 request parameters succeed with authentic Word YRC
    let (lyrics, _, _) = fetch_netease_rich(&http, &api, &query, 5)
        .await
        .expect("nullable JSON fields must decode cleanly")
        .expect("yv=-1 must retrieve version-1 YRC");
    assert_eq!(lyrics.precision, TimingPrecision::Word);
    assert!(
        seen_paths
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.starts_with("/api/song/lyric?") && p.contains("yv=-1") && p.contains("lv=-1")),
        "NetEase lyric request must use lv=-1 & yv=-1: {:?}",
        seen_paths.lock().unwrap()
    );

    // 2. `nolyric: true` without `pureMusic: true` is a clean Miss (NOT false instrumental!)
    *mode.lock().unwrap() = "nolyric_only";
    let res_nolyric = fetch_netease_rich(&http, &api, &query, 5).await.unwrap();
    assert!(
        res_nolyric.is_none(),
        "NetEase nolyric:true without pureMusic:true must be a clean Miss, not instrumental"
    );

    // 3. `pureMusic: true` IS instrumental
    *mode.lock().unwrap() = "pure_music";
    let (inst, _, _) = fetch_netease_rich(&http, &api, &query, 5)
        .await
        .unwrap()
        .expect("pureMusic:true must return instrumental");
    assert!(inst.instrumental);

    // 4. `result: { songs: null }` is a clean Miss (no JSON decode error)
    *mode.lock().unwrap() = "null_songs";
    assert!(fetch_netease_rich(&http, &api, &query, 5).await.unwrap().is_none());

    // 5. Anti-bot `code: -460` surfaces diagnostic reason
    *mode.lock().unwrap() = "anti_bot";
    let err = fetch_netease_rich(&http, &api, &query, 5).await.unwrap_err();
    assert!(err.contains("-460") && err.contains("Cheating"), "got {err}");

    srv.abort();

    // 6. Aborting a slow streaming lookup cancels in-flight tasks cleanly without poisoning cache
    let dir = TempDir::new("abort-slow-lookup");
    let slow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let slow_addr = slow_listener.local_addr().unwrap();
    let slow_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = slow_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.enabled_providers = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);
    let cache_dir_c = cache_dir.clone();
    let ov_dir = dir.0.join("overrides");
    let http_c = http.clone();
    let query_c = query.clone();
    let cfg_c = cfg.clone();

    let handle = tokio::spawn(async move {
        resolve_lyrics_unified_streaming_with_endpoints(
            LyricsLookupInput {
                uri: "spotify:track:abort_me".into(),
                query: query_c,
                local_file: None,
                config: cfg_c,
                bypass_cache: false,
            },
            Some(&http_c),
            ov_dir,
            cache_dir_c,
            Some(format!("http://{slow_addr}/api")),
            Some(format!("http://{slow_addr}")),
            false,
            |_| async { Err("no-session".into()) },
            |_| {},
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(40)).await;
    handle.abort();
    let aborted = handle.await;
    assert!(aborted.is_err() && aborted.unwrap_err().is_cancelled());

    let key = lyrics_cache_key("spotify:track:abort_me", &query, None, &cfg);
    let mut cache = BoundedLyricsCache::new(cache_dir);
    assert!(
        matches!(cache.lookup(&key), CacheLookup::Miss),
        "aborted lookup must never write partial or negative cache entries"
    );

    slow_srv.abort();
}

#[tokio::test]
async fn preferred_source_persists_without_misusing_other_provider_cache_and_falls_back_without_delay() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    let dir = TempDir::new("remember-source-and-offset");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);
    let store = UserLyricsStore::new(overrides_dir.clone());

    // Local loopback synthetic LRCLIB mock with controllable delay/404 and hit counter.
    let lrc_hits = Arc::new(AtomicUsize::new(0));
    let lrc_fail = Arc::new(AtomicBool::new(false));
    let lrc_delay_ms = Arc::new(AtomicUsize::new(0));
    let lrc_hits_srv = lrc_hits.clone();
    let lrc_fail_srv = lrc_fail.clone();
    let lrc_delay_srv = lrc_delay_ms.clone();

    let lrc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc_addr = lrc_listener.local_addr().unwrap();
    let lrc_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc_listener.accept().await {
            let _ = read_request_path(&mut sock).await;
            lrc_hits_srv.fetch_add(1, Ordering::SeqCst);
            let delay = lrc_delay_srv.load(Ordering::SeqCst) as u64;
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let resp = if lrc_fail_srv.load(Ordering::SeqCst) {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            } else {
                let body = serde_json::json!({
                    "trackName": "Glass Beacon",
                    "artistName": "Synth Wave",
                    "albumName": "Test Horizon",
                    "duration": 200.0,
                    "instrumental": false,
                    "syncedLyrics": "[00:05.00]Synthetic LRCLIB line one\n[00:10.00]Synthetic LRCLIB line two"
                })
                .to_string();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // Fast loopback synthetic NetEase mock returning Word-synced YRC.
    let ne_hits = Arc::new(AtomicUsize::new(0));
    let ne_hits_srv = ne_hits.clone();
    let ne_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne_addr = ne_listener.local_addr().unwrap();
    let ne_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne_listener.accept().await {
            let path = read_request_path(&mut sock).await;
            ne_hits_srv.fetch_add(1, Ordering::SeqCst);
            let body = if path.starts_with("/api/search/get/web?") {
                serde_json::json!({
                    "code": 200,
                    "result": {
                        "songs": [{
                            "id": 9201,
                            "name": "Glass Beacon",
                            "artists": [{ "name": "Synth Wave" }],
                            "album": { "name": "Test Horizon" },
                            "duration": 200000,
                            "alias": []
                        }]
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "code": 200,
                    "pureMusic": false,
                    "yrc": {
                        "lyric": "[5000,3000](5000,1500,0)Synthetic (6500,1500,0)NetEase\n"
                    }
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![
        LyricsProviderKind::UserEdits,
        LyricsProviderKind::Lrclib,
        LyricsProviderKind::Netease,
    ];
    cfg.enabled_providers = vec![
        LyricsProviderKind::UserEdits,
        LyricsProviderKind::Lrclib,
        LyricsProviderKind::Netease,
    ];
    cfg.prefer_authentic_word_sync = true;

    let query = Query {
        artist: "Synth Wave".into(),
        title: "Glass Beacon".into(),
        album: "Test Horizon".into(),
        duration_ms: 200_000,
    };

    // 1. Baseline automatic lookup on Track A: NetEase (Word) wins and populates base cache.
    let track_a = "spotify:track:pref_restore_a";
    let baseline = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_a.into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {},
    )
    .await;
    assert_eq!(baseline.report.selected_provider, Some(LyricsProviderKind::Netease));
    assert_eq!(baseline.offset_ms, 0);

    // 2. User chooses LRCLIB + offset +275ms. On return/restart, base cache holding NetEase
    // MUST NOT pretend to match LRCLIB; LRCLIB is restored while NetEase remains available.
    store
        .save(
            track_a,
            &TrackLyricsOverride {
                offset_ms: 275,
                imported: None,
                preferred_provider: Some(LyricsProviderKind::Lrclib),
            },
        )
        .unwrap();
    let lrc_before = lrc_hits.load(Ordering::SeqCst);
    let ne_before = ne_hits.load(Ordering::SeqCst);
    let mut provisional_seen = Vec::new();
    let restored = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_a.into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |p| {
            if let Some(prov) = p.report.selected_provider {
                provisional_seen.push((prov, p.report.from_cache));
            }
        },
    )
    .await;
    assert_eq!(restored.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert_eq!(restored.lyrics.as_ref().unwrap().source, LyricsSource::Lrclib);
    assert_eq!(restored.offset_ms, 275);
    assert!(
        lrc_hits.load(Ordering::SeqCst) > lrc_before,
        "must query LRCLIB instead of serving NetEase base cache as LRCLIB"
    );
    assert_eq!(
        ne_hits.load(Ordering::SeqCst),
        ne_before,
        "NetEase base cache should not be redundantly re-queried over HTTP"
    );
    assert!(
        provisional_seen
            .iter()
            .any(|(p, cached)| *p == LyricsProviderKind::Netease && *cached),
        "cached NetEase fallback should surface immediately while LRCLIB is queried"
    );
    assert!(
        restored
            .alternatives
            .iter()
            .any(|(p, _)| *p == LyricsProviderKind::Netease)
            && restored
                .alternatives
                .iter()
                .any(|(p, _)| *p == LyricsProviderKind::Lrclib),
        "both preferred LRCLIB and cached NetEase must remain switchable"
    );

    // 3. Subsequent restart hits preferred LRCLIB cache with zero HTTP calls.
    let lrc_before_2 = lrc_hits.load(Ordering::SeqCst);
    let ne_before_2 = ne_hits.load(Ordering::SeqCst);
    let cached_restart = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_a.into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {},
    )
    .await;
    assert_eq!(cached_restart.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert!(cached_restart.report.from_cache);
    assert_eq!(cached_restart.offset_ms, 275);
    assert_eq!(lrc_hits.load(Ordering::SeqCst), lrc_before_2);
    assert_eq!(ne_hits.load(Ordering::SeqCst), ne_before_2);
    assert_eq!(cached_restart.alternatives.len(), 2);

    // 4. Track B prefers LRCLIB, but LRCLIB is slow (350ms) and absent (404).
    // Even with prefer_authentic_word_sync = false, fast NetEase streams immediately (no delay),
    // becomes final with honest NetEase attribution, and never pollutes LRCLIB's preferred cache.
    let track_b = "spotify:track:pref_missing_b";
    store
        .save(
            track_b,
            &TrackLyricsOverride {
                offset_ms: -400,
                imported: None,
                preferred_provider: Some(LyricsProviderKind::Lrclib),
            },
        )
        .unwrap();
    lrc_fail.store(true, Ordering::SeqCst);
    lrc_delay_ms.store(350, Ordering::SeqCst);

    let mut cfg_no_upgrade = cfg.clone();
    cfg_no_upgrade.prefer_authentic_word_sync = false;

    let started = Instant::now();
    let mut b_progress: Vec<(Duration, LyricsProviderKind)> = Vec::new();
    let fallback_out = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_b.into(),
            query: query.clone(),
            local_file: None,
            config: cfg_no_upgrade.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |p| {
            if let Some(prov) = p.report.selected_provider {
                b_progress.push((started.elapsed(), prov));
            }
        },
    )
    .await;
    let total_b = started.elapsed();
    assert!(
        !b_progress.is_empty(),
        "available NetEase fallback must stream immediately without waiting for slow absent LRCLIB"
    );
    assert_eq!(b_progress[0].1, LyricsProviderKind::Netease);
    assert!(
        b_progress[0].0 + Duration::from_millis(120) < total_b,
        "fallback arrived at {:?} vs total {total_b:?}",
        b_progress[0].0
    );
    assert_eq!(fallback_out.report.selected_provider, Some(LyricsProviderKind::Netease));
    assert_eq!(fallback_out.lyrics.as_ref().unwrap().source, LyricsSource::Netease);
    assert_eq!(fallback_out.offset_ms, -400);

    // When LRCLIB recovers later on Track B, NetEase's fallback cache MUST NOT mask LRCLIB!
    lrc_fail.store(false, Ordering::SeqCst);
    lrc_delay_ms.store(0, Ordering::SeqCst);
    let recovered_b = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_b.into(),
            query: query.clone(),
            local_file: None,
            config: cfg_no_upgrade,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {},
    )
    .await;
    assert_eq!(recovered_b.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert_eq!(recovered_b.offset_ms, -400);

    // 5. UserEdits preserved non-destructively when switching to LRCLIB, and restored when preferred
    // even if UserEdits is not first in provider_order.
    let track_c = "spotify:track:pref_user_edits_c";
    let user_edit = parse_auto(
        "[00:04.00]Synthetic saved user edit\n",
        LyricsFormatHint::Lrc,
        LyricsSource::UserImport,
    )
    .unwrap();
    store
        .save(
            track_c,
            &TrackLyricsOverride {
                offset_ms: 120,
                imported: Some(user_edit.clone()),
                preferred_provider: Some(LyricsProviderKind::Lrclib),
            },
        )
        .unwrap();
    let cfg_edits_after_lrclib = LyricsProviderConfig {
        provider_order: vec![LyricsProviderKind::Lrclib, LyricsProviderKind::UserEdits],
        enabled_providers: vec![LyricsProviderKind::Lrclib, LyricsProviderKind::UserEdits],
        ..cfg.clone()
    };
    let switched_away = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_c.into(),
            query: query.clone(),
            local_file: None,
            config: cfg_edits_after_lrclib,
            bypass_cache: true,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {},
    )
    .await;
    assert_eq!(switched_away.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert_eq!(switched_away.offset_ms, 120);
    assert!(
        switched_away
            .alternatives
            .iter()
            .any(|(p, _)| *p == LyricsProviderKind::UserEdits),
        "saved user edit must remain available as alternative"
    );

    // Switch preference back to UserEdits with UserEdits placed LAST in provider_order.
    store
        .save(
            track_c,
            &TrackLyricsOverride {
                offset_ms: 120,
                imported: Some(user_edit),
                preferred_provider: Some(LyricsProviderKind::UserEdits),
            },
        )
        .unwrap();
    let mut cfg_user_last = cfg.clone();
    cfg_user_last.provider_order = vec![
        LyricsProviderKind::Netease,
        LyricsProviderKind::Lrclib,
        LyricsProviderKind::UserEdits,
    ];
    let back_to_edit = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_c.into(),
            query: query.clone(),
            local_file: None,
            config: cfg_user_last,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {},
    )
    .await;
    assert_eq!(back_to_edit.report.selected_provider, Some(LyricsProviderKind::UserEdits));
    assert_eq!(
        back_to_edit.lyrics.as_ref().unwrap().lines[0].text,
        "Synthetic saved user edit"
    );

    // 6. Legacy profile override JSON (without `preferred_provider`) stays fully compatible.
    let track_d = "spotify:track:legacy_no_pref_d";
    store
        .save(
            track_d,
            &serde_json::from_str::<TrackLyricsOverride>(r#"{"offset_ms": -150, "imported": null}"#)
                .unwrap(),
        )
        .unwrap();
    let legacy_out = resolve_lyrics_unified_streaming_with_endpoints(
        LyricsLookupInput {
            uri: track_d.into(),
            query,
            local_file: None,
            config: cfg,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
        |_| {},
    )
    .await;
    assert_eq!(legacy_out.report.selected_provider, Some(LyricsProviderKind::Netease));
    assert_eq!(legacy_out.offset_ms, -150);

    lrc_srv.abort();
    ne_srv.abort();
}
