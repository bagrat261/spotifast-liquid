# Phase 0.4 Security & License Audit — Spotifast Real-World Usability Update

- **Date**: 2026-12-14
- **Branch**: `exp/phase-0.4-real-world-usability` (preserving `main` @ `f2c2d40a`, `phase-0.1-final` @ `f862ace`, `phase-0.2-final` @ `c7cabe8`, `phase-0.3-final` @ `978e199`)
- **Automated Security Verification**:
  - [`tests/phase_0_4_usability_and_security.rs`](../tests/phase_0_4_usability_and_security.rs) — **5/5 passing** (`0.06 s`)
  - [`tests/spicetify_security_adversarial.rs`](../tests/spicetify_security_adversarial.rs) — **9/9 passing** (`0.39 s`)
  - [`tests/phase_0_3_lyrics_and_themes.rs`](../tests/phase_0_3_lyrics_and_themes.rs) — **8/8 passing** (`0.08 s`)

---

## 1. Phase 0.4 Security Controls Audited & Verified

### 1.1 Unified Automatic Lyrics Provider Boundary (`src/lyrics_engine/providers.rs`)
- **Strict Spotify Credential Isolation**: Third-party lyrics lookups (LRCLIB and optional user-configured custom LRCLIB servers) execute through a dedicated, token-free HTTP client (`build_lyrics_http_client()` built on `crate::http::plain_builder()` using Spotifast's `rustls` ring crypto provider). Verified by live local HTTP server capture in `tests/phase_0_4_usability_and_security.rs`: **zero** `Authorization` headers, `Cookie` headers, or Spotify tokens are ever transmitted to external lyrics providers, and only the polite descriptive `User-Agent: Spotifast/<version> (https://spotifast.rocks)` is sent.
- **Custom Provider SSRF Protection**: `validate_custom_lrclib_url()` enforces `https://`-only endpoints, blocks `localhost`, `.local`, `spotify.com`, RFC1918 private IPv4, loopback, link-local, CGNAT, and private/link-local/IPv4-mapped IPv6 addresses.
- **Response Size & Rate-Limit Caps**: Hard `512 KiB` body cap, `6 s` timeout, bounded `Retry-After` (`<= 3 s`), and immediate `AbortHandle` cancellation on track change.
- **Negative-Cache Poisoning Defense**: Clean 404 misses write bounded `24 h` negative cache entries to avoid redundant requests, while transient HTTP `5xx` / network errors are **never** negatively cached.
- **Honest Synchronization Precision**: Line-only sources (`TimingPrecision::Line`) never synthesize or fabricate word timestamps.

### 1.2 Native Extension & Theme Marketplace Security (`src/extensions/marketplace.rs`)
Every Marketplace operation enforces defense-in-depth without weakening the QuickJS sandbox (`8 MiB` heap, `512 KiB` stack, `50 ms` interrupt watchdog, `DenyByDefault` networking, isolated `LocalStorage`):

| Threat Vector | Defense Implemented | Automated Verification |
|---|---|---|
| **Unapproved Remote Code Execution** | `stage_extension_for_approval()` inspects UTF-8 JS, APIs, external hosts, React usage, and SHA-256 strictly in memory. Zero files are written to `extensions_dir` and zero QuickJS contexts are started until the user clicks **Approve & Install** / **Approve & Update**. | `marketplace_security_manifest_integrity_zip_slip_pinning_and_rollback` asserts `!ext_dir.exists()` after staging. |
| **Tampered / Corrupted Downloads** | `verify_sha256()` validates 64-char hex digests strictly before staging AND re-verifies right before writing to disk (`security:integrity-mismatch`). Rollback also re-verifies backup SHA-256 before restoring. | Verified tampered payload rejected with `security:integrity-mismatch`. |
| **Path Traversal in `manifest.json` & Filenames** | `sanitize_relpath()` blocks `..`, leading `/`/`\`, Windows drive letters (`C:`), UNC paths, colons, NUL bytes, and control characters; canonical parent check ensures destination never escapes `extensions_dir`. | Verified 6 traversal payloads + malicious `manifest.json` rejected (`security:path-traversal`). |
| **Zip-Slip & Symbolic Links in `.zip` Bundles** | `safe_extract_zip_entries()` rejects any `../`/absolute entry via `sanitize_relpath()` and explicitly rejects Unix symlinks (`mode & 0o170000 == 0o120000` -> `security:zip-symlink`). | Verified in-memory `../escape.js` ZIP rejected (`security:path-traversal`). |
| **ZIP Decompression Bombs** | `safe_extract_zip_entries()` caps entry count (`<= 64`) and reads via `.take(remaining + 1)` against a strict `4 MiB` cumulative uncompressed budget (immune to forged ZIP headers). | Verified 5 MiB deflated bomb blocked cleanly (`security:zip-bomb`). |
| **SSRF & Redirect Hijacking on Downloads** | `validate_marketplace_https_url()` + `fetch_marketplace_https_bytes()` enforce HTTPS port 443, reject credentials in URLs, validate DNS via `resolve_and_validate_ssrf()`, pin resolved `SocketAddr`s via `build_pinned_hop_client()` (`.no_proxy()` + full `rustls` TLS verification), and validate every redirect hop (`<= 3`). | Verified 8 malicious URLs (`http://`, `file://`, `127.0.0.1`, `localhost`, `[::1]`, `169.254.169.254`, `user:pass@`, `:8443`) blocked. |
| **Unauthorized / Unwanted Updates** | Version pinning (`pinned: true` in `marketplace_state.json`) blocks updates at both UI and commit layers (`commit_approved_extension` returns error); every update still goes through explicit user approval and saves a SHA-256-verified backup for 1-click rollback. | Verified pinned update rejected, unpinned update backed up, rollback restored exact `v1.0.0` bytes. |
| **Safe Mode Bypass** | Installing or rolling back a package while Safe Mode is active writes safely to disk and triggers reload while `ExtensionHost` refuses to execute any JS until the user exits Safe Mode. | `marketplace_approved_extension_executes_in_quickjs_and_respects_safe_mode` verifies Safe Mode blocks execution while normal mode runs approved JS cleanly. |

---

## 2. Phase 0.4 License & Dependency Compliance Audit

### 2.1 Zero New Cargo Crates Added
Phase 0.4 added **zero** new external crates to `Cargo.toml` — reusing Spotifast's existing audited dependencies (`zip = "9.1.3"` MIT, `sha2 = "0.10"` MIT/Apache-2.0, `reqwest = "0.13"` MIT/Apache-2.0, `rustls` + `ring` MIT/Apache-2.0/ISC, `rfd = "0.17.2"` MIT, `rquickjs = "0.15"` MIT, `egui`/`egui_glow` MIT/Apache-2.0). All upstream CI source checks (`.github/scripts/check-dependency-sources.py`) continue to pass.

### 2.2 Clean-Room MIT Separation (Zero AGPL-3.0 / LGPL-2.1 Contamination)
- **Built-in Marketplace starter extensions & themes** (`Now Playing Toast`, `Quick Seek Controls`, `Queue Summary Badge`, `Liquid Glass OLED`, `Midnight Emerald`, `Nordic Slate`, `Aurora Violet`, `Daylight Frost`) are 100% clean-room MIT authored specifically for Spotifast.
- **Zero AGPL-3.0 or LGPL-2.1 source code** is compiled into or embedded inside `spotifast.exe`.
  - Upstream AGPL-3.0 projects (`Liquid-Lyrics`, `Spicy Lyrics`, `Liquify`) appear in the Marketplace strictly as transparent metadata entries marked **`Native Equivalent`**, pointing the user to Spotifast's built-in clean-room MIT implementations without bundling or downloading any AGPL source.
  - Upstream MIT and LGPL-2.1 extensions (`playNext`, `wikify`, `volumePercentage`, `queueTime`, `autoSkipExplicit`, `trashbin`, etc.) are referenced only by metadata and HTTPS download URL; if a user chooses to fetch one at runtime, they explicitly inspect its SPDX license and SHA-256 and install it as an independent user script in their local extensions folder.
- **Lyrics Editor & Demo Assets**: All test and demo lyrics are original synthetic text authored specifically for this repository. User edits are stored strictly locally in `<state_dir>/lyrics_overrides/` without modifying or redistributing provider databases.
- **Portable Package Redistribution Notice**: The Windows x64 portable package (`spotifast-portable-v0.4-win64/`) bundles `LICENSE` (MIT) and `THIRD_PARTY_NOTICES.md` and remains an **internal experimental testing build — NOT for public release prior to formal Spotify Developer Terms & licensing review**.
