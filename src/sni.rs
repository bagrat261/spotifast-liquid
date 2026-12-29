//! Experimental opt-in SNI IP-pinning mode for Spotifast (without WARP or VPN).
//!
//! Works like `curl --resolve <host>:443:<ip>` inside this process only:
//! - Explicit opt-in only; disabled by default.
//! - Applies strictly to an exact allowlist of Spotify service hostnames
//!   (`api.spotify.com`, `accounts.spotify.com`, `spclient.wg.spotify.com`,
//!   plus auxiliary Spotify endpoints only when explicitly verified or requested).
//! - All other domains remain direct (no OS `hosts` file or DNS modifications,
//!   no implicit third-party proxy).
//! - Standard TLS certificate and SNI hostname verification is always enforced
//!   via `rustls` and the system trust store; certificate checks are never disabled.
//! - Candidate probing is strictly token-free (no OAuth tokens, cookies, Client IDs,
//!   or account credentials are ever sent) and fails closed if no valid route passes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use tokio::sync::Semaphore;

/// Core Spotify service hostnames required for Web API, sign-in, and spclient.
pub const CORE_SPOTIFY_HOSTS: [&str; 3] = [
    "api.spotify.com",
    "accounts.spotify.com",
    "spclient.wg.spotify.com",
];

/// Additional exact Spotify service hostnames used by Pathfinder and `librespot`.
/// Only pinned when explicitly requested or when the selected candidate passes
/// a standard verified-TLS probe for that exact hostname.
pub const AUXILIARY_SPOTIFY_HOSTS: [&str; 4] = [
    "api-partner.spotify.com",
    "apresolve.spotify.com",
    "login5.spotify.com",
    "clienttoken.spotify.com",
];

/// Complete exact allowlist of Spotify hostnames eligible for SNI IP pinning.
/// Wildcards and non-Spotify hostnames are always rejected.
pub const ALLOWED_SPOTIFY_HOSTS: [&str; 7] = [
    "api.spotify.com",
    "accounts.spotify.com",
    "spclient.wg.spotify.com",
    "api-partner.spotify.com",
    "apresolve.spotify.com",
    "login5.spotify.com",
    "clienttoken.spotify.com",
];

/// Standard HTTPS port enforced for user-supplied SNI routes.
pub const SNI_TLS_PORT: u16 = 443;

/// Default per-probe timeout for token-free TLS/HTTP verification.
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Upper bound on total candidate IP entries accepted from CLI, UI, or file.
pub const MAX_CANDIDATES: usize = 32;

/// Maximum concurrent probe connections during automatic candidate selection.
const MAX_CONCURRENT_PROBES: usize = 6;

/// Maximum response body size read from `apresolve.spotify.com` during probing.
const MAX_APRESOLVE_BODY_BYTES: usize = 16 * 1024;

/// Returns `true` only if `host` is an exact (case-insensitive) match in
/// [`ALLOWED_SPOTIFY_HOSTS`]. Never accepts wildcards, trailing dots, or suffixes.
pub fn is_allowed_spotify_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    ALLOWED_SPOTIFY_HOSTS.contains(&lower.as_str())
}

/// Normalizes and validates an exact Spotify hostname against [`ALLOWED_SPOTIFY_HOSTS`].
pub fn validate_spotify_host(host: &str) -> Result<String, String> {
    let normalized = host.trim().to_ascii_lowercase();
    if ALLOWED_SPOTIFY_HOSTS.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(format!(
            "unsupported SNI host '{host}': only exact Spotify service hosts are allowed ({})",
            ALLOWED_SPOTIFY_HOSTS.join(", ")
        ))
    }
}

/// Validates a candidate IP address for SNI routing.
/// Rejects unspecified (`0.0.0.0`, `::`), multicast, broadcast, and link-local addresses.
pub fn validate_candidate_ip(raw: &str) -> Result<IpAddr, String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let ip: IpAddr = stripped
        .parse()
        .map_err(|_| format!("invalid IP address '{raw}'"))?;
    if !is_usable_ip(ip) {
        return Err(format!(
            "IP address '{ip}' cannot be used for SNI routing (unspecified, link-local, broadcast, or multicast)"
        ));
    }
    Ok(ip)
}

fn is_usable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_unspecified()
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && !v4.is_link_local()
                && v4 != Ipv4Addr::new(169, 254, 169, 254)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_usable_ip(IpAddr::V4(v4));
            }
            !v6.is_unspecified() && !v6.is_multicast() && !is_ipv6_link_local(v6)
        }
    }
}

fn is_ipv6_link_local(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

/// User-supplied experimental SNI configuration before probing and route selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SniSpec {
    /// Candidate IPs applied across all target Spotify hosts (in user preference order).
    shared_candidates: Vec<IpAddr>,
    /// Explicit per-host candidate IPs (keys guaranteed in [`ALLOWED_SPOTIFY_HOSTS`]).
    per_host_candidates: BTreeMap<String, Vec<IpAddr>>,
    /// Explicit host filter when the user passed `--sni-host`. When `None`, the
    /// core Spotify hosts (plus any explicitly pinned hosts) are required.
    explicit_hosts: Option<Vec<String>>,
}

impl SniSpec {
    /// Parses CLI `--sni-ip` values, optional `--sni-list` file, and optional `--sni-host` filter.
    pub fn from_inputs(
        raw_entries: &[String],
        list_file: Option<&Path>,
        explicit_hosts: &[String],
    ) -> Result<Self, String> {
        let mut combined = String::new();
        for entry in raw_entries {
            combined.push_str(entry);
            combined.push('\n');
        }
        if let Some(path) = list_file {
            // Tolerate UTF-8 BOM or Windows ANSI/CP1251 comments (e.g. edited
            // in Notepad or rewritten by an installer); IPv4/host entries are
            // pure ASCII and still parse strictly.
            let bytes = std::fs::read(path).map_err(|error| {
                format!("unable to read SNI list '{}': {error}", path.display())
            })?;
            let contents = String::from_utf8_lossy(&bytes);
            combined.push_str(contents.trim_start_matches('\u{feff}'));
            combined.push('\n');
        }
        Self::parse_text(&combined, explicit_hosts)
    }

    /// Parses freeform text (newline, comma, or semicolon separated) containing
    /// bare IPs and/or `host=ip` / `host:443=ip` / `host ip` mappings.
    pub fn parse_text(text: &str, explicit_hosts: &[String]) -> Result<Self, String> {
        let mut host_filter: Option<Vec<String>> = None;
        if !explicit_hosts.is_empty() {
            let mut validated = Vec::new();
            for raw in explicit_hosts {
                for part in raw.split(',') {
                    let part = part.trim();
                    if part.is_empty() {
                        continue;
                    }
                    let host = validate_spotify_host(part)?;
                    if !validated.contains(&host) {
                        validated.push(host);
                    }
                }
            }
            if validated.is_empty() {
                return Err("at least one valid Spotify host is required with --sni-host".into());
            }
            host_filter = Some(validated);
        }

        let mut shared_candidates: Vec<IpAddr> = Vec::new();
        let mut per_host_candidates: BTreeMap<String, Vec<IpAddr>> = BTreeMap::new();
        let mut total_entries = 0usize;

        for (line_idx, raw_line) in text.lines().enumerate() {
            let line = raw_line
                .split_once('#')
                .map_or(raw_line, |(before, _)| before)
                .trim();
            if line.is_empty() {
                continue;
            }
            for raw_item in line.split([',', ';']) {
                let item = raw_item.trim();
                if item.is_empty() {
                    continue;
                }
                if total_entries >= MAX_CANDIDATES {
                    return Err(format!(
                        "too many SNI candidate entries (maximum {MAX_CANDIDATES})"
                    ));
                }
                match parse_single_entry(item) {
                    Ok(ParsedEntry::SharedIp(ip)) => {
                        if !shared_candidates.contains(&ip) {
                            shared_candidates.push(ip);
                            total_entries += 1;
                        }
                    }
                    Ok(ParsedEntry::HostIp(host, ip)) => {
                        let list = per_host_candidates.entry(host).or_default();
                        if !list.contains(&ip) {
                            list.push(ip);
                            total_entries += 1;
                        }
                    }
                    Err(error) => {
                        return Err(format!("line {}: {error}", line_idx + 1));
                    }
                }
            }
        }

        if shared_candidates.is_empty() && per_host_candidates.is_empty() {
            return Err("enter at least one SNI candidate IP or host=IP entry".into());
        }

        if let Some(filter) = &host_filter {
            for host in per_host_candidates.keys() {
                if !filter.contains(host) {
                    return Err(format!(
                        "per-host entry '{host}' is not included in the selected --sni-host list"
                    ));
                }
            }
            for host in filter {
                if shared_candidates.is_empty() && !per_host_candidates.contains_key(host) {
                    return Err(format!(
                        "no SNI candidate IP supplied for required host '{host}'"
                    ));
                }
            }
        }

        Ok(Self {
            shared_candidates,
            per_host_candidates,
            explicit_hosts: host_filter,
        })
    }

    /// Required Spotify hostnames that must pass standard TLS verification
    /// before this SNI spec can be activated.
    pub fn required_hosts(&self) -> Vec<String> {
        if let Some(explicit) = &self.explicit_hosts {
            return explicit.clone();
        }
        if self.shared_candidates.is_empty() {
            // Pure per-host specification: require every explicitly named Spotify host.
            return self.per_host_candidates.keys().cloned().collect();
        }
        let mut hosts: Vec<String> = CORE_SPOTIFY_HOSTS
            .iter()
            .map(|h| (*h).to_owned())
            .collect();
        for host in self.per_host_candidates.keys() {
            if !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        hosts
    }

    /// Whether auxiliary Spotify hosts (`api-partner`, `apresolve`, `login5`,
    /// `clienttoken`) should also be probed against a unified winning IP.
    pub fn probe_auxiliary_hosts(&self) -> bool {
        self.explicit_hosts.is_none() && !self.shared_candidates.is_empty()
    }

    /// Candidate IPs eligible for `host`, in user-specified preference order.
    /// Explicit per-host candidates come before shared pool candidates.
    pub fn candidates_for(&self, host: &str) -> Vec<IpAddr> {
        let mut result = Vec::new();
        if let Some(specific) = self.per_host_candidates.get(host) {
            for ip in specific {
                if !result.contains(ip) {
                    result.push(*ip);
                }
            }
        }
        for ip in &self.shared_candidates {
            if !result.contains(ip) {
                result.push(*ip);
            }
        }
        result
    }

    /// All distinct candidate IPs present in this spec, preserving first-seen order.
    pub fn all_candidates(&self) -> Vec<IpAddr> {
        let mut all = Vec::new();
        for ip in &self.shared_candidates {
            if !all.contains(ip) {
                all.push(*ip);
            }
        }
        for ips in self.per_host_candidates.values() {
            for ip in ips {
                if !all.contains(ip) {
                    all.push(*ip);
                }
            }
        }
        all
    }

    /// Human-readable one-line summary of the requested input (for UI/logs).
    pub fn summary(&self) -> String {
        let hosts = self.required_hosts().join(", ");
        let count = self.all_candidates().len();
        format!("{count} candidate IP(s) for [{hosts}]")
    }
}

enum ParsedEntry {
    SharedIp(IpAddr),
    HostIp(String, IpAddr),
}

fn parse_single_entry(item: &str) -> Result<ParsedEntry, String> {
    if let Some((left, right)) = item.split_once('=') {
        let (host, port) = parse_host_optional_port(left.trim())?;
        if let Some(port) = port
            && port != SNI_TLS_PORT
        {
            return Err(format!(
                "unsupported port {port} for '{host}': SNI mode only routes HTTPS port {SNI_TLS_PORT}"
            ));
        }
        let host = validate_spotify_host(host)?;
        let ip = validate_candidate_ip(right.trim())?;
        return Ok(ParsedEntry::HostIp(host, ip));
    }

    let parts: Vec<&str> = item.split_whitespace().collect();
    if parts.len() == 2 {
        // Support `host ip` or `ip host`? Require `host ip` explicitly to avoid ambiguity.
        let (host, port) = parse_host_optional_port(parts[0])?;
        if let Some(port) = port
            && port != SNI_TLS_PORT
        {
            return Err(format!(
                "unsupported port {port} for '{host}': SNI mode only routes HTTPS port {SNI_TLS_PORT}"
            ));
        }
        let host = validate_spotify_host(host)?;
        let ip = validate_candidate_ip(parts[1])?;
        return Ok(ParsedEntry::HostIp(host, ip));
    }
    if parts.len() > 2 {
        return Err(format!(
            "invalid SNI entry '{item}': expected an IP address or 'host=IP'"
        ));
    }

    // Bare IP (or bare host=IP without '='? Reject hostnames without IP).
    let ip = validate_candidate_ip(item)?;
    Ok(ParsedEntry::SharedIp(ip))
}

fn parse_host_optional_port(raw: &str) -> Result<(&str, Option<u16>), String> {
    if let Some((host, port_str)) = raw.rsplit_once(':')
        && !host.contains(':')
    {
        let port: u16 = port_str
            .parse()
            .map_err(|_| format!("invalid port '{port_str}' in '{raw}'"))?;
        return Ok((host, Some(port)));
    }
    Ok((raw, None))
}

/// Validated, immutable active SNI route mapping exact Spotify hostnames to
/// verified `SocketAddr` endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SniRoute {
    /// Exact lowercase Spotify hostname -> target socket address (port 443 in production).
    mappings: BTreeMap<String, SocketAddr>,
}

impl SniRoute {
    /// Constructs a validated route from `(host, ip)` pairs on standard HTTPS port 443.
    pub fn from_host_ips(
        entries: impl IntoIterator<Item = (String, IpAddr)>,
    ) -> Result<Self, String> {
        let mut mappings = BTreeMap::new();
        for (host, ip) in entries {
            let host = validate_spotify_host(&host)?;
            if !is_usable_ip(ip) {
                return Err(format!("invalid SNI target IP '{ip}'"));
            }
            mappings.insert(host, SocketAddr::new(ip, SNI_TLS_PORT));
        }
        if mappings.is_empty() {
            return Err("SNI route must map at least one allowed Spotify hostname".into());
        }
        Ok(Self { mappings })
    }

    /// Constructs a validated route with explicit ports (used by offline local TLS tests).
    #[doc(hidden)]
    pub fn from_host_addrs_for_test(
        entries: impl IntoIterator<Item = (String, SocketAddr)>,
    ) -> Result<Self, String> {
        let mut mappings = BTreeMap::new();
        for (host, addr) in entries {
            let host = validate_spotify_host(&host)?;
            if !is_usable_ip(addr.ip()) || addr.port() == 0 {
                return Err(format!("invalid SNI target socket address '{addr}'"));
            }
            mappings.insert(host, addr);
        }
        if mappings.is_empty() {
            return Err("SNI route must map at least one allowed Spotify hostname".into());
        }
        Ok(Self { mappings })
    }

    /// Exact hostname mappings (`host -> SocketAddr`).
    pub fn mappings(&self) -> &BTreeMap<String, SocketAddr> {
        &self.mappings
    }

    /// Resolves `host:port` to its pinned socket address if and only if `host`
    /// is an exact allowlisted entry in this route and `port` matches the
    /// mapped TLS port (443 in production). Everything else returns `None`
    /// and stays direct.
    pub fn resolve_host(&self, host: &str, port: u16) -> Option<SocketAddr> {
        let lower = host.to_ascii_lowercase();
        let addr = self.mappings.get(&lower).copied()?;
        if port == SNI_TLS_PORT || port == addr.port() {
            Some(addr)
        } else {
            None
        }
    }

    /// Applies this exact SNI route to an async `reqwest::ClientBuilder`.
    /// Disables system/saved proxies (`.no_proxy()`) so non-Spotify domains go
    /// direct while mapped Spotify hostnames connect to their pinned IP with
    /// full standard TLS SNI and certificate verification.
    pub fn apply_to_reqwest(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        let mut builder = builder.no_proxy();
        for (host, addr) in &self.mappings {
            builder = builder.resolve(host, *addr);
        }
        builder
    }

    /// Applies this exact SNI route to a blocking `reqwest::blocking::ClientBuilder`.
    pub fn apply_to_blocking(
        &self,
        builder: reqwest::blocking::ClientBuilder,
    ) -> reqwest::blocking::ClientBuilder {
        let mut builder = builder.no_proxy();
        for (host, addr) in &self.mappings {
            builder = builder.resolve(host, *addr);
        }
        builder
    }

    /// Concise human-readable summary of pinned Spotify routes.
    pub fn summary(&self) -> String {
        let unique_ips: BTreeSet<IpAddr> = self.mappings.values().map(SocketAddr::ip).collect();
        if unique_ips.len() == 1
            && let Some(ip) = unique_ips.iter().next()
        {
            let hosts: Vec<&str> = self.mappings.keys().map(String::as_str).collect();
            return format!("{ip} ({})", hosts.join(", "));
        }
        self.mappings
            .iter()
            .map(|(host, addr)| format!("{host}={}", addr.ip()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Result of one token-free TLS/HTTP probe for a single `(host, ip)` pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostProbeOutcome {
    pub host: String,
    pub ip: IpAddr,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub ok: bool,
    pub error: Option<String>,
}

/// Selected verified SNI route together with probe diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SniSelection {
    pub route: SniRoute,
    pub avg_latency_ms: u64,
    pub probes: Vec<HostProbeOutcome>,
}

/// Failure report when no candidate passes standard TLS verification for all required hosts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SniProbeFailure {
    pub reason: String,
    pub probes: Vec<HostProbeOutcome>,
}

impl fmt::Display for SniProbeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.reason)
    }
}

/// Runtime UI/session state for the experimental SNI override.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SniSessionState {
    /// Disabled (default): normal saved proxy settings apply.
    #[default]
    Off,
    /// Actively running token-free TLS probes against user-supplied candidates.
    Probing { summary: String },
    /// Active for this session only, temporarily overriding any saved proxy.
    Active {
        route: SniRoute,
        avg_latency_ms: u64,
    },
    /// Probing failed closed: requests are blocked until a working SNI IP is
    /// applied or the user restores saved proxy settings.
    Failed { reason: String },
}

impl SniSessionState {
    /// Returns `true` whenever SNI mode is overriding normal proxy settings
    /// (including while probing or failed-closed so traffic never leaks to WARP/direct).
    pub fn is_override_active(&self) -> bool {
        !matches!(self, Self::Off)
    }

    pub fn active_route(&self) -> Option<&SniRoute> {
        match self {
            Self::Active { route, .. } => Some(route),
            _ => None,
        }
    }
}

/// Internal probe configuration. Production callers always use [`ProbeOptions::production`],
/// which enforces port `443` and standard system root certificates.
#[derive(Clone)]
pub struct ProbeOptions {
    pub timeout: Duration,
    port_override: Option<u16>,
    extra_root_cert: Option<reqwest::Certificate>,
    probe_auxiliary: bool,
}

impl ProbeOptions {
    /// Standard production probe options: port 443, system trust store, standard TLS verification.
    pub fn production(timeout: Duration) -> Self {
        Self {
            timeout,
            port_override: None,
            extra_root_cert: None,
            probe_auxiliary: true,
        }
    }

    /// Test-only probe options allowing a local mock TLS server on an ephemeral
    /// port signed by a test CA while keeping full `rustls` certificate & hostname
    /// verification enabled.
    #[doc(hidden)]
    pub fn for_local_tls_test(
        timeout: Duration,
        port: u16,
        test_ca_der: &[u8],
    ) -> Result<Self, String> {
        let cert = reqwest::Certificate::from_der(test_ca_der)
            .map_err(|error| format!("invalid test CA DER certificate: {error}"))?;
        Ok(Self {
            timeout,
            port_override: Some(port),
            extra_root_cert: Some(cert),
            probe_auxiliary: false,
        })
    }

    /// Test-only probe options targeting a specific local port using ONLY the
    /// standard system trust store (to verify untrusted/self-signed certs are rejected).
    #[doc(hidden)]
    pub fn for_local_port_with_system_roots_test(timeout: Duration, port: u16) -> Self {
        Self {
            timeout,
            port_override: Some(port),
            extra_root_cert: None,
            probe_auxiliary: false,
        }
    }

    fn target_port(&self) -> u16 {
        self.port_override.unwrap_or(SNI_TLS_PORT)
    }
}

/// Token-free probe URL for each allowlisted Spotify hostname.
fn probe_url_for_host(host: &str, port: u16) -> String {
    let path = match host {
        "api.spotify.com" => "/v1/me",
        "accounts.spotify.com" => "/en/login",
        "apresolve.spotify.com" => "/?type=accesspoint",
        _ => "/",
    };
    if port == SNI_TLS_PORT {
        format!("https://{host}{path}")
    } else {
        format!("https://{host}:{port}{path}")
    }
}

/// Performs automatic token-free TLS/HTTP probing across the user's candidate
/// IPs and selects a verified working route, or fails closed with diagnostics.
pub async fn probe_and_select(
    spec: &SniSpec,
    timeout: Duration,
) -> Result<SniSelection, SniProbeFailure> {
    probe_and_select_with_options(spec, &ProbeOptions::production(timeout)).await
}

/// Same as [`probe_and_select`] with explicit [`ProbeOptions`] (used by tests
/// to point at local mock TLS listeners while keeping full certificate checks).
pub async fn probe_and_select_with_options(
    spec: &SniSpec,
    options: &ProbeOptions,
) -> Result<SniSelection, SniProbeFailure> {
    let required_hosts = spec.required_hosts();
    if required_hosts.is_empty() {
        return Err(SniProbeFailure {
            reason: "SNI configuration has no target Spotify hosts".into(),
            probes: Vec::new(),
        });
    }

    // Build deduplicated (host, ip) probe tasks for all required hosts.
    let mut pairs: Vec<(String, IpAddr)> = Vec::new();
    for host in &required_hosts {
        for ip in spec.candidates_for(host) {
            if !pairs.iter().any(|(h, existing)| h == host && *existing == ip) {
                pairs.push((host.clone(), ip));
            }
        }
    }

    let mut probes = run_probe_batch(&pairs, options).await;

    // 1. Prefer a single candidate IP that passes ALL required hosts (lowest total latency).
    let mut best_unified: Option<(IpAddr, u64, usize)> = None;
    for (idx, ip) in spec.all_candidates().into_iter().enumerate() {
        let mut all_ok = true;
        let mut total_ms = 0u64;
        for host in &required_hosts {
            match probes
                .iter()
                .find(|p| p.host == *host && p.ip == ip && p.ok)
            {
                Some(outcome) => total_ms = total_ms.saturating_add(outcome.latency_ms),
                None => {
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            let replace = match best_unified {
                None => true,
                Some((_, best_ms, best_idx)) => {
                    total_ms < best_ms || (total_ms == best_ms && idx < best_idx)
                }
            };
            if replace {
                best_unified = Some((ip, total_ms, idx));
            }
        }
    }

    let port = options.target_port();
    let mut chosen: BTreeMap<String, SocketAddr> = BTreeMap::new();
    let mut total_latency_ms = 0u64;

    if let Some((winning_ip, total_ms, _)) = best_unified {
        for host in &required_hosts {
            chosen.insert(host.clone(), SocketAddr::new(winning_ip, port));
        }
        total_latency_ms = total_ms;

        // Probe auxiliary exact Spotify hosts against the winning IP and pin
        // only those that also pass standard verified-TLS checks.
        if options.probe_auxiliary && spec.probe_auxiliary_hosts() {
            let aux_pairs: Vec<(String, IpAddr)> = AUXILIARY_SPOTIFY_HOSTS
                .iter()
                .filter(|host| !chosen.contains_key(**host))
                .map(|host| ((*host).to_owned(), winning_ip))
                .collect();
            if !aux_pairs.is_empty() {
                let aux_outcomes = run_probe_batch(&aux_pairs, options).await;
                for outcome in &aux_outcomes {
                    if outcome.ok {
                        chosen.insert(outcome.host.clone(), SocketAddr::new(winning_ip, port));
                    }
                }
                probes.extend(aux_outcomes);
            }
        }
    } else {
        // 2. Otherwise assemble the fastest verified IP per required host.
        let mut missing_hosts = Vec::new();
        for host in &required_hosts {
            let candidates = spec.candidates_for(host);
            let best_for_host = candidates
                .iter()
                .enumerate()
                .filter_map(|(idx, ip)| {
                    probes
                        .iter()
                        .find(|p| p.host == *host && p.ip == *ip && p.ok)
                        .map(|p| (*ip, p.latency_ms, idx))
                })
                .min_by_key(|&(_, ms, idx)| (ms, idx));
            match best_for_host {
                Some((ip, ms, _)) => {
                    chosen.insert(host.clone(), SocketAddr::new(ip, port));
                    total_latency_ms = total_latency_ms.saturating_add(ms);
                }
                None => missing_hosts.push(host.clone()),
            }
        }
        if !missing_hosts.is_empty() {
            let details = summarize_failures(&missing_hosts, &probes);
            return Err(SniProbeFailure {
                reason: format!(
                    "SNI probe failed closed: no verified TLS route for {} ({details})",
                    missing_hosts.join(", ")
                ),
                probes,
            });
        }
    }

    let avg_latency_ms = total_latency_ms / (required_hosts.len().max(1) as u64);
    let route = SniRoute { mappings: chosen };
    Ok(SniSelection {
        route,
        avg_latency_ms,
        probes,
    })
}

async fn run_probe_batch(
    pairs: &[(String, IpAddr)],
    options: &ProbeOptions,
) -> Vec<HostProbeOutcome> {
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_PROBES));
    let mut handles = Vec::with_capacity(pairs.len());
    for (host, ip) in pairs {
        let host = host.clone();
        let ip = *ip;
        let opts = options.clone();
        let sem = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            probe_single_host(&host, ip, &opts).await
        }));
    }

    let mut outcomes = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(outcome) = handle.await {
            outcomes.push(outcome);
        }
    }
    outcomes
}

async fn probe_single_host(host: &str, ip: IpAddr, options: &ProbeOptions) -> HostProbeOutcome {
    let port = options.target_port();
    let started = Instant::now();
    let mut builder = crate::http::plain_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(options.timeout)
        .timeout(options.timeout)
        .resolve(host, SocketAddr::new(ip, port));

    if let Some(cert) = &options.extra_root_cert {
        // Test-only custom CA root; standard certificate & hostname verification remains enabled.
        builder = builder.tls_certs_only([cert.clone()]);
    }

    let client = match builder.build() {
        Ok(client) => client,
        Err(error) => {
            return HostProbeOutcome {
                host: host.to_owned(),
                ip,
                latency_ms: started.elapsed().as_millis() as u64,
                status_code: None,
                ok: false,
                error: Some(format!(
                    "failed to build TLS probe client: {}",
                    error.without_url()
                )),
            };
        }
    };

    let url = probe_url_for_host(host, port);
    // Strictly token-free probe: no Authorization, Cookie, Client ID, or user headers.
    let request = if host == "apresolve.spotify.com" {
        client.get(&url)
    } else {
        client.head(&url)
    };
    match request.send().await {
        Ok(mut response) => {
            let status = response.status();
            if !is_acceptable_probe_status(host, status) {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok());
                let error = classify_rejected_status(status, location);
                return HostProbeOutcome {
                    host: host.to_owned(),
                    ip,
                    latency_ms: started.elapsed().as_millis() as u64,
                    status_code: Some(status.as_u16()),
                    ok: false,
                    error: Some(error),
                };
            }
            if host == "apresolve.spotify.com" {
                match read_apresolve_body_limited(&mut response).await {
                    Ok(body) => {
                        if let Err(reason) = validate_apresolve_body(&body) {
                            return HostProbeOutcome {
                                host: host.to_owned(),
                                ip,
                                latency_ms: started.elapsed().as_millis() as u64,
                                status_code: Some(status.as_u16()),
                                ok: false,
                                error: Some(reason),
                            };
                        }
                    }
                    Err(reason) => {
                        return HostProbeOutcome {
                            host: host.to_owned(),
                            ip,
                            latency_ms: started.elapsed().as_millis() as u64,
                            status_code: Some(status.as_u16()),
                            ok: false,
                            error: Some(reason),
                        };
                    }
                }
            }
            HostProbeOutcome {
                host: host.to_owned(),
                ip,
                latency_ms: started.elapsed().as_millis() as u64,
                status_code: Some(status.as_u16()),
                ok: true,
                error: None,
            }
        }
        Err(error) => HostProbeOutcome {
            host: host.to_owned(),
            ip,
            latency_ms: started.elapsed().as_millis() as u64,
            status_code: None,
            ok: false,
            error: Some(classify_probe_error(error)),
        },
    }
}

async fn read_apresolve_body_limited(response: &mut reqwest::Response) -> Result<Vec<u8>, String> {
    if let Some(len) = response.content_length()
        && len > MAX_APRESOLVE_BODY_BYTES as u64
    {
        return Err(format!(
            "apresolve response exceeded {MAX_APRESOLVE_BODY_BYTES} byte limit"
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("failed to read apresolve response: {}", error.without_url()))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_APRESOLVE_BODY_BYTES {
            return Err(format!(
                "apresolve response exceeded {MAX_APRESOLVE_BODY_BYTES} byte limit"
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn validate_apresolve_body(body: &[u8]) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_slice(body)
        .map_err(|_| "apresolve response was not valid JSON".to_owned())?;
    if value
        .as_object()
        .is_some_and(|obj| obj.contains_key("accesspoint"))
    {
        Ok(())
    } else {
        Err("apresolve JSON missing 'accesspoint' field".to_owned())
    }
}

fn classify_rejected_status(status: StatusCode, location: Option<&str>) -> String {
    if status.is_redirection()
        && let Some(raw_location) = location
    {
        let clean: String = raw_location
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect();
        if clean.to_ascii_lowercase().contains("why-not-available") {
            return format!("geo-blocked redirect to {clean}");
        }
        return format!(
            "rejected HTTP status {} (redirect to {clean})",
            status.as_u16()
        );
    }
    format!("rejected HTTP status {}", status.as_u16())
}

/// Unauthenticated probes must distinguish missing credentials from regional denials.
fn is_acceptable_probe_status(host: &str, status: StatusCode) -> bool {
    match host {
        "accounts.spotify.com" => status == StatusCode::OK,
        "apresolve.spotify.com" => status == StatusCode::OK,
        "api.spotify.com" => status.is_success() || status == StatusCode::UNAUTHORIZED,
        _ => status.is_success() || matches!(status.as_u16(), 401 | 404 | 405),
    }
}

fn classify_probe_error(error: reqwest::Error) -> String {
    let is_timeout = error.is_timeout();
    let is_connect = error.is_connect();
    let clean = error.without_url().to_string();
    if is_timeout {
        return "connection or TLS handshake timed out".into();
    }
    if is_connect {
        return format!("connect/TLS failed: {clean}");
    }
    clean
}

fn summarize_failures(missing_hosts: &[String], probes: &[HostProbeOutcome]) -> String {
    let mut parts = Vec::new();
    for host in missing_hosts {
        let host_failures: Vec<String> = probes
            .iter()
            .filter(|p| p.host == *host && !p.ok)
            .take(3)
            .map(|p| {
                format!(
                    "{}: {}",
                    p.ip,
                    p.error.as_deref().unwrap_or("probe failed")
                )
            })
            .collect();
        if !host_failures.is_empty() {
            parts.push(format!("{host} -> [{}]", host_failures.join("; ")));
        }
    }
    if parts.is_empty() {
        "no candidate succeeded".into()
    } else {
        parts.join(" | ")
    }
}

/// Formats a CLI report for `--sni-check` (zero secrets).
pub fn format_check_report(result: &Result<SniSelection, SniProbeFailure>) -> String {
    let mut out = String::new();
    match result {
        Ok(selection) => {
            out.push_str(&format!(
                "SNI route verified (avg {} ms): {}\n",
                selection.avg_latency_ms,
                selection.route.summary()
            ));
            for (host, addr) in selection.route.mappings() {
                out.push_str(&format!("  resolve {host}:{} -> {}\n", addr.port(), addr.ip()));
            }
            out.push_str("Probe details (token-free, standard TLS verification):\n");
            for probe in &selection.probes {
                let status = if probe.ok {
                    format!(
                        "OK (HTTP {}, {} ms)",
                        probe.status_code.unwrap_or(0),
                        probe.latency_ms
                    )
                } else {
                    format!(
                        "FAIL ({}, {} ms)",
                        probe.error.as_deref().unwrap_or("error"),
                        probe.latency_ms
                    )
                };
                out.push_str(&format!("  {} @ {} -> {status}\n", probe.host, probe.ip));
            }
        }
        Err(failure) => {
            out.push_str(&format!("SNI check FAILED (fail-closed): {}\n", failure.reason));
            for probe in &failure.probes {
                let status = if probe.ok {
                    format!(
                        "OK (HTTP {}, {} ms)",
                        probe.status_code.unwrap_or(0),
                        probe.latency_ms
                    )
                } else {
                    format!(
                        "FAIL ({}, {} ms)",
                        probe.error.as_deref().unwrap_or("error"),
                        probe.latency_ms
                    )
                };
                out.push_str(&format!("  {} @ {} -> {status}\n", probe.host, probe.ip));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn sni_rejects_blocked_or_retired_api_routes() {
        for code in [200, 204, 401] {
            assert!(super::is_acceptable_probe_status(
                "api.spotify.com",
                reqwest::StatusCode::from_u16(code).unwrap()
            ));
        }
        for code in [301, 302, 403, 404, 407, 410, 429, 451, 503] {
            assert!(!super::is_acceptable_probe_status(
                "api.spotify.com",
                reqwest::StatusCode::from_u16(code).unwrap()
            ));
        }
    }

    #[test]
    fn accounts_probe_accepts_only_200_and_diagnoses_geoblock_redirect() {
        assert!(super::is_acceptable_probe_status(
            "accounts.spotify.com",
            reqwest::StatusCode::OK
        ));
        for code in [204, 301, 302, 307, 400, 401, 403, 405, 451, 500, 503] {
            assert!(
                !super::is_acceptable_probe_status(
                    "accounts.spotify.com",
                    reqwest::StatusCode::from_u16(code).unwrap()
                ),
                "accounts.spotify.com must reject HTTP {code}"
            );
        }
        let geo = super::classify_rejected_status(
            reqwest::StatusCode::MOVED_PERMANENTLY,
            Some("https://www.spotify.com/int/why-not-available/"),
        );
        assert!(
            geo.starts_with("geo-blocked redirect to "),
            "unexpected geo-block message: {geo}"
        );
        assert!(geo.contains("why-not-available"));

        let other_redir = super::classify_rejected_status(
            reqwest::StatusCode::FOUND,
            Some("https://example.com/other"),
        );
        assert!(other_redir.contains("302"));
        assert!(other_redir.contains("https://example.com/other"));
    }

    #[test]
    fn apresolve_probe_requires_200_and_valid_accesspoint_json() {
        assert!(super::is_acceptable_probe_status(
            "apresolve.spotify.com",
            reqwest::StatusCode::OK
        ));
        for code in [204, 301, 302, 401, 403, 404, 405, 451, 503] {
            assert!(!super::is_acceptable_probe_status(
                "apresolve.spotify.com",
                reqwest::StatusCode::from_u16(code).unwrap()
            ));
        }
        assert!(super::validate_apresolve_body(br#"{"accesspoint":["ap-gew1.spotify.com:4070"]}"#).is_ok());
        assert!(super::validate_apresolve_body(br#"{"spclient":[]}"#).is_err());
        assert!(super::validate_apresolve_body(b"not json").is_err());
        assert!(super::validate_apresolve_body(b"[]").is_err());
    }

    #[test]
    fn rejects_disallowed_ipv4_mapped_ipv6_addresses() {
        for bad in [
            "::ffff:0.0.0.0",
            "::ffff:169.254.169.254",
            "::ffff:169.254.1.2",
            "::ffff:224.0.0.1",
            "::ffff:255.255.255.255",
        ] {
            assert!(
                validate_candidate_ip(bad).is_err(),
                "expected IPv4-mapped IPv6 {bad} to be rejected"
            );
        }
        assert!(validate_candidate_ip("::ffff:203.0.113.10").is_ok());
    }

    use super::*;

    #[test]
    fn allowlist_accepts_exact_spotify_hosts_and_rejects_others() {
        for host in ALLOWED_SPOTIFY_HOSTS {
            assert!(is_allowed_spotify_host(host));
            assert_eq!(validate_spotify_host(&host.to_uppercase()).unwrap(), host);
        }
        for bad in [
            "example.com",
            "api.github.com",
            "lrclib.net",
            "i.scdn.co",
            "open.spotify.com",
            "*.spotify.com",
            "api.spotify.com.evil.test",
            "evil-api.spotify.com",
            "spotify.com",
            "127.0.0.1",
            "",
        ] {
            assert!(!is_allowed_spotify_host(bad), "should reject {bad}");
            assert!(validate_spotify_host(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn parser_supports_shared_ips_and_per_host_mappings_and_rejects_bad_inputs() {
        let spec = SniSpec::parse_text(
            "# comment\n203.0.113.10, 203.0.113.11\napi.spotify.com=203.0.113.20\naccounts.spotify.com:443=203.0.113.21\n",
            &[],
        )
        .unwrap();
        assert_eq!(
            spec.required_hosts(),
            vec![
                "api.spotify.com",
                "accounts.spotify.com",
                "spclient.wg.spotify.com"
            ]
        );
        assert_eq!(
            spec.candidates_for("api.spotify.com"),
            vec![
                "203.0.113.20".parse::<IpAddr>().unwrap(),
                "203.0.113.10".parse::<IpAddr>().unwrap(),
                "203.0.113.11".parse::<IpAddr>().unwrap(),
            ]
        );

        // Non-Spotify hostname rejected
        assert!(SniSpec::parse_text("example.com=203.0.113.10", &[]).is_err());
        // Non-443 port rejected
        assert!(SniSpec::parse_text("api.spotify.com:8443=203.0.113.10", &[]).is_err());
        // Unspecified / multicast / broadcast / link-local IPs rejected
        assert!(SniSpec::parse_text("0.0.0.0", &[]).is_err());
        assert!(SniSpec::parse_text("::", &[]).is_err());
        assert!(SniSpec::parse_text("224.0.0.1", &[]).is_err());
        assert!(SniSpec::parse_text("255.255.255.255", &[]).is_err());
        assert!(SniSpec::parse_text("169.254.169.254", &[]).is_err());
        assert!(SniSpec::parse_text("fe80::1", &[]).is_err());
    }

    #[test]
    fn route_resolves_only_exact_mapped_hosts_on_tls_port() {
        let ip: IpAddr = "203.0.113.42".parse().unwrap();
        let route = SniRoute::from_host_ips([
            ("api.spotify.com".into(), ip),
            ("spclient.wg.spotify.com".into(), ip),
        ])
        .unwrap();
        assert_eq!(
            route.resolve_host("API.SPOTIFY.COM", 443),
            Some(SocketAddr::new(ip, 443))
        );
        assert_eq!(route.resolve_host("api.spotify.com", 80), None);
        assert_eq!(route.resolve_host("accounts.spotify.com", 443), None);
        assert_eq!(route.resolve_host("example.com", 443), None);
    }
}
