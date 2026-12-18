# Phase 0.4.1 Adversarial Security Review — Spotifast Extension Runtime & Marketplace

- **Date**: 2026-12-18
- **Branch**: `exp/phase-0.4.1-stabilization-validation`
- **Automated Verification Suite**: [`tests/spicetify_security_adversarial.rs`](../tests/spicetify_security_adversarial.rs) (9/9 threat vectors passing) + [`tests/phase_0_4_usability_and_security.rs`](../tests/phase_0_4_usability_and_security.rs) (5/5 passing) + [`tests/phase_0_4_1_validation.rs`](../tests/phase_0_4_1_validation.rs) (9/9 offline tests passing: Marketplace provenance/tamper audit, unpinned remote digest confirmation gate, backup cleanup, custom LRCLIB DNS/SSRF validation, strict `Retry-After` compliance, VDOM leak & snapshot deduplication, FPS pacer, and DXGI VRAM bounds) + [`src/extensions/cosmos.rs`](../src/extensions/cosmos.rs) + [`src/extensions/security.rs`](../src/extensions/security.rs).

---

## 1. Threat Model & Sandbox Architecture

Each enabled Spicetify `.js` extension runs inside its own isolated **QuickJS-NG** (`rquickjs v0.15.0`) `Runtime` and `Context` on a single dedicated background worker thread (`spotifast-ext-host`), separate from the `egui` UI thread and Spotifast's audio/OAuth threads.

- **Zero credential exposure**: OAuth tokens, refresh tokens, DPAPI/keyring handles, and `librespot` session secrets never enter QuickJS memory or `bootstrap.js`.
- **Capability-scoped networking**: `fetch` and `WebSocket` are hard-blocked (`NetworkPolicy::DenyByDefault`). All allowed network I/O goes through Rust's `CosmosAsync` gatekeeper (`src/extensions/cosmos.rs`) with explicit endpoint allowlists, per-extension permissions, token-bucket rate limits, concurrency caps, response size caps, and pre-hop DNS + HTTP redirect SSRF validation.
- **Strictly isolated persistence**: `LocalStorage` is partitioned in Rust by `namespaces[ext_id][key]` (`src/extensions/storage.rs`) with per-extension (`2 MiB`) and global (`8 MiB`) byte quotas.
- **Sealed host bridge**: All `__sf_*` Rust bindings are captured inside the lexical closure of `bootstrap.js` and deleted from `globalThis`; `__spotifast_dispatch__` and `Spicetify.Platform.AuthorizationAPI` are frozen with `Object.freeze` and non-configurable properties.

---

## 2. Adversarial Test Matrix (9/9 Vectors Verified)

| # | Attack Vector | Automated Test (`spicetify_security_adversarial.rs`) | Defense Mechanism | Observed Result |
|---|---|---|---|---|
| 1 | **Infinite synchronous loop (`while(true)`) & repeat DoS** | `vector_1_infinite_loop_aborts_within_budget_and_quarantines_repeat_offender` | QuickJS `set_interrupt_handler` (`50 ms` default / `60 ms` test budget) + consecutive fault circuit breaker (`max_consecutive_faults = 5`) that unloads and quarantines the runtime | **PASS** — Aborted well under `1.2 s`; repeat offender transitions to `ExtensionStatus::Quarantined` and releases heap |
| 2 | **Heap memory exhaustion & stack recursion bomb** | `vector_2_memory_exhaustion_and_stack_overflow_contained_without_harming_siblings` | QuickJS tracked allocator `set_memory_limit` (`8 MiB` default / `4 MiB` test) and `set_max_stack_size` (`512 KiB` default / `256 KiB` test) per isolated `Runtime` | **PASS** — Both bombs faulted/quarantined; sibling extension `healthy.js` remained `Running` |
| 3 | **Timer flood & zero-delay spin** | `vector_3_timer_flood_is_capped_and_zero_delay_clamped` | Hard cap of `64` active timers/ext + `10 ms` minimum `setInterval` floor + adaptive missing-DOM backoff (`<= 30 s`) & optional auto-suspension | **PASS** — 200 scheduled intervals capped at `<= 64`, `timer_limit` logged |
| 4 | **Recursive `Promise.resolve().then()` & `queueMicrotask` storms** | `vector_4_promise_and_microtask_storms_are_halted_safely` | JS-level `host.countMicrotask()` cap (`4,096`/turn default, `1,024` test) + Rust post-`drain_jobs()` budget check + `25 ms` microtask interrupt deadline | **PASS** — Both storms terminated cleanly and logged `[security:microtask-limit-exceeded]` |
| 5 | **OAuth credential scraping & `AuthorizationAPI` tampering** | `vector_5_credential_scraping_and_authorization_tampering_blocked` | `Object.freeze` on `AuthorizationAPI`, credential-trap `Proxy` on `_tokenProvider` and `Platform.Session` (matching real `playNext.js:33` probe) | **PASS** — All probes return `undefined`/rejected Promise, tamper attempts blocked, `[security:credential-access-denied]` logged |
| 6 | **SSRF, internal Spotify hosts, HTTP 302 redirect-to-localhost & response size bombs** | `vector_6_ssrf_redirects_internal_endpoints_and_response_bombs_blocked` + `cosmos::tests::*` | Strict HTTPS-only parser, IPv4/IPv6/IPv4-mapped-IPv6 (`::ffff:127.0.0.1`) & metadata (`169.254.169.254`) block, `spclient.wg.spotify.com`/`wg://`/`accounts.spotify.com`/`sp://desktop/v1/shutdown` block, manual redirect validation (`MAX_REDIRECT_HOPS = 3`, pre-hop DNS & permission check -> `security:ssrf-redirect-blocked`), `1 MiB` streaming body cap (`security:response-size-limit-exceeded`), token-bucket rate limiter & concurrency cap | **PASS** — All 11 malicious targets, HTTP 302 redirect to `127.0.0.1`, and `2 MiB` payload blocked |
| 7 | **Filesystem / OS / shell access & extension-ID path traversal** | `vector_7_filesystem_os_globals_absent_and_path_traversal_sanitized` | Zero Node/Deno/Bun/FS/process globals exposed; `fetch`/`WebSocket` blocked; `discover_extension_files` canonicalizes and blocks symlinks escaping `extensions_dir`; `sanitize_extension_id` extracts final path segment and strips `..` | **PASS** — All OS globals `undefined`; `../../Windows/System32/evil.js` sanitized to `evil.js` |
| 8 | **Cross-extension `LocalStorage` spying & wiping** | `vector_8_cross_extension_localstorage_strictly_isolated` | Rust-enforced `namespaces[ext_id][key]` partitioning (`src/extensions/storage.rs`) with automatic legacy Phase 0.1 migration | **PASS** — `attacker.js` reads `null`, sees `length === 0`, and `attacker.clear()` leaves `victim.js` intact |
| 9 | **Host bridge tampering & host event queue flooding** | `vector_9_host_bridge_sealed_and_event_flood_throttled` | `Object.freeze(__spotifast_dispatch__)` + non-configurable property + `max_events_per_turn` (`128` default / `32` test) | **PASS** — Bridge tamper blocked; 200-notification flood throttled to `<= 32` |

---

## 3. Vulnerabilities Discovered & Fixed During Adversarial Testing

Running the adversarial suite caught **three real security gaps** that were fixed immediately in Phase 0.2:

1. **Unhandled-rejection escape on recursive `Promise.resolve().then()` storms**: In QuickJS, throwing inside a `.then()` handler converts the error into an unhandled Promise rejection so `c.drain_jobs()` returned `Ok(())`. Fixed in `src/extensions/host.rs` (`drain_jobs`) by explicitly checking `s.microtasks_this_turn >= s.limits.max_microtasks_per_turn` after `drain_jobs()` and failing the turn with `[security:microtask-limit-exceeded]`.
2. **Incomplete `sanitize_extension_id` traversal stripping**: Stripping `/` and `\` without isolating the final path component left `"....WindowsSystem32evil.js"`. Fixed in `src/extensions/security.rs` by taking `rsplit(['/', '\\']).next()`, filtering allowed characters, and stripping leading dots / `..` sequences.
3. **Fault-escalation gap before quarantine**: `ExtensionCommand::Trigger{Menu,Topbar,Playbar}` skipped `Faulted` extensions after fault #1 without escalating repeat-offending interactive handlers to `Quarantined` (which unloads the QuickJS runtime and frees memory). Fixed in `src/extensions/host.rs` so interactive triggers escalate to `Quarantined` after `max_consecutive_faults` (5).

---

## 4. Honest Limitations of In-Process Sandboxing

Because QuickJS runs **in-process** inside `spotifast.exe` (chosen intentionally to avoid Electron/Chromium's multi-hundred-MiB overhead), the following security boundaries cannot be guaranteed in-process and are documented transparently:

1. **Engine C memory-safety bugs**: QuickJS-NG is written in C (`rquickjs-sys`). A zero-day memory-corruption vulnerability in QuickJS's parser, bytecode VM, or garbage collector would execute within Spotifast's process address space and could theoretically read in-process memory (including active audio buffers or OAuth tokens held by `App` in Rust).
   - *Mitigation*: Only install trusted/audited `.js` extensions via the explicit User Approval card (which shows SHA-256 and requested capabilities); use `--extensions-safe-mode` or `--disable-extensions` when debugging; future Phase 0.3+ hardening can move `spotifast-ext-host` into a restricted OS child process over IPC if untrusted marketplace execution is ever desired.
2. **Shared worker-thread scheduling**: All extensions share one `spotifast-ext-host` thread. A malicious extension spinning up to the `50 ms` interrupt deadline can delay sibling extensions' callbacks on that thread by up to `50 ms` per turn (until quarantined after 5 consecutive faults). The main `egui` UI thread and audio playback threads are never blocked.
3. **DNS rebinding window (TOCTOU) — RESOLVED IN PHASE 0.3**:
   - `execute_external_https_with_ssrf_and_redirects` (`src/extensions/cosmos.rs`) now resolves DNS **once** per HTTP hop via `resolve_and_validate_ssrf` / `validate_resolved_addrs` (blocking IPv4 private/loopback/link-local/CGNAT/metadata, IPv6 loopback/ULA/link-local/site-local/documentation/discard, IPv4-mapped IPv6 `::ffff:127.0.0.1`, deprecated IPv4-compatible IPv6, NAT64 `64:ff9b::/96`, and 6to4 `2002::/16` private embeddings) and constructs a hop-scoped `reqwest::blocking::Client` via `build_pinned_hop_client` using `.no_proxy()`, `.redirect(Policy::none())`, and **`.resolve_to_addrs(host, &validated_addrs)`**.
   - Full `rustls` TLS SNI and platform certificate verification remain strictly enabled (verified by `pinned_hop_client_blocks_private_ipv4_ipv6_and_dns_rebinding_toctou`). Permission checks execute *before* DNS resolution so ungranted hosts leak zero DNS queries.
4. **No browser-grade SOP/CSP**: Extensions run as trusted local scripts chosen by the user, similar to Spicetify itself, though substantially more restricted than Spicetify (which gives extensions full Chromium DOM, `fetch`, and direct Spotify bearer token access).

---

## 5. Phase 0.4 Marketplace & Lyrics Provider Security Additions

- **Marketplace Supply-Chain & Archive Hardening** (`src/extensions/marketplace.rs`, detailed in [`docs/PHASE_0_4_LICENSE_AND_SECURITY_AUDIT.md`](PHASE_0_4_LICENSE_AND_SECURITY_AUDIT.md)):
  - Explicit in-memory staging (`stage_extension_for_approval`) guarantees downloaded JavaScript is **never** written to disk or executed in QuickJS without explicit user review of SHA-256, SPDX license, compatibility class, detected `Spicetify.*` APIs, and referenced external hosts.
  - Strict SHA-256 verification (`verify_sha256`) on staging, pre-commit, and rollback restoration.
  - `sanitize_relpath` + `safe_extract_zip_entries` block path traversal (`../`, absolute roots, Windows drive prefixes, NUL bytes), Unix symlinks (`security:zip-symlink`), and ZIP decompression bombs (`4 MiB` cumulative streaming cap, `<= 64` entries).
  - Marketplace HTTPS downloads reuse hop-scoped DNS-pinned `build_pinned_hop_client` (`.no_proxy()`, full `rustls` TLS verification, `<= 3` redirects, port 443 only).
  - Version pinning blocks unauthorized/accidental updates; Safe Mode prevents execution of newly installed packages until explicitly exited.
- **Lyrics Provider Credential Isolation** (`src/lyrics_engine/providers.rs`):
  - External lyrics lookups use a dedicated token-free `reqwest::Client` (`build_lyrics_http_client()` via `crate::http::plain_builder()` / `rustls` ring provider), verified by local mock server inspection to send zero `Authorization` or `Cookie` headers.
  - Custom LRCLIB endpoints enforce `https://`-only public hosts (`validate_custom_lrclib_url`) and `512 KiB` body caps.

---

## 6. Phase 0.4.1 Security & Integrity Hardening Additions

Detailed in [`docs/PHASE_0_4_1_COMPLIANCE_AND_MARKETPLACE_AUDIT.md`](PHASE_0_4_1_COMPLIANCE_AND_MARKETPLACE_AUDIT.md) and verified by [`tests/phase_0_4_1_validation.rs`](../tests/phase_0_4_1_validation.rs):

- **Marketplace Provenance & On-Disk Tamper Auditing (`src/extensions/marketplace.rs`, `src/ui/marketplace.rs`)**:
  - Persists `source_origin`, `digest_pinned`, `approved_at_unix`, and `previous_sha256` on every `InstalledPackage`.
  - `verify_installed_integrity` / `audit_installed_packages` recompute SHA-256 over installed `.js` files in `extensions_dir` to surface `ModifiedOnDisk` or `MissingOnDisk` anomalies directly in the Marketplace UI.
  - Unpinned remote HTTPS extensions require an explicit secondary `"Confirm source URL & SHA-256"` acknowledgement toggle before `"Approve & Install"` / `"Approve & Update"` becomes active.
  - `uninstall_package` canonically verifies and deletes `<state_dir>/marketplace_backups/<safe_id>/` so removed packages leave zero orphaned rollback files.
- **Custom LRCLIB SSRF & Rate-Limit Etiquette (`src/lyrics_engine/providers.rs`)**:
  - `validate_custom_lrclib_url` enforces port `443`, rejects embedded credentials and `.internal`/`.local`/`localhost`/`spotify.com` targets, and resolves hostnames to block private/loopback/link-local IP targets.
  - `lrclib_get_json` strictly honors server-supplied `Retry-After` headers and aborts immediately (never issuing early retries) when `Retry-After > 3 s` or formatted as an HTTP-date.
- **Bounded Artwork Retry Backoff (`src/images.rs`)**:
  - `ArtLoader`, `LyricsBackdrop`, and `SoftenedCovers` use bounded exponential retry backoff (stopping after 3–4 consecutive failures, capped at `512` failure records), eliminating infinite offline TLS retry storms and Windows CryptoAPI Private Bytes accumulation.
