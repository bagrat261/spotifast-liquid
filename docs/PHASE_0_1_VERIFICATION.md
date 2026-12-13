# Phase 0.1 Verification & Pre-Phase-0.2 Audit

Before building Phase 0.2 capabilities on top of `f862ace` (tagged locally as `phase-0.1-final`, with its compiled release binary preserved at `../baseline-bin/spotifast-phase-0.1-demo.exe`), we conducted a full source-level and test-level audit of the Phase 0.1 runtime.

---

## 1. Verified Baseline State (`f862ace`)

| Area | Verification Result | Notes |
| --- | --- | --- |
| **Git & Upstream Hygiene** | PASS | `main` untouched at `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17` (`v0.18.0`); all 6 Phase 0.1 commits clean on `exp/phase-0.1-spicetify-compat`; `.github/scripts/check-{dependency-sources,new-settings,review-evidence}.py` all exit `0`. |
| **Compatibility Test Suite** | PASS | `tests/spicetify_compat_regression.rs` 7/7 passed (`0.09 s`), verifying exact SHA-256 hashes of 8 unmodified MIT fixtures + 4 external official `spicetify/cli` extensions; full `--lib` suite 1,949 passed (1 pre-existing sandbox Explorer COM `E_NOTIMPL` failure in `thumbbar::win::tests`). |
| **Thread Safety** | PASS | `spotifast-ext-host` owns all `rquickjs::Runtime` / `Context` instances on a single worker thread; `egui` thread never executes JS and reads immutable `Arc<ExtensionUiSnapshot>` via `RwLock::read()`. |
| **License Compliance** | PASS | Spotifast MIT `LICENSE` preserved; `rquickjs` (`0.15`, MIT); all 8 Phase 0.1 fixtures in `tests/fixtures/spicetify_extensions/` verified MIT with verbatim notices and SHA-256 digests in `THIRD_PARTY_NOTICES.md`. |
| **Extension Isolation & Resource Limits** | **ISSUES FOUND & FIXED** | See Findings 1–4 below. |
| **Timer Scheduling** | **ISSUES FOUND & FIXED** | See Finding 2 below + adaptive DOM-poll scheduling in Milestone 2.4. |
| **Memory Measurement Methodology** | **IMPROVEMENTS PLANNED** | QuickJS `Runtime::memory_usage().malloc_size` accurately tracks C-heap per extension (`~505.6 KiB` avg), but Phase 0.1 OS benchmarks measured single-process RAM only and reported median without p95 or long-running soak drift; upgraded in Milestone 2.6. |

---

## 2. Concrete Issues Discovered in Phase 0.1 & Fixed Immediately

### Finding 1 — Cross-Extension `LocalStorage` Isolation Gap (`src/extensions/storage.rs`)
- **Issue**: `LocalStorageService` stored a single flat `entries: BTreeMap<String, String>` keyed only by `key` (`owners` tracked `ext_id` solely for quota math). Calling `get(key)`, `remove(key)`, or `keys()` from Extension B could read, enumerate, overwrite, or delete Extension A's keys.
- **Fix**: Partitioned `PersistedStorage` strictly by extension ID (`namespaces: BTreeMap<String, BTreeMap<String, String>>`), adding automatic migration from legacy Phase 0.1 `(entries, owners)` files on load. Every storage bridge function (`__sf_storage_get`, `__sf_storage_set`, `__sf_storage_remove`, `__sf_storage_clear`, `__sf_storage_keys`) now binds strictly to `s.ext_id`. Verified by new unit tests `local_storage_persists_enforces_quota_and_isolates_extensions` and `legacy_phase_0_1_storage_migrates_into_isolated_namespaces`.

### Finding 2 — Artificial `250 ms` Worker Wakeup When Idle (`src/extensions/host.rs`)
- **Issue**: `run_host_loop` used `earliest_timer(&extensions).unwrap_or(250 ms).min(250 ms)`, causing `spotifast-ext-host` to wake up 4 times per second even when zero timers were scheduled across all extensions.
- **Fix**: When `earliest_timer(&extensions)` is `None`, the worker now blocks indefinitely on `cmd_rx.recv()` (`0` wakeups/sec). When `Some(deadline)` exists, it sleeps for the exact remaining duration until the next timer without an artificial `250 ms` ceiling.

### Finding 3 — Unbounded Microtask / Promise Chaining & Event Floods (`src/extensions/host.rs`, `bootstrap.js`)
- **Issue**: Infinite Promise loops (`Promise.resolve().then(function f(){ Promise.resolve().then(f); })`) relied only on the `50 ms` eval interrupt, and a single extension turn could enqueue unlimited `ExtensionHostEvent` messages into `event_tx`.
- **Fix**: Added `max_microtask_exec` (`25 ms`), `max_microtasks_per_turn` (`4,096` via Rust-counted `host.countMicrotask()` hook wrapping `Promise.prototype.then` and `queueMicrotask`), `max_events_per_turn` (`128`), and `max_in_flight_requests_per_ext` (`8`) to `ResourceLimits`.

### Finding 4 — Host Dispatch Bridge Mutability (`src/extensions/bootstrap.js`)
- **Issue**: While `global.__sf_*` bindings were already deleted from `globalThis` at bootstrap time, properties on `globalThis.__spotifast_dispatch__` and `Spicetify.Platform.AuthorizationAPI` were not frozen (`Object.freeze`), allowing a hostile script to overwrite dispatch callbacks or trap methods.
- **Fix**: Applied `Object.freeze(...)` to both `__spotifast_dispatch__` and `Spicetify.Platform.AuthorizationAPI`.
