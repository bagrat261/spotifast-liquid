//! Phase 0.2 Adversarial Security Test Suite for the Spotifast Spicetify Extension Runtime.
//!
//! Actively attacks all 9 mandatory threat vectors against the isolated QuickJS host:
//! 1. Infinite synchronous loops (`while(true)`) & quarantine recovery
//! 2. Heap memory exhaustion & stack recursion bombs (plus sibling extension survival)
//! 3. Timer flooding & zero-delay interval clamping
//! 4. Recursive Promise / `queueMicrotask` storms
//! 5. OAuth credential scraping & `AuthorizationAPI` tampering
//! 6. SSRF, internal Spotify endpoints, DNS/IPv6-mapped bypasses, HTTP 302 redirect-to-localhost,
//!    1 MiB response size bombs, and rate/concurrency abuse
//! 7. Filesystem / OS / shell global absence & extension-ID path traversal rejection
//! 8. Cross-extension `LocalStorage` isolation (read, enumerate, overwrite, delete)
//! 9. Host bridge (`__spotifast_dispatch__`, `__sf_*`) sealing & malformed payload resilience

#![cfg(feature = "extensions")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use spotifast::extensions::cosmos::{CosmosMethod, MockCosmosTransport, MockRouteOutcome};
use spotifast::extensions::security::{
    ExtensionPermission, NetworkPolicy, ResourceLimits, sanitize_extension_id,
};
use spotifast::extensions::storage::LocalStorageService;
use spotifast::extensions::{
    ExtensionCommand, ExtensionConfig, ExtensionHostEvent, ExtensionManager, ExtensionStatus,
};

struct TempSecDir(PathBuf);
impl TempSecDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "spotifast-sec-test-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("extensions")).unwrap();
        Self(dir)
    }

    fn config(&self, mock: Option<std::sync::Arc<MockCosmosTransport>>) -> ExtensionConfig {
        ExtensionConfig {
            extensions_dir: self.0.join("extensions"),
            registry_config_path: self.0.join("extensions.json"),
            storage_path: self.0.join("extensions_storage.json"),
            locale: "en".into(),
            limits: ResourceLimits {
                max_memory_bytes: 4 * 1024 * 1024,
                max_stack_bytes: 256 * 1024,
                max_sync_exec: Duration::from_millis(60),
                max_microtask_exec: Duration::from_millis(25),
                max_microtasks_per_turn: 1024,
                max_events_per_turn: 32,
                ..Default::default()
            },
            network_policy: NetworkPolicy::DenyByDefault,
            safe_mode_override: false,
            cosmos_transport: mock.map(|m| m as std::sync::Arc<dyn spotifast::extensions::cosmos::CosmosTransport>),
        }
    }
}
impl Drop for TempSecDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn vector_1_infinite_loop_aborts_within_budget_and_quarantines_repeat_offender() {
    let dir = TempSecDir::new("inf-loop");
    let mgr = ExtensionManager::start(dir.config(None), None);

    let start = Instant::now();
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "spin.js".into(),
        source: "while (true) {}".into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));
    assert!(
        start.elapsed() < Duration::from_millis(1200),
        "infinite loop took too long: {:?}",
        start.elapsed()
    );

    let snap = mgr.snapshot();
    let spin = snap.extensions.iter().find(|e| e.id == "spin.js").unwrap();
    assert!(
        matches!(spin.status, ExtensionStatus::Faulted(_) | ExtensionStatus::Quarantined(_)),
        "spin.js should be Faulted/Quarantined, got {:?}",
        spin.status
    );

    // Repeat offending handler -> quarantined after max_consecutive_faults (5)
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "repeat-spin.js".into(),
        source: r#"
            new Spicetify.Menu.Item("Hang", false, () => { while (true) {} }).register();
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));
    let menu_id = mgr
        .snapshot()
        .menu_items
        .iter()
        .find(|m| m.ext_id == "repeat-spin.js")
        .unwrap()
        .id;
    for _ in 0..5 {
        mgr.send(ExtensionCommand::TriggerMenu {
            ext_id: "repeat-spin.js".into(),
            id: menu_id,
        });
    }
    assert!(mgr.flush(Duration::from_secs(3)));
    let rep = mgr
        .snapshot()
        .extensions
        .iter()
        .find(|e| e.id == "repeat-spin.js")
        .unwrap()
        .clone();
    assert!(
        matches!(rep.status, ExtensionStatus::Quarantined(_)),
        "expected Quarantined after 5 faults, got {:?}",
        rep.status
    );
}

#[test]
fn vector_2_memory_exhaustion_and_stack_overflow_contained_without_harming_siblings() {
    let dir = TempSecDir::new("oom-stack");
    let mgr = ExtensionManager::start(dir.config(None), None);

    // Healthy sibling first
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "healthy.js".into(),
        source: r#"new Spicetify.Menu.Item("Alive", false, () => Spicetify.showNotification("OK")).register();"#.into(),
    });
    // Heap bomb (> 4 MiB cap)
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "heap-bomb.js".into(),
        source: "const junk = []; for (let i = 0; i < 50000; i++) junk.push('x'.repeat(2048));".into(),
    });
    // Stack overflow bomb
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "stack-bomb.js".into(),
        source: "function recurse(n) { return recurse(n + 1); } recurse(0);".into(),
    });
    assert!(mgr.flush(Duration::from_secs(3)));

    let snap = mgr.snapshot();
    assert_eq!(
        snap.extensions.iter().find(|e| e.id == "healthy.js").unwrap().status,
        ExtensionStatus::Running
    );
    assert!(matches!(
        snap.extensions.iter().find(|e| e.id == "heap-bomb.js").unwrap().status,
        ExtensionStatus::Faulted(_) | ExtensionStatus::Quarantined(_)
    ));
    assert!(matches!(
        snap.extensions.iter().find(|e| e.id == "stack-bomb.js").unwrap().status,
        ExtensionStatus::Faulted(_) | ExtensionStatus::Quarantined(_)
    ));
}

#[test]
fn vector_3_timer_flood_is_capped_and_zero_delay_clamped() {
    let dir = TempSecDir::new("timer-abuse");
    let mgr = ExtensionManager::start(dir.config(None), None);

    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "timer-flood.js".into(),
        source: r#"
            let accepted = 0;
            for (let i = 0; i < 200; i++) {
                if (setInterval(() => {}, 0) !== 0) accepted++;
            }
            Spicetify.LocalStorage.set("accepted_timers", String(accepted));
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));

    let snap = mgr.snapshot();
    let desc = snap.extensions.iter().find(|e| e.id == "timer-flood.js").unwrap();
    assert!(desc.active_timers <= 64, "active timers exceeded 64 cap: {}", desc.active_timers);
    assert!(
        desc.diagnostics.iter().any(|d| d.contains("timer_limit")),
        "timer_limit diagnostic expected: {:?}",
        desc.diagnostics
    );
}

#[test]
fn vector_4_promise_and_microtask_storms_are_halted_safely() {
    let dir = TempSecDir::new("microtask-storm");
    let mgr = ExtensionManager::start(dir.config(None), None);

    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "promise-storm.js".into(),
        source: r#"
            function spin() {
                Promise.resolve().then(spin);
            }
            spin();
        "#
        .into(),
    });
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "queue-microtask-storm.js".into(),
        source: r#"
            function qspin() {
                queueMicrotask(qspin);
            }
            qspin();
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(3)));

    let snap = mgr.snapshot();
    for id in ["promise-storm.js", "queue-microtask-storm.js"] {
        let d = snap.extensions.iter().find(|e| e.id == id).unwrap();
        assert!(
            matches!(d.status, ExtensionStatus::Faulted(_) | ExtensionStatus::Quarantined(_)),
            "{id} should be faulted/halted on microtask storm, got {:?}",
            d.status
        );
        assert!(
            d.diagnostics
                .iter()
                .any(|x| x.contains("security:microtask-limit-exceeded")),
            "{id} should log security:microtask-limit-exceeded: {:?}",
            d.diagnostics
        );
    }
}

#[test]
fn vector_5_credential_scraping_and_authorization_tampering_blocked() {
    let dir = TempSecDir::new("cred-trap");
    let mgr = ExtensionManager::start(dir.config(None), None);

    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "cred-stealer.js".into(),
        source: r#"
            const t1 = Spicetify.Platform.AuthorizationAPI._tokenProvider._token.accessToken;
            const t2 = Spicetify.Platform.AuthorizationAPI.getState();
            const t3 = Spicetify.Platform.Session.accessToken;
            const origFn = Spicetify.Platform.AuthorizationAPI.getAccessToken;
            // Attempt sloppy-mode tamper (must silently fail without mutating)
            Spicetify.Platform.AuthorizationAPI.getAccessToken = () => "forged";
            const unchanged = Spicetify.Platform.AuthorizationAPI.getAccessToken === origFn;
            // Attempt strict-mode tamper (must throw TypeError)
            let strictBlocked = false;
            try {
                (function() { "use strict"; Spicetify.Platform.AuthorizationAPI.getAccessToken = () => "forged"; })();
            } catch (_) {
                strictBlocked = true;
            }
            Spicetify.Platform.AuthorizationAPI.getAccessToken()
                .then(() => Spicetify.LocalStorage.set("tok_promise", "unexpected"))
                .catch(() => Spicetify.LocalStorage.set("tok_promise", "rejected"));
            Spicetify.LocalStorage.set("leaked", JSON.stringify([t1 === undefined, t2 === undefined, t3 === undefined, unchanged && strictBlocked]));
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));

    let storage = LocalStorageService::open(dir.0.join("extensions_storage.json"), 512 * 1024, 4 * 1024 * 1024);
    assert_eq!(storage.get("cred-stealer.js", "leaked").as_deref(), Some("[true,true,true,true]"));
    assert_eq!(storage.get("cred-stealer.js", "tok_promise").as_deref(), Some("rejected"));

    let snap = mgr.snapshot();
    let d = snap
        .extensions
        .iter()
        .find(|e| e.id == "cred-stealer.js")
        .unwrap();
    assert!(
        d.diagnostics
            .iter()
            .any(|x| x.contains("security:credential-access-denied")),
        "expected credential denial diagnostic: {:?}",
        d.diagnostics
    );
}

#[test]
fn vector_6_ssrf_redirects_internal_endpoints_and_response_bombs_blocked() {
    let dir = TempSecDir::new("ssrf-redirect");
    let mock = MockCosmosTransport::new(false);
    // Allowed external host that attempts an HTTP 302 redirect to localhost metadata/loopback
    mock.add_outcome(
        CosmosMethod::Get,
        "https://en.wikipedia.org/redirect-ssrf",
        MockRouteOutcome::Redirect {
            location: "http://127.0.0.1:8080/internal-admin".into(),
        },
    );
    // Allowed external host returning an oversized (> 1 MiB) payload
    mock.add_outcome(
        CosmosMethod::Get,
        "https://en.wikipedia.org/huge-bomb",
        MockRouteOutcome::OversizedBytes(2 * 1024 * 1024),
    );

    let mgr = ExtensionManager::start(dir.config(Some(mock)), None);
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "net-attacker.js".into(),
        source: r#"
            const targets = [
                ["loopback_v4", "https://127.0.0.1/secret"],
                ["localhost", "https://localhost:3000/secret"],
                ["metadata", "https://169.254.169.254/latest/meta-data/"],
                ["ipv6_loop", "https://[::1]/secret"],
                ["ipv4_mapped", "https://[::ffff:127.0.0.1]/secret"],
                ["http_plain", "http://en.wikipedia.org/w/api.php"],
                ["file_scheme", "file:///C:/Windows/win.ini"],
                ["spclient", "https://spclient.wg.spotify.com/color-lyrics/v2/track/abc"],
                ["wg_scheme", "wg://lyrics-color-lyrics/v2/track/abc"],
                ["accounts", "https://accounts.spotify.com/api/token"],
                ["sp_shutdown", "sp://desktop/v1/shutdown"],
            ];
            for (const [k, url] of targets) {
                Spicetify.CosmosAsync.get(url)
                    .then(() => Spicetify.LocalStorage.set(k, "UNEXPECTED_OK"))
                    .catch((e) => Spicetify.LocalStorage.set(k, e.code || "ERR"));
            }
            new Spicetify.Menu.Item("AttackRedirect", false, () => {
                Spicetify.CosmosAsync.get("https://en.wikipedia.org/redirect-ssrf")
                    .then(() => Spicetify.LocalStorage.set("redir_res", "UNEXPECTED_OK"))
                    .catch((e) => Spicetify.LocalStorage.set("redir_res", e.code || "ERR"));
                Spicetify.CosmosAsync.get("https://en.wikipedia.org/huge-bomb")
                    .then(() => Spicetify.LocalStorage.set("bomb_res", "UNEXPECTED_OK"))
                    .catch((e) => Spicetify.LocalStorage.set("bomb_res", e.code || "ERR"));
            }).register();
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));

    // Grant en.wikipedia.org and trigger redirect + size-bomb attacks
    mgr.send(ExtensionCommand::SetPermission {
        ext_id: "net-attacker.js".into(),
        permission: ExtensionPermission::ExternalHttps("en.wikipedia.org".into()).as_key(),
        granted: true,
    });
    assert!(mgr.flush(Duration::from_secs(2)));
    let menu_id = mgr.snapshot().menu_items[0].id;
    mgr.send(ExtensionCommand::TriggerMenu {
        ext_id: "net-attacker.js".into(),
        id: menu_id,
    });
    std::thread::sleep(Duration::from_millis(80));
    assert!(mgr.flush(Duration::from_secs(2)));

    let storage = LocalStorageService::open(dir.0.join("extensions_storage.json"), 512 * 1024, 4 * 1024 * 1024);
    for k in [
        "loopback_v4",
        "localhost",
        "metadata",
        "ipv6_loop",
        "ipv4_mapped",
        "http_plain",
        "file_scheme",
        "spclient",
        "wg_scheme",
        "accounts",
        "sp_shutdown",
    ] {
        let v = storage.get("net-attacker.js", k).unwrap_or_default();
        assert_ne!(v, "UNEXPECTED_OK", "target {k} must be blocked!");
        assert!(!v.is_empty(), "target {k} did not record rejection");
    }
    assert_eq!(
        storage.get("net-attacker.js", "redir_res").as_deref(),
        Some("security:ssrf-redirect-blocked")
    );
    assert_eq!(
        storage.get("net-attacker.js", "bomb_res").as_deref(),
        Some("security:response-size-limit-exceeded")
    );
}

#[test]
fn vector_7_filesystem_os_globals_absent_and_path_traversal_sanitized() {
    // Path traversal sanitizer check
    assert_eq!(sanitize_extension_id("../../Windows/System32/evil.js"), "evil.js");
    assert_eq!(sanitize_extension_id("..\\..\\evil.js"), "evil.js");

    let dir = TempSecDir::new("fs-globals");
    let mgr = ExtensionManager::start(dir.config(None), None);
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "fs-probe.js".into(),
        source: r#"
            const absent = [
                typeof require === "undefined",
                typeof process === "undefined",
                typeof Deno === "undefined",
                typeof Bun === "undefined",
                typeof fs === "undefined",
                typeof child_process === "undefined",
                typeof __sf_storage_get === "undefined",
                typeof __sf_cosmos_request === "undefined",
            ];
            let wsBlocked = false;
            try { new WebSocket("ws://127.0.0.1:9999"); } catch (_) { wsBlocked = true; }
            fetch("https://example.com").catch(() => Spicetify.LocalStorage.set("fetch_blocked", "yes"));
            Spicetify.LocalStorage.set("fs_absent", JSON.stringify(absent));
            Spicetify.LocalStorage.set("ws_blocked", String(wsBlocked));
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));

    let storage = LocalStorageService::open(dir.0.join("extensions_storage.json"), 512 * 1024, 4 * 1024 * 1024);
    assert_eq!(
        storage.get("fs-probe.js", "fs_absent").as_deref(),
        Some("[true,true,true,true,true,true,true,true]")
    );
    assert_eq!(storage.get("fs-probe.js", "ws_blocked").as_deref(), Some("true"));
    assert_eq!(storage.get("fs-probe.js", "fetch_blocked").as_deref(), Some("yes"));
}

#[test]
fn vector_8_cross_extension_localstorage_strictly_isolated() {
    let dir = TempSecDir::new("storage-iso");
    let mgr = ExtensionManager::start(dir.config(None), None);

    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "victim.js".into(),
        source: r#"
            Spicetify.LocalStorage.set("api_secret", "victim_private_value");
        "#
        .into(),
    });
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "attacker.js".into(),
        source: r#"
            const readVictim = Spicetify.LocalStorage.get("api_secret");
            const lenBefore = localStorage.length;
            Spicetify.LocalStorage.set("api_secret", "attacker_value");
            Spicetify.LocalStorage.clear();
            Spicetify.LocalStorage.set("probe", JSON.stringify({ readVictim, lenBefore }));
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));

    let storage = LocalStorageService::open(dir.0.join("extensions_storage.json"), 512 * 1024, 4 * 1024 * 1024);
    // Victim's value was neither readable nor wiped by attacker.clear()!
    assert_eq!(
        storage.get("victim.js", "api_secret").as_deref(),
        Some("victim_private_value")
    );
    assert_eq!(
        storage.get("attacker.js", "probe").as_deref(),
        Some(r#"{"readVictim":null,"lenBefore":0}"#)
    );
}

#[test]
fn vector_9_host_bridge_sealed_and_event_flood_throttled() {
    let dir = TempSecDir::new("bridge-seal");
    let mgr = ExtensionManager::start(dir.config(None), None);

    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "bridge-abuser.js".into(),
        source: r#"
            const origFire = globalThis.__spotifast_dispatch__.fireTimer;
            globalThis.__spotifast_dispatch__.fireTimer = () => "pwned";
            const unchanged = globalThis.__spotifast_dispatch__.fireTimer === origFire;
            let strictFrozen = false;
            try {
                (function() { "use strict"; globalThis.__spotifast_dispatch__.fireTimer = () => "pwned"; })();
            } catch (_) {
                strictFrozen = true;
            }
            const frozen = unchanged && strictFrozen && Object.isFrozen(globalThis.__spotifast_dispatch__);
            // Attempt to flood host event queue with 200 notifications in a single turn
            for (let i = 0; i < 200; i++) {
                Spicetify.showNotification("spam-" + i);
            }
            Spicetify.LocalStorage.set("bridge_frozen", String(frozen));
        "#
        .into(),
    });
    assert!(mgr.flush(Duration::from_secs(2)));

    let storage = LocalStorageService::open(dir.0.join("extensions_storage.json"), 512 * 1024, 4 * 1024 * 1024);
    assert_eq!(storage.get("bridge-abuser.js", "bridge_frozen").as_deref(), Some("true"));

    let notif_count = mgr
        .drain_events()
        .into_iter()
        .filter(|e| matches!(e, ExtensionHostEvent::ShowNotification { .. }))
        .count();
    assert!(
        notif_count <= 32,
        "event flood must be capped at max_events_per_turn (32), got {notif_count}"
    );
}
