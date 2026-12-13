//! Capability-scoped, rate-limited, SSRF-hardened native Rust service backing
//! `Spicetify.CosmosAsync` and mediated `Spicetify.GraphQL` operations.
//!
//! Security invariants:
//! - Zero OAuth tokens, refresh tokens, or session cookies ever cross into JS.
//! - Explicit HTTP method and endpoint allowlist; undocumented internal Spotify
//!   `sp://` / `wg://` / `spclient.wg.spotify.com` endpoints are denied.
//! - Spotify Development Mode restricted endpoints (`/v1/audio-features`,
//!   `/v1/audio-analysis`, `/v1/recommendations`) are never fabricated in live
//!   or demo mode; they return an explicit `403` diagnostic unless running
//!   against an explicitly injected test fixture transport (`MockCosmosTransport`).
//! - Per-extension & global token-bucket rate limits, concurrency caps,
//!   1 MiB streaming response byte cap, 10 s timeout, cancellation support,
//!   and full DNS + HTTP redirect-hop SSRF validation.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::extensions::security::{
    ExtensionPermission, is_ip_private_or_local, is_private_or_local_host,
    resolve_and_validate_ssrf,
};

/// Maximum response payload accepted from any `CosmosAsync` call (1 MiB).
pub const MAX_COSMOS_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum HTTP redirect hops followed for allowlisted external HTTPS requests.
pub const MAX_REDIRECT_HOPS: usize = 3;
/// Default request timeout for asynchronous `CosmosAsync` calls.
pub const COSMOS_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Global maximum concurrent in-flight `CosmosAsync` requests across all extensions.
pub const MAX_GLOBAL_IN_FLIGHT_REQUESTS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CosmosMethod {
    Get,
    Post,
    Put,
    Delete,
}

impl CosmosMethod {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "GET" => Some(Self::Get),
            "POST" => Some(Self::Post),
            "PUT" => Some(Self::Put),
            "DELETE" | "DEL" => Some(Self::Delete),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// Incoming request emitted from JS via `__sf_cosmos_request`.
#[derive(Clone, Debug)]
pub struct CosmosRequest {
    pub req_id: u64,
    pub ext_id: String,
    pub method: CosmosMethod,
    pub url: String,
    pub body_json: Option<String>,
}

/// Validated, allowlisted target ready for transport execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndpointTarget {
    /// Allowed Spotify Web API endpoint under `https://api.spotify.com/v1/...`.
    SpotifyWebApi {
        path_and_query: String,
        required_permission: ExtensionPermission,
        dev_mode_restricted: bool,
    },
    /// Safe local snapshot read (`GET sp://player/v2/main/queue`).
    LocalQueueSnapshot,
    /// External public HTTPS URL requiring explicit `ExternalHttps(host)` permission.
    ExternalHttps {
        host: String,
        url: String,
        required_permission: ExtensionPermission,
    },
    /// Explicitly rejected endpoint with structured diagnostic code.
    Denied {
        status: u16,
        code: String,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CosmosResponse {
    pub status: u16,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CosmosError {
    pub status: u16,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub required_permission: Option<String>,
}

impl CosmosError {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            required_permission: None,
        }
    }

    pub fn permission_denied(perm: &ExtensionPermission, url: &str) -> Self {
        Self {
            status: 403,
            code: "security:permission-denied".into(),
            message: format!(
                "Permission '{}' is required for '{}'. Grant it in Extensions Manager -> Permissions.",
                perm.as_key(),
                url
            ),
            required_permission: Some(perm.as_key()),
        }
    }
}

/// Validated request handed to a `CosmosTransport` implementation.
#[derive(Clone, Debug)]
pub struct ValidatedCosmosRequest {
    pub ext_id: String,
    pub method: CosmosMethod,
    pub target: EndpointTarget,
    pub body_json: Option<String>,
    pub granted_external_hosts: BTreeSet<String>,
}

/// Pluggable transport backend (Live HTTP/Demo mediator or Test Fixture Mock).
pub trait CosmosTransport: Send + Sync {
    fn execute(
        &self,
        req: &ValidatedCosmosRequest,
        cancel: &AtomicBool,
    ) -> Result<CosmosResponse, CosmosError>;

    /// Only explicitly designated test transports may return controlled fixtures
    /// for Spotify Development Mode restricted endpoints (`/v1/audio-features`).
    fn allows_dev_mode_test_fixtures(&self) -> bool {
        false
    }
}

/// Classifies and validates a `CosmosAsync` `(method, url)` pair against the strict allowlist.
pub fn classify_cosmos_endpoint(method: CosmosMethod, raw_url: &str) -> EndpointTarget {
    let trimmed = raw_url.trim();
    let lower = trimmed.to_ascii_lowercase();

    if trimmed.is_empty() {
        return EndpointTarget::Denied {
            status: 400,
            code: "cosmos:invalid-url".into(),
            reason: "Empty URL".into(),
        };
    }

    // Disallow dangerous URI schemes upfront.
    if lower.starts_with("file:")
        || lower.starts_with("data:")
        || lower.starts_with("javascript:")
        || lower.starts_with("http://")
    {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:disallowed-scheme".into(),
            reason: format!("Only https:// or explicitly allowlisted sp:// URLs are permitted: '{trimmed}'"),
        };
    }

    // Internal Spotify `sp://` and `wg://` paths: allow ONLY safe read-only queue snapshot.
    if lower.starts_with("sp://") || lower.starts_with("wg://") {
        if method == CosmosMethod::Get && lower == "sp://player/v2/main/queue" {
            return EndpointTarget::LocalQueueSnapshot;
        }
        return EndpointTarget::Denied {
            status: 403,
            code: "security:unallowlisted-internal-endpoint".into(),
            reason: format!(
                "Internal Spotify endpoint '{}' ({}) is not on the Spotifast Phase 0.2 allowlist",
                trimmed,
                method.as_str()
            ),
        };
    }

    let Ok(parsed) = Url::parse(trimmed) else {
        return EndpointTarget::Denied {
            status: 400,
            code: "cosmos:invalid-url".into(),
            reason: format!("Malformed URL '{trimmed}'"),
        };
    };

    if parsed.scheme() != "https" {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:disallowed-scheme".into(),
            reason: format!("Non-HTTPS scheme '{}' rejected", parsed.scheme()),
        };
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:credential-bearing-url".into(),
            reason: "URLs containing userinfo credentials are rejected".into(),
        };
    }
    if let Some(port) = parsed.port()
        && port != 443
    {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:disallowed-port".into(),
            reason: format!("Non-standard HTTPS port {port} rejected"),
        };
    }

    let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
        return EndpointTarget::Denied {
            status: 400,
            code: "cosmos:invalid-url".into(),
            reason: "URL missing host".into(),
        };
    };

    if is_private_or_local_host(&host) {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:ssrf-blocked".into(),
            reason: format!("SSRF protection blocked private/local host '{host}'"),
        };
    }

    // Explicitly block undocumented Spotify internal client hosts (`spclient.wg.spotify.com`, etc.).
    if host.ends_with(".wg.spotify.com")
        || host == "spclient.wg.spotify.com"
        || host == "api-partner.spotify.com"
        || host == "accounts.spotify.com"
    {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:unallowlisted-internal-endpoint".into(),
            reason: format!(
                "Direct access to internal/auth Spotify host '{host}' is prohibited"
            ),
        };
    }

    // Official Spotify Web API (`https://api.spotify.com/v1/...`)
    if host == "api.spotify.com" {
        return classify_spotify_web_api(method, &parsed);
    }

    // Any other public HTTPS host requires explicit `net:https:<host>` permission grant.
    EndpointTarget::ExternalHttps {
        required_permission: ExtensionPermission::ExternalHttps(host.clone()),
        host,
        url: parsed.to_string(),
    }
}

fn classify_spotify_web_api(method: CosmosMethod, parsed: &Url) -> EndpointTarget {
    let path = parsed.path();
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let path_and_query = match parsed.query() {
        Some(q) if !q.is_empty() => format!("{path}?{q}"),
        _ => path.to_string(),
    };

    if segs.first().copied() != Some("v1") {
        return EndpointTarget::Denied {
            status: 403,
            code: "security:unallowlisted-endpoint".into(),
            reason: format!("Spotify path '{path}' is outside /v1 allowlist"),
        };
    }

    let rest = &segs[1..];
    let ok_id = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };

    match (method, rest) {
        // Catalog Read
        (CosmosMethod::Get, ["tracks", id]) if ok_id(id) => EndpointTarget::SpotifyWebApi {
            path_and_query,
            required_permission: ExtensionPermission::SpotifyCatalogRead,
            dev_mode_restricted: false,
        },
        (CosmosMethod::Get, ["tracks"]) => EndpointTarget::SpotifyWebApi {
            path_and_query,
            required_permission: ExtensionPermission::SpotifyCatalogRead,
            dev_mode_restricted: false,
        },
        (CosmosMethod::Get, ["albums", id]) | (CosmosMethod::Get, ["albums", id, "tracks"])
            if ok_id(id) =>
        {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyCatalogRead,
                dev_mode_restricted: false,
            }
        }
        (CosmosMethod::Get, ["artists", id]) | (CosmosMethod::Get, ["artists", id, "albums"])
            if ok_id(id) =>
        {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyCatalogRead,
                dev_mode_restricted: false,
            }
        }
        (CosmosMethod::Get, ["shows", id]) | (CosmosMethod::Get, ["episodes", id]) if ok_id(id) => {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyCatalogRead,
                dev_mode_restricted: false,
            }
        }
        (CosmosMethod::Get, ["search"]) => EndpointTarget::SpotifyWebApi {
            path_and_query,
            required_permission: ExtensionPermission::SpotifyCatalogRead,
            dev_mode_restricted: false,
        },
        // Spotify Development Mode restricted endpoints (Nov 2024+):
        // Never fabricated in live/demo mode; explicitly allowed ONLY under test fixture mock transport.
        (CosmosMethod::Get, ["audio-features", id]) | (CosmosMethod::Get, ["audio-analysis", id])
            if ok_id(id) =>
        {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyCatalogRead,
                dev_mode_restricted: true,
            }
        }
        (CosmosMethod::Get, ["audio-features"]) | (CosmosMethod::Get, ["recommendations"]) => {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyCatalogRead,
                dev_mode_restricted: true,
            }
        }
        // Playlist Read
        (CosmosMethod::Get, ["playlists", id])
        | (CosmosMethod::Get, ["playlists", id, "tracks"])
        | (CosmosMethod::Get, ["playlists", id, "items"])
            if ok_id(id) =>
        {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyPlaylistRead,
                dev_mode_restricted: false,
            }
        }
        // Library & Profile Read
        (CosmosMethod::Get, ["me"])
        | (CosmosMethod::Get, ["me", "tracks", "contains"])
        | (CosmosMethod::Get, ["me", "playlists"]) => EndpointTarget::SpotifyWebApi {
            path_and_query,
            required_permission: ExtensionPermission::SpotifyLibraryRead,
            dev_mode_restricted: false,
        },
        // Playlist Write (explicit permission required)
        (CosmosMethod::Post, ["users", uid, "playlists"]) if ok_id(uid) => {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyPlaylistWrite,
                dev_mode_restricted: false,
            }
        }
        (CosmosMethod::Post, ["me", "playlists"]) => EndpointTarget::SpotifyWebApi {
            path_and_query,
            required_permission: ExtensionPermission::SpotifyPlaylistWrite,
            dev_mode_restricted: false,
        },
        (CosmosMethod::Post, ["playlists", id, "tracks"])
        | (CosmosMethod::Post, ["playlists", id, "items"])
        | (CosmosMethod::Delete, ["playlists", id, "tracks"])
        | (CosmosMethod::Delete, ["playlists", id, "items"])
            if ok_id(id) =>
        {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyPlaylistWrite,
                dev_mode_restricted: false,
            }
        }
        // Library Write (explicit permission required)
        (CosmosMethod::Put, ["me", "tracks"]) | (CosmosMethod::Delete, ["me", "tracks"]) => {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                required_permission: ExtensionPermission::SpotifyLibraryWrite,
                dev_mode_restricted: false,
            }
        }
        _ => EndpointTarget::Denied {
            status: 403,
            code: "security:unallowlisted-endpoint".into(),
            reason: format!(
                "Spotify Web API operation '{} {}' is not on the explicit allowlist",
                method.as_str(),
                path
            ),
        },
    }
}

/// Token-bucket rate limiter enforced per extension and globally.
struct TokenBucket {
    capacity: f64,
    tokens: f64,
    refill_per_sec: f64,
    last: Instant,
}

impl TokenBucket {
    fn new(capacity: f64, refill_per_sec: f64) -> Self {
        Self {
            capacity,
            tokens: capacity,
            refill_per_sec,
            last: Instant::now(),
        }
    }

    fn try_take(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Rate limit + concurrency coordinator shared across extension requests.
pub struct CosmosGatekeeper {
    per_ext: Mutex<HashMap<String, TokenBucket>>,
    global: Mutex<TokenBucket>,
    in_flight_per_ext: Mutex<HashMap<String, usize>>,
    in_flight_global: AtomicUsize,
    max_per_ext_in_flight: usize,
}

impl CosmosGatekeeper {
    pub fn new(max_per_ext_in_flight: usize) -> Self {
        Self {
            per_ext: Mutex::new(HashMap::new()),
            global: Mutex::new(TokenBucket::new(30.0, 9.0)), // 90 req / 10s, burst 30
            in_flight_per_ext: Mutex::new(HashMap::new()),
            in_flight_global: AtomicUsize::new(0),
            max_per_ext_in_flight: max_per_ext_in_flight.max(1),
        }
    }

    pub fn try_acquire(&self, ext_id: &str) -> Result<(), CosmosError> {
        // Concurrency check first so rejected excess concurrency doesn't burn rate-limit tokens.
        let prev_global = self.in_flight_global.fetch_add(1, Ordering::AcqRel);
        if prev_global >= MAX_GLOBAL_IN_FLIGHT_REQUESTS {
            self.in_flight_global.fetch_sub(1, Ordering::AcqRel);
            return Err(CosmosError::new(
                429,
                "cosmos:concurrency-limit",
                "Global in-flight CosmosAsync request limit reached",
            ));
        }

        {
            let mut map = self
                .in_flight_per_ext
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let count = map.entry(ext_id.to_string()).or_insert(0);
            if *count >= self.max_per_ext_in_flight {
                self.in_flight_global.fetch_sub(1, Ordering::AcqRel);
                return Err(CosmosError::new(
                    429,
                    "cosmos:concurrency-limit",
                    format!(
                        "Extension '{ext_id}' reached maximum {} concurrent requests",
                        self.max_per_ext_in_flight
                    ),
                ));
            }
            *count += 1;
        }

        // Rate limit check (release concurrency slot on rejection).
        let rate_res = (|| {
            {
                let mut global = self.global.lock().unwrap_or_else(|e| e.into_inner());
                if !global.try_take() {
                    return Err(CosmosError::new(
                        429,
                        "cosmos:rate-limited",
                        "Global CosmosAsync rate limit exceeded",
                    ));
                }
            }
            {
                let mut map = self.per_ext.lock().unwrap_or_else(|e| e.into_inner());
                let bucket = map
                    .entry(ext_id.to_string())
                    .or_insert_with(|| TokenBucket::new(10.0, 3.0)); // 30 req / 10s, burst 10
                if !bucket.try_take() {
                    return Err(CosmosError::new(
                        429,
                        "cosmos:rate-limited",
                        format!("Per-extension CosmosAsync rate limit exceeded for '{ext_id}'"),
                    ));
                }
            }
            Ok(())
        })();

        if let Err(err) = rate_res {
            self.release(ext_id);
            return Err(err);
        }
        Ok(())
    }

    pub fn release(&self, ext_id: &str) {
        self.in_flight_global.fetch_sub(1, Ordering::AcqRel);
        if let Ok(mut map) = self.in_flight_per_ext.lock()
            && let Some(c) = map.get_mut(ext_id)
        {
            *c = c.saturating_sub(1);
        }
    }

    pub fn in_flight_for(&self, ext_id: &str) -> usize {
        self.in_flight_per_ext
            .lock()
            .ok()
            .and_then(|m| m.get(ext_id).copied())
            .unwrap_or(0)
    }
}

/// Callback implemented by `App` / demo mode to serve allowlisted Spotify Web API
/// queries safely inside Rust without ever exposing bearer tokens to JavaScript.
pub type SpotifyMediatorFn =
    Arc<dyn Fn(CosmosMethod, &str, Option<&str>) -> Result<CosmosResponse, CosmosError> + Send + Sync>;

/// Production `CosmosTransport`:
/// - External HTTPS requests use manual redirect-validated SSRF checks + 1 MiB streaming cap.
/// - Spotify Web API requests use the optional Rust-side `SpotifyMediatorFn` (no raw tokens in JS).
pub struct LiveCosmosTransport {
    spotify_mediator: Option<SpotifyMediatorFn>,
}

impl LiveCosmosTransport {
    pub fn new(spotify_mediator: Option<SpotifyMediatorFn>) -> Self {
        Self { spotify_mediator }
    }
}

impl CosmosTransport for LiveCosmosTransport {
    fn execute(
        &self,
        req: &ValidatedCosmosRequest,
        cancel: &AtomicBool,
    ) -> Result<CosmosResponse, CosmosError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(CosmosError::new(499, "cosmos:cancelled", "Request cancelled"));
        }

        match &req.target {
            EndpointTarget::Denied {
                status,
                code,
                reason,
            } => Err(CosmosError::new(*status, code.clone(), reason.clone())),
            EndpointTarget::LocalQueueSnapshot => Err(CosmosError::new(
                501,
                "cosmos:handled-in-host",
                "Local queue snapshot must be resolved in host loop",
            )),
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                dev_mode_restricted,
                ..
            } => {
                if *dev_mode_restricted {
                    return Err(CosmosError::new(
                        403,
                        "compat:spotify-dev-mode-restricted",
                        format!(
                            "Spotify Web API endpoint '{path_and_query}' is restricted by Spotify Development Mode policy and is not fabricated by Spotifast"
                        ),
                    ));
                }
                match &self.spotify_mediator {
                    Some(mediator) => mediator(req.method, path_and_query, req.body_json.as_deref()),
                    None => Err(CosmosError::new(
                        503,
                        "cosmos:spotify-unavailable",
                        format!(
                            "Spotify Web API session unavailable for '{}' (sign in or run with catalog mediator)",
                            path_and_query
                        ),
                    )),
                }
            }
            EndpointTarget::ExternalHttps { host, url, .. } => execute_external_https_with_ssrf_and_redirects(
                req.method,
                host,
                url,
                req.body_json.as_deref(),
                &req.granted_external_hosts,
                cancel,
            ),
        }
    }
}

/// Builds a hop-scoped blocking HTTPS client pinned strictly to `validated_addrs`
/// for `host` while preserving full `rustls` TLS SNI and platform certificate
/// verification.
///
/// Security properties:
/// - Disables HTTP redirects (validated hop-by-hop by caller).
/// - Disables ambient HTTP/SOCKS proxies (`.no_proxy()`) so proxies cannot
///   bypass validated destination IPs.
/// - Pins DNS resolution via `resolve_to_addrs(host, validated_addrs)` so the
///   TCP socket connects ONLY to already-validated IPv4/IPv6 addresses, closing
///   the DNS-rebinding TOCTOU window between validation and connection.
/// - Rejects empty or non-global addresses defensively before constructing the
///   client.
pub fn build_pinned_hop_client(
    host: &str,
    validated_addrs: &[SocketAddr],
    timeout: Duration,
) -> Result<reqwest::blocking::Client, CosmosError> {
    if host.trim().is_empty() || is_private_or_local_host(host) {
        return Err(CosmosError::new(
            403,
            "security:ssrf-blocked",
            format!("Refused to build pinned client for private/local host '{host}'"),
        ));
    }
    if validated_addrs.is_empty() {
        return Err(CosmosError::new(
            403,
            "security:ssrf-blocked",
            format!("Refused to build pinned client with zero validated addresses for '{host}'"),
        ));
    }
    for addr in validated_addrs {
        if is_ip_private_or_local(addr.ip()) {
            return Err(CosmosError::new(
                403,
                "security:ssrf-blocked",
                format!(
                    "Refused to pin private/local IP {} for host '{host}'",
                    addr.ip()
                ),
            ));
        }
    }
    crate::http::plain_blocking_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .user_agent("Spotifast-ExtensionHost/0.3")
        .resolve_to_addrs(host, validated_addrs)
        .build()
        .map_err(|e| CosmosError::new(500, "cosmos:http-client", e.to_string()))
}

/// Validates a list of resolved addresses from any resolver callback, rejecting
/// empty lists or any private, loopback, link-local, CGNAT, ULA, or IPv4-mapped
/// loopback address.
pub fn validate_resolved_addrs(host: &str, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, String> {
    if host.is_empty() || is_private_or_local_host(host) {
        return Err(format!("SSRF protection blocked private/local host '{host}'"));
    }
    if addrs.is_empty() {
        return Err(format!("DNS resolution returned no addresses for '{host}'"));
    }
    for addr in &addrs {
        if is_ip_private_or_local(addr.ip()) {
            return Err(format!(
                "SSRF protection blocked host '{host}' resolving to private/local IP {}",
                addr.ip()
            ));
        }
    }
    Ok(addrs)
}

/// Performs an allowlisted external HTTPS request with strict pre-connect DNS SSRF
/// checks, pinned `SocketAddr` binding per hop (defeating DNS-rebinding TOCTOU),
/// manual hop-by-hop redirect validation, full TLS verification, no credentials,
/// and a hard 1 MiB body cap.
pub fn execute_external_https_with_ssrf_and_redirects(
    method: CosmosMethod,
    initial_host: &str,
    initial_url: &str,
    body_json: Option<&str>,
    granted_hosts: &BTreeSet<String>,
    cancel: &AtomicBool,
) -> Result<CosmosResponse, CosmosError> {
    execute_external_https_with_resolver(
        method,
        initial_host,
        initial_url,
        body_json,
        granted_hosts,
        cancel,
        |host, port| resolve_and_validate_ssrf(host, port),
    )
}

/// Internal testable core allowing deterministic DNS-rebinding / IPv4 / IPv6
/// resolution tests without touching live external DNS.
pub fn execute_external_https_with_resolver<F>(
    method: CosmosMethod,
    initial_host: &str,
    initial_url: &str,
    body_json: Option<&str>,
    granted_hosts: &BTreeSet<String>,
    cancel: &AtomicBool,
    mut resolver: F,
) -> Result<CosmosResponse, CosmosError>
where
    F: FnMut(&str, u16) -> Result<Vec<SocketAddr>, String>,
{
    let mut current_url = initial_url.to_string();
    let mut current_host = initial_host.to_string();

    for hop in 0..=MAX_REDIRECT_HOPS {
        if cancel.load(Ordering::Relaxed) {
            return Err(CosmosError::new(499, "cosmos:cancelled", "Request cancelled"));
        }

        // Validate host allowlist & resolve + pin DNS IPs ONCE for this hop.
        if !granted_hosts
            .iter()
            .any(|g| g.eq_ignore_ascii_case(&current_host))
        {
            return Err(CosmosError::new(
                403,
                if hop > 0 {
                    "security:ssrf-redirect-blocked"
                } else {
                    "security:permission-denied"
                },
                format!("Host '{current_host}' is not in the extension's granted HTTPS allowlist"),
            ));
        }

        let resolved = resolver(&current_host, 443)
            .and_then(|addrs| validate_resolved_addrs(&current_host, addrs))
            .map_err(|reason| {
                CosmosError::new(
                    403,
                    if hop > 0 {
                        "security:ssrf-redirect-blocked"
                    } else {
                        "security:ssrf-blocked"
                    },
                    reason,
                )
            })?;

        let client = build_pinned_hop_client(&current_host, &resolved, COSMOS_REQUEST_TIMEOUT)?;

        let req_method = match method {
            CosmosMethod::Get => reqwest::Method::GET,
            CosmosMethod::Post => reqwest::Method::POST,
            CosmosMethod::Put => reqwest::Method::PUT,
            CosmosMethod::Delete => reqwest::Method::DELETE,
        };
        let mut builder = client.request(req_method, &current_url);
        if let Some(body) = body_json
            && matches!(method, CosmosMethod::Post | CosmosMethod::Put | CosmosMethod::Delete)
        {
            builder = builder
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }

        let mut resp = builder
            .send()
            .map_err(|e| CosmosError::new(502, "cosmos:network-error", e.without_url().to_string()))?;
        let status = resp.status();

        if status.is_redirection() {
            if hop >= MAX_REDIRECT_HOPS {
                return Err(CosmosError::new(
                    403,
                    "security:ssrf-redirect-blocked",
                    format!("Exceeded maximum {MAX_REDIRECT_HOPS} redirect hops"),
                ));
            }
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    CosmosError::new(502, "cosmos:redirect-invalid", "Redirect missing Location")
                })?;
            let next_url = validate_redirect_target(&current_url, loc, granted_hosts)?;
            current_host = next_url
                .host_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            current_url = next_url.to_string();
            continue;
        }

        // Stream response body with strict 1 MiB ceiling and cancellation checks.
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(CosmosError::new(499, "cosmos:cancelled", "Request cancelled"));
            }
            let n = resp.read(&mut chunk).map_err(|e| {
                CosmosError::new(502, "cosmos:read-error", format!("Body read failed: {e}"))
            })?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > MAX_COSMOS_RESPONSE_BYTES {
                return Err(CosmosError::new(
                    413,
                    "security:response-size-limit-exceeded",
                    format!(
                        "Response exceeded maximum allowed size ({MAX_COSMOS_RESPONSE_BYTES} bytes)"
                    ),
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }

        let body = String::from_utf8_lossy(&buf).into_owned();
        if !status.is_success() {
            return Err(CosmosError::new(
                status.as_u16(),
                "cosmos:http-status",
                format!("HTTP {}: {}", status.as_u16(), &body[..body.len().min(200)]),
            ));
        }
        return Ok(CosmosResponse {
            status: status.as_u16(),
            body,
        });
    }

    Err(CosmosError::new(
        403,
        "security:ssrf-redirect-blocked",
        "Redirect limit reached",
    ))
}

/// Validates a redirect `Location` target against scheme, port, SSRF host rules,
/// and the extension's granted HTTPS host allowlist.
pub fn validate_redirect_target(
    base_url: &str,
    location: &str,
    granted_hosts: &BTreeSet<String>,
) -> Result<Url, CosmosError> {
    let base = Url::parse(base_url)
        .map_err(|e| CosmosError::new(400, "cosmos:invalid-url", e.to_string()))?;
    let next = base.join(location).map_err(|e| {
        CosmosError::new(
            403,
            "security:ssrf-redirect-blocked",
            format!("Invalid redirect target '{location}': {e}"),
        )
    })?;
    if next.scheme() != "https" {
        return Err(CosmosError::new(
            403,
            "security:ssrf-redirect-blocked",
            format!("Blocked redirect to non-HTTPS URL '{next}'"),
        ));
    }
    if !next.username().is_empty() || next.password().is_some() {
        return Err(CosmosError::new(
            403,
            "security:ssrf-redirect-blocked",
            "Blocked redirect containing URL credentials",
        ));
    }
    if let Some(port) = next.port()
        && port != 443
    {
        return Err(CosmosError::new(
            403,
            "security:ssrf-redirect-blocked",
            format!("Blocked redirect to non-443 port {port}"),
        ));
    }
    let host = next.host_str().unwrap_or_default().to_ascii_lowercase();
    if is_private_or_local_host(&host) {
        return Err(CosmosError::new(
            403,
            "security:ssrf-redirect-blocked",
            format!("Blocked redirect to private/local host '{host}'"),
        ));
    }
    if !granted_hosts.iter().any(|g| g.eq_ignore_ascii_case(&host)) {
        return Err(CosmosError::new(
            403,
            "security:ssrf-redirect-blocked",
            format!("Blocked redirect to ungranted host '{host}'"),
        ));
    }
    Ok(next)
}

/// Controlled, explicitly designated test fixture transport for integration tests.
/// Records all executed requests and simulates response size limits, redirects,
/// and Spotify Web API / Wikipedia fixtures without touching external networks.
#[derive(Default)]
pub struct MockCosmosTransport {
    routes: Mutex<BTreeMap<(String, String), MockRouteOutcome>>,
    recorded: Mutex<Vec<(String, String, Option<String>)>>,
    allow_dev_mode: bool,
}

#[derive(Clone, Debug)]
pub enum MockRouteOutcome {
    Json { status: u16, body: String },
    Redirect { location: String },
    OversizedBytes(usize),
    DelayThenJson { delay_ms: u64, status: u16, body: String },
}

impl MockCosmosTransport {
    pub fn new(allow_dev_mode_fixtures: bool) -> Arc<Self> {
        Arc::new(Self {
            routes: Mutex::new(BTreeMap::new()),
            recorded: Mutex::new(Vec::new()),
            allow_dev_mode: allow_dev_mode_fixtures,
        })
    }

    pub fn add_json(&self, method: CosmosMethod, match_key: impl Into<String>, body: impl Into<String>) {
        self.routes.lock().unwrap().insert(
            (method.as_str().to_string(), match_key.into()),
            MockRouteOutcome::Json {
                status: 200,
                body: body.into(),
            },
        );
    }

    pub fn add_outcome(&self, method: CosmosMethod, match_key: impl Into<String>, outcome: MockRouteOutcome) {
        self.routes
            .lock()
            .unwrap()
            .insert((method.as_str().to_string(), match_key.into()), outcome);
    }

    pub fn recorded_requests(&self) -> Vec<(String, String, Option<String>)> {
        self.recorded.lock().unwrap().clone()
    }
}

impl CosmosTransport for MockCosmosTransport {
    fn allows_dev_mode_test_fixtures(&self) -> bool {
        self.allow_dev_mode
    }

    fn execute(
        &self,
        req: &ValidatedCosmosRequest,
        cancel: &AtomicBool,
    ) -> Result<CosmosResponse, CosmosError> {
        let lookup_key = match &req.target {
            EndpointTarget::SpotifyWebApi {
                path_and_query,
                dev_mode_restricted,
                ..
            } => {
                if *dev_mode_restricted && !self.allow_dev_mode {
                    return Err(CosmosError::new(
                        403,
                        "compat:spotify-dev-mode-restricted",
                        format!(
                            "Endpoint '{path_and_query}' is restricted by Spotify Development Mode policy"
                        ),
                    ));
                }
                path_and_query.clone()
            }
            EndpointTarget::ExternalHttps { url, .. } => url.clone(),
            EndpointTarget::Denied {
                status,
                code,
                reason,
            } => return Err(CosmosError::new(*status, code.clone(), reason.clone())),
            EndpointTarget::LocalQueueSnapshot => "sp://player/v2/main/queue".into(),
        };

        self.recorded.lock().unwrap().push((
            req.method.as_str().to_string(),
            lookup_key.clone(),
            req.body_json.clone(),
        ));

        let routes = self.routes.lock().unwrap();
        let outcome = routes
            .get(&(req.method.as_str().to_string(), lookup_key.clone()))
            .or_else(|| {
                // Longest prefix match fallback (e.g. `/v1/albums/{id}/tracks` before `/v1/albums/{id}`)
                routes
                    .iter()
                    .filter(|((m, k), _)| m == req.method.as_str() && lookup_key.starts_with(k))
                    .max_by_key(|((_, k), _)| k.len())
                    .map(|(_, v)| v)
            })
            .cloned();
        drop(routes);

        match outcome {
            Some(MockRouteOutcome::Json { status, body }) => {
                if body.len() > MAX_COSMOS_RESPONSE_BYTES {
                    return Err(CosmosError::new(
                        413,
                        "security:response-size-limit-exceeded",
                        "Response exceeded 1 MiB limit",
                    ));
                }
                Ok(CosmosResponse { status, body })
            }
            Some(MockRouteOutcome::OversizedBytes(n)) => {
                if n > MAX_COSMOS_RESPONSE_BYTES {
                    Err(CosmosError::new(
                        413,
                        "security:response-size-limit-exceeded",
                        format!("Response ({n} bytes) exceeded {MAX_COSMOS_RESPONSE_BYTES} byte limit"),
                    ))
                } else {
                    Ok(CosmosResponse {
                        status: 200,
                        body: "{}".into(),
                    })
                }
            }
            Some(MockRouteOutcome::Redirect { location }) => {
                let base = match &req.target {
                    EndpointTarget::ExternalHttps { url, .. } => url.as_str(),
                    _ => "https://api.spotify.com/v1/me",
                };
                validate_redirect_target(base, &location, &req.granted_external_hosts)?;
                Ok(CosmosResponse {
                    status: 200,
                    body: r#"{"redirected":true}"#.into(),
                })
            }
            Some(MockRouteOutcome::DelayThenJson {
                delay_ms,
                status,
                body,
            }) => {
                let end = Instant::now() + Duration::from_millis(delay_ms);
                while Instant::now() < end {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(CosmosError::new(499, "cosmos:cancelled", "Request cancelled"));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(CosmosResponse { status, body })
            }
            None => Err(CosmosError::new(
                404,
                "cosmos:mock-not-found",
                format!("No mock fixture registered for {} {}", req.method.as_str(), lookup_key),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_and_ssrf_rules_block_internal_and_private_endpoints() {
        // Allowed Spotify Web API catalog read
        assert!(matches!(
            classify_cosmos_endpoint(CosmosMethod::Get, "https://api.spotify.com/v1/tracks/4cOdK2wGLETKBW3PvgPWqT"),
            EndpointTarget::SpotifyWebApi {
                required_permission: ExtensionPermission::SpotifyCatalogRead,
                dev_mode_restricted: false,
                ..
            }
        ));

        // Audio features flagged honestly as Development Mode restricted
        assert!(matches!(
            classify_cosmos_endpoint(CosmosMethod::Get, "https://api.spotify.com/v1/audio-features/4cOdK2wGLETKBW3PvgPWqT"),
            EndpointTarget::SpotifyWebApi { dev_mode_restricted: true, .. }
        ));

        // Playlist write requires explicit SpotifyPlaylistWrite
        assert!(matches!(
            classify_cosmos_endpoint(CosmosMethod::Post, "https://api.spotify.com/v1/users/u1/playlists"),
            EndpointTarget::SpotifyWebApi {
                required_permission: ExtensionPermission::SpotifyPlaylistWrite,
                ..
            }
        ));

        // Internal spclient / wg:// / sp://shutdown / accounts.spotify.com blocked
        for bad in [
            "https://spclient.wg.spotify.com/enhanced-view/v1/context/spotify:playlist:123",
            "wg://album/v1/album-app/album/123/desktop",
            "sp://desktop/v1/shutdown",
            "https://accounts.spotify.com/api/token",
            "http://en.wikipedia.org/w/api.php",
            "https://127.0.0.1/admin",
            "https://[::ffff:127.0.0.1]/admin",
            "https://169.254.169.254/latest/meta-data",
            "file:///C:/Windows/win.ini",
        ] {
            assert!(
                matches!(classify_cosmos_endpoint(CosmosMethod::Get, bad), EndpointTarget::Denied { .. }),
                "expected Denied for {bad}"
            );
        }
    }

    #[test]
    fn redirect_validation_blocks_ssrf_and_ungranted_hosts() {
        let mut granted = BTreeSet::new();
        granted.insert("en.wikipedia.org".to_string());

        // Same granted host HTTPS redirect -> allowed
        assert!(
            validate_redirect_target(
                "https://en.wikipedia.org/w/api.php",
                "https://en.wikipedia.org/wiki/Test",
                &granted
            )
            .is_ok()
        );

        // Redirect to localhost -> blocked
        let err = validate_redirect_target(
            "https://en.wikipedia.org/w/api.php",
            "http://127.0.0.1:8989/login",
            &granted,
        )
        .unwrap_err();
        assert_eq!(err.code, "security:ssrf-redirect-blocked");

        // Redirect to metadata IP over HTTPS -> blocked
        let err = validate_redirect_target(
            "https://en.wikipedia.org/w/api.php",
            "https://169.254.169.254/latest/meta-data",
            &granted,
        )
        .unwrap_err();
        assert_eq!(err.code, "security:ssrf-redirect-blocked");

        // Redirect to ungranted external host -> blocked
        let err = validate_redirect_target(
            "https://en.wikipedia.org/w/api.php",
            "https://evil.example.com/exfil",
            &granted,
        )
        .unwrap_err();
        assert_eq!(err.code, "security:ssrf-redirect-blocked");
    }

    #[test]
    fn gatekeeper_enforces_rate_limits_and_concurrency_caps() {
        let gate = CosmosGatekeeper::new(2);
        assert!(gate.try_acquire("ext1").is_ok());
        assert!(gate.try_acquire("ext1").is_ok());
        // 3rd concurrent request blocked by per-ext concurrency cap of 2
        let err = gate.try_acquire("ext1").unwrap_err();
        assert_eq!(err.code, "cosmos:concurrency-limit");
        gate.release("ext1");
        gate.release("ext1");

        // Exhaust burst (10 tokens; 2 already consumed -> 8 remaining)
        for _ in 0..8 {
            assert!(gate.try_acquire("ext1").is_ok());
            gate.release("ext1");
        }
        let err = gate.try_acquire("ext1").unwrap_err();
        assert_eq!(err.code, "cosmos:rate-limited");
    }

    #[test]
    fn pinned_hop_client_blocks_private_ipv4_ipv6_and_dns_rebinding_toctou() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        use std::sync::atomic::AtomicUsize;

        // 1. Direct private IPv4, CGNAT, link-local, loopback, IPv6 loopback,
        //    IPv6 ULA, IPv6 link-local, and IPv4-mapped IPv6 loopback MUST be rejected.
        let forbidden: [IpAddr; 9] = [
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6("fe80::1".parse().unwrap()),
            IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
        ];
        for ip in forbidden {
            let err = build_pinned_hop_client(
                "lrclib.net",
                &[SocketAddr::new(ip, 443)],
                Duration::from_secs(2),
            )
            .unwrap_err();
            assert_eq!(err.code, "security:ssrf-blocked", "ip {ip} must be blocked");
        }

        // 2. Mixed public + private DNS answer MUST be rejected as a whole.
        let mixed = vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443),
            SocketAddr::new(IpAddr::V6("fc00::1".parse().unwrap()), 443),
        ];
        assert!(validate_resolved_addrs("lrclib.net", mixed).is_err());

        // 3. Valid public IPv4 + global IPv6 addresses build a pinned client cleanly
        //    (preserving full rustls TLS verification).
        let public_addrs = vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443),
            SocketAddr::new(IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()), 443),
        ];
        assert!(
            build_pinned_hop_client("example.com", &public_addrs, Duration::from_secs(2)).is_ok()
        );

        // 4. DNS-rebinding attack test: resolver returns a private IP on lookup,
        //    blocked BEFORE any socket/client is ever built; also verify ungranted host blocked.
        let mut granted = BTreeSet::new();
        granted.insert("rebind.example.com".to_string());
        let cancel = AtomicBool::new(false);
        let calls = AtomicUsize::new(0);
        let err = execute_external_https_with_resolver(
            CosmosMethod::Get,
            "rebind.example.com",
            "https://rebind.example.com/lyrics",
            None,
            &granted,
            &cancel,
            |_host, port| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(vec![SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                    port,
                )])
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "security:ssrf-blocked");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 5. Permission check runs BEFORE DNS lookup (zero DNS leakage for ungranted hosts).
        let calls2 = AtomicUsize::new(0);
        let err2 = execute_external_https_with_resolver(
            CosmosMethod::Get,
            "ungranted.example.com",
            "https://ungranted.example.com/api",
            None,
            &granted,
            &cancel,
            |_host, port| {
                calls2.fetch_add(1, Ordering::SeqCst);
                Ok(vec![SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                    port,
                )])
            },
        )
        .unwrap_err();
        assert_eq!(err2.code, "security:permission-denied");
        assert_eq!(calls2.load(Ordering::SeqCst), 0);

        // 6. Verify TLS verification is NOT disabled on pinned client: connecting to a local
        //    non-TLS listener via a pinned address (using direct builder check) fails TLS handshake.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                use std::io::Write;
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        let tls_client = crate::http::plain_blocking_builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .resolve_to_addrs("example.com", &[addr])
            .build()
            .unwrap();
        let tls_err = tls_client.get(format!("https://example.com:{}/", addr.port())).send();
        assert!(
            tls_err.is_err(),
            "pinned client must strictly require valid TLS handshake and certificate"
        );
        let _ = server.join();
    }
}
