# Phase 0.4.1 — Marketplace Security & Access/Licensing Compliance Audit

**Date:** 2026-12-18  
**Branch:** `exp/phase-0.4.1-stabilization-validation`  
**Scope:** Items 9 (Marketplace provenance, update integrity, permissions, rollback, extension isolation) and 10 (lyrics services & Spotify integration access/licensing compliance).

---

## 1. Native Marketplace Security & Integrity Review (Item 9)

Audited modules: [`src/extensions/marketplace.rs`](../src/extensions/marketplace.rs), [`src/ui/marketplace.rs`](../src/ui/marketplace.rs), [`src/app.rs`](../src/app.rs), [`src/extensions/host.rs`](../src/extensions/host.rs).

### 1.1 Provenance Tracking & Persistence
- **Phase 0.4 gap identified:** `InstalledPackage` persisted `version`, `sha256`, `author`, `license`, and `installed_at_unix`, but did not persist the exact download origin (`source_origin`), whether the digest had been verified against a pinned manifest hash (`digest_pinned`), the approval timestamp (`approved_at_unix`), or the previous version's SHA-256 (`previous_sha256`) across updates and rollbacks.
- **Phase 0.4.1 hardening applied:**
  - Extended `InstalledPackage` (with `#[serde(default)]` for backwards compatibility with Phase 0.4 `marketplace_state.json`) to persist `source_origin`, `digest_pinned`, `approved_at_unix`, and `previous_sha256`.
  - Added [`verify_installed_integrity`](../src/extensions/marketplace.rs) and [`audit_installed_packages`](../src/extensions/marketplace.rs) to recompute SHA-256 over the on-disk `.js` file in `extensions_dir` and detect out-of-band tampering (`PackageIntegrityStatus::ModifiedOnDisk`) or unexpected removal (`PackageIntegrityStatus::MissingOnDisk`).
  - Surfaced live integrity status (`SHA-256 Verified`, `On-Disk Verified`, `Modified On Disk!`, `Missing On Disk`) directly on installed Marketplace cards in [`src/ui/marketplace.rs`](../src/ui/marketplace.rs).

### 1.2 Update Integrity & Unpinned Remote Digest Gate
- **Phase 0.4 gap identified:** Upstream community repositories (e.g., raw GitHub `main` branches in Spicetify `manifest.json` files) rarely publish a pinned `expected_sha256`. While Phase 0.4 displayed the computed SHA-256 in the approval panel, the user could approve an unpinned remote HTTPS package with a single click without an explicit acknowledgement step.
- **Phase 0.4.1 hardening applied:**
  - Added `PendingMarketplaceApproval::unpinned_remote_digest()`.
  - When installing or updating a remote HTTPS package without a pinned `expected_sha256`, the Approval panel highlights an explicit warning and **disables** `"Approve & Install"` / `"Approve & Update"` until the user actively toggles `"Confirm source URL & SHA-256"`.
  - Staged bytes are re-hashed immediately prior to atomic disk commit (`commit_approved_extension`), and version-pinned packages (`pkg.pinned == true`) reject updates at both the UI layer and the backend commit function.
  - All remote Marketplace downloads continue to enforce HTTPS-only port 443, zero embedded credentials, DNS-rebinding TOCTOU IP pinning (`build_pinned_hop_client`), manual hop-by-hop redirect validation (`MAX_REDIRECT_HOPS = 3`), streaming size caps (`2 MiB` package / `512 KiB` manifest), and zip-slip / zip-symlink / zip-bomb protection (`4 MiB` / `64` entries).

### 1.3 Rollback & Uninstall Hygiene
- **Verified:** Before overwriting an installed extension during update, exact previous on-disk bytes are copied into `<state_dir>/marketplace_backups/<safe_id>/<unix>_<ver>.js` (bounded to the last 5 backups) along with its SHA-256.
- **Verified:** `rollback_installed_package` validates `sanitize_relpath` and strictly verifies `verify_sha256(&backup_bytes, &backup.sha256)` before writing atomically back to `extensions_dir`; tampered backups are rejected with `security:integrity-mismatch`.
- **Phase 0.4.1 hardening applied:** `uninstall_package` now also removes `<state_dir>/marketplace_backups/<safe_id>/` after canonical path containment verification (`canon_pkg.starts_with(&canon_root)`), preventing orphaned backup files from lingering after uninstallation.

### 1.4 Permission & Sandbox Isolation
- **Verified by automated test (`marketplace_flags_unpinned_remote_digest_and_preserves_sandbox_isolation`):**
  - Installing an extension through Marketplace **never** grants `ExternalHttps` or write permissions in `extensions.json`.
  - Installed Marketplace scripts run inside the exact same per-extension isolated QuickJS-NG runtime (`8 MiB` heap cap, `512 KiB` stack cap, `50 ms` sync deadline, `25 ms` / `4,096` microtask cap, `DenyByDefault` network policy, zero filesystem/shell access, zero Spotify OAuth token access) as manually loaded `.js` files.
  - Safe Mode (`--extensions-safe-mode` or the Marketplace header toggle) allows installing, updating, pinning, rolling back, and uninstalling packages with zero JavaScript execution.

---

## 2. Lyrics Services & Spotify Integration Compliance Audit (Item 10)

Audited modules: [`src/lyrics_engine/providers.rs`](../src/lyrics_engine/providers.rs), [`src/lyrics.rs`](../src/lyrics.rs), [`src/extensions/cosmos.rs`](../src/extensions/cosmos.rs), [`src/api/client.rs`](../src/api/client.rs), [`src/auth.rs`](../src/auth.rs).

### 2.1 Spotify Integration & Access Boundaries
- **User-controlled authentication only:** Spotifast performs OAuth PKCE / session authentication strictly when initiated by the user through Spotifast's own UI. No host Spotify credentials (`%APPDATA%\Spotify`, `%LOCALAPPDATA%\spicetify`) are ever read, copied, or modified.
- **Zero OAuth token exposure:**
  - Third-party lyrics clients (`build_lyrics_http_client`) use an isolated, token-free `reqwest::Client` (`crate::http::plain_builder()`) carrying zero Spotify headers or cookies.
  - JavaScript extensions cannot access `AuthorizationAPI._tokenProvider`, `getAccessToken()`, `Platform.Session.*token*`, or raw bearer headers; all attempts return `security:credential-access-denied`.
- **Development Mode & internal endpoint compliance:**
  - `CosmosAsync` explicitly blocks undocumented internal `sp://` / `wg://` / `spclient.wg.spotify.com` endpoints (except the local read-only queue snapshot `GET sp://player/v2/main/queue`).
  - Restricted Spotify Web API endpoints (`/v1/audio-features`, `/v1/audio-analysis`, `/v1/recommendations`) are never fabricated in production or demo mode and return explicit `403` diagnostics.
- **No DRM, subscription, or playback-restriction bypasses:** Spotifast relies exclusively on upstream `librespot` / authorized Spotify Connect playback and respects Spotify account entitlements.

### 2.2 Lyrics Providers Compliance (LRCLIB & Custom Endpoints)
- **Descriptive `User-Agent`:** All LRCLIB calls transmit `Spotifast/0.18.0 (https://spotifast.rocks)` per LRCLIB API etiquette.
- **Strict `Retry-After` compliance (hardened in Phase 0.4.1):**
  - **Gap fixed:** Phase 0.4's `lrclib_get_json` clamped `Retry-After` to `3 s` and retried early if the server requested a longer cooldown.
  - **Fix applied:** `lrclib_get_json` now **never shortens** a server-supplied `Retry-After` header. If `Retry-After > 3 s` (or is an unparsed HTTP-date), the client aborts immediately without issuing an early retry (verified by `lrclib_client_never_shortens_long_retry_after_header`).
- **Custom LRCLIB SSRF hardening (Phase 0.4.1):**
  - `validate_custom_lrclib_url` enforces `https://` on port `443`, blocks embedded credentials, rejects `localhost`, `.local`, `.internal`, `spotify.com`, private/loopback/link-local IP literals, and resolves hostnames to verify all target IPs are public before use.
- **Honest timing provenance:**
  - Spotifast never fabricates word-level timestamps from line-level LRC or plain lyrics. Live LRCLIB validation confirmed `TimingPrecision::Line` is reported honestly whenever LRCLIB provides `[mm:ss.xx]` records without Enhanced LRC `<mm:ss.xx>` tags.
- **Bounded caching & non-destructive edits:**
  - Positive cache TTL `30 days`, negative-result cache TTL `24 hours` (only for clean misses, never transient errors), bounded to `64` in-memory / `256` on-disk entries (`4 MiB` RAM / `16 MiB` disk).
  - User edits via the native Lyrics Sync Editor are stored locally under `<state_dir>/user_lyrics/` without overwriting upstream provider responses.

### 2.3 Clean-Room MIT Licensing Verification
- **Zero AGPL-3.0 or LGPL-2.1 source embedded in Spotifast binaries:**
  - Native Advanced Lyrics, Liquid Glass shaders, Theme Manager, Lyrics Sync Editor, and Marketplace are 100% clean-room MIT Rust code.
  - AGPL-3.0 upstream projects (`Liquid-Lyrics`, `Liquify`, `spicy-lyrics`) are listed in the Marketplace catalog strictly as `MarketplaceCompat::NativeEquivalent` links pointing to Spotifast's native clean-room equivalents.
  - LGPL-2.1 upstream Spicetify extensions are never embedded in the binary; they remain external user-approved downloads or test fixtures with preserved upstream licenses and SHA-256 manifests.
  - Zero new Cargo dependencies were added in Phase 0.4.1 (`Cargo.toml` unchanged).
