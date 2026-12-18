//! Background worker thread (`spotifast-ext-host`) managing per-extension
//! isolated `rquickjs::Runtime` + `Context` sandboxes, timers, microtasks,
//! and bidirectional UI/Player synchronization.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rquickjs::{CatchResultExt, Context, Function, Object, Runtime};
use serde::Deserialize;

use crate::extensions::cosmos::{
    CosmosError, CosmosGatekeeper, CosmosMethod, CosmosTransport, EndpointTarget,
    LiveCosmosTransport, ValidatedCosmosRequest, classify_cosmos_endpoint,
};
use crate::extensions::security::{
    ExtensionMetadata, ExtensionPermission, NetworkDecision, NetworkPolicy, ResourceLimits,
    discover_extension_files, parse_extension_metadata, sanitize_extension_id,
    validate_network_url,
};
use crate::extensions::storage::{ExtensionRegistryConfig, LocalStorageService};
use crate::extensions::{
    ContextMenuEvalCache, ExtensionCommand, ExtensionConfig, ExtensionDescriptor,
    ExtensionHostEvent, ExtensionStatus, ExtensionUiSnapshot, UiContextMenuItem,
    UiContextMenuSubMenu, UiMenuItem, UiMenuSubMenu, UiModalState, UiPlaybarButton,
    UiSettingField, UiSettingsSection, UiTopbarButton, VirtualFormWidget,
};

const BOOTSTRAP_JS: &str = include_str!("bootstrap.js");

#[derive(Clone, Debug)]
struct ScheduledTimer {
    id: u64,
    next_fire: Instant,
    interval: Option<Duration>,
    effective_interval: Option<Duration>,
    backed_off: bool,
}

const BACKOFF_STREAK_THRESHOLD: u32 = 4;
const AUTO_SUSPEND_STREAK_THRESHOLD: u32 = 12;
const MAX_ADAPTIVE_BACKOFF_MS: u64 = 30_000;

fn adaptive_backoff_ms(base_ms: u64, streak: u32) -> u64 {
    if streak < BACKOFF_STREAK_THRESHOLD {
        return base_ms;
    }
    let shift = (streak - BACKOFF_STREAK_THRESHOLD + 1).min(6);
    base_ms
        .max(50)
        .saturating_mul(1u64 << shift)
        .min(MAX_ADAPTIVE_BACKOFF_MS)
}

#[derive(Default, Deserialize)]
struct JsUiPayload {
    #[serde(default)]
    topbar_buttons: Vec<JsTopbarButton>,
    #[serde(default)]
    playbar_buttons: Vec<JsPlaybarButton>,
    #[serde(default)]
    menu_items: Vec<JsMenuItem>,
    #[serde(default)]
    menu_submenus: Vec<JsMenuSubMenu>,
    #[serde(default)]
    context_items: Vec<JsContextItem>,
    #[serde(default)]
    context_submenus: Vec<JsContextSubMenu>,
    #[serde(default)]
    settings_sections: Vec<JsSettingsSection>,
    #[serde(default)]
    shortcuts: Vec<String>,
    #[serde(default)]
    playbar_status_text: Option<String>,
    #[serde(default)]
    queue_header_badge: Option<String>,
    #[serde(default)]
    wants_progress_ticks: bool,
}

#[derive(Deserialize)]
struct JsSettingsSection {
    settings_id: String,
    name: String,
    #[serde(default)]
    fields: Vec<UiSettingField>,
}

#[derive(Deserialize)]
struct JsTopbarButton {
    id: u64,
    label: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    is_right: bool,
    #[serde(default)]
    hidden: bool,
}

#[derive(Deserialize)]
struct JsPlaybarButton {
    id: u64,
    label: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    is_widget: bool,
}

#[derive(Deserialize)]
struct JsMenuItem {
    id: u64,
    name: String,
    #[serde(default)]
    is_enabled: bool,
    #[serde(default)]
    icon: String,
}

#[derive(Deserialize)]
struct JsMenuSubMenu {
    id: u64,
    name: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    items: Vec<JsMenuItem>,
}

#[derive(Deserialize)]
struct JsContextItem {
    id: u64,
    name: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    uri_types: Vec<String>,
}

#[derive(Deserialize)]
struct JsContextSubMenu {
    id: u64,
    name: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    uri_types: Vec<String>,
    #[serde(default)]
    items: Vec<JsContextItem>,
}

#[derive(Deserialize)]
struct JsModalPayload {
    title: String,
    #[serde(default)]
    body_text: String,
    #[serde(default)]
    is_large: bool,
    #[serde(default)]
    widgets: Vec<VirtualFormWidget>,
}

#[derive(Deserialize)]
struct JsPlayerCommand {
    action: String,
    #[serde(default)]
    position_ms: u32,
    #[serde(default)]
    volume: f32,
    #[serde(default)]
    muted: bool,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    mode: u8,
    #[serde(default)]
    saved: bool,
    #[serde(default)]
    uri: String,
    #[serde(default)]
    uris: Vec<String>,
}

/// Shared mutable state written synchronously by JS host callbacks for a single extension.
struct ExtensionSharedState {
    ext_id: String,
    limits: ResourceLimits,
    network_policy: NetworkPolicy,
    storage: LocalStorageService,
    cmd_tx: Sender<ExtensionCommand>,
    cosmos_transport: Arc<dyn CosmosTransport>,
    cosmos_gatekeeper: Arc<CosmosGatekeeper>,
    granted_permissions: BTreeSet<String>,
    denied_permissions: BTreeSet<String>,
    requested_permissions: BTreeSet<String>,
    in_flight_cancels: HashMap<u64, Arc<AtomicBool>>,
    event_tx: Sender<ExtensionHostEvent>,
    event_sent: Arc<AtomicBool>,
    events_emitted_this_turn: usize,
    microtasks_this_turn: usize,
    missing_probes_this_turn: u32,
    productive_ops_this_turn: u32,
    total_productive_ops: u64,
    redundant_dom_poll_streak: u32,
    total_cpu_time_us: u64,
    cpu_window_start: Instant,
    cpu_window_us: u64,
    cpu_percent_recent: f32,
    timer_fires: u64,
    timers: Vec<ScheduledTimer>,
    ui_dirty: bool,
    last_ui_json: String,
    topbar_buttons: Vec<UiTopbarButton>,
    playbar_buttons: Vec<UiPlaybarButton>,
    menu_items: Vec<UiMenuItem>,
    menu_submenus: Vec<UiMenuSubMenu>,
    context_items: Vec<UiContextMenuItem>,
    context_submenus: Vec<UiContextMenuSubMenu>,
    settings_sections: Vec<UiSettingsSection>,
    shortcuts: Vec<String>,
    playbar_status_text: Option<String>,
    queue_header_badge: Option<String>,
    wants_progress_ticks: bool,
    modal_update: Option<Option<UiModalState>>,
    missing_apis: BTreeSet<String>,
    missing_dom_selectors: BTreeSet<String>,
    diagnostics: VecDeque<String>,
    console_tail: VecDeque<String>,
}

impl ExtensionSharedState {
    fn push_console(&mut self, line: String) {
        if self.console_tail.len() >= self.limits.max_console_entries {
            self.console_tail.pop_front();
        }
        self.console_tail.push_back(line);
        self.ui_dirty = true;
    }

    fn record_productive_op(&mut self) {
        self.productive_ops_this_turn = self.productive_ops_this_turn.saturating_add(1);
        self.total_productive_ops = self.total_productive_ops.saturating_add(1);
    }

    fn record_cpu_time(&mut self, elapsed: Duration) {
        let us = elapsed.as_micros().min(u64::MAX as u128) as u64;
        self.total_cpu_time_us = self.total_cpu_time_us.saturating_add(us);
        let now = Instant::now();
        let window_us = now.duration_since(self.cpu_window_start).as_micros() as u64;
        if window_us >= 2_000_000 {
            self.cpu_percent_recent =
                ((self.cpu_window_us as f64 / window_us.max(1) as f64) * 100.0) as f32;
            self.cpu_window_start = now;
            self.cpu_window_us = us;
        } else {
            self.cpu_window_us = self.cpu_window_us.saturating_add(us);
            let denom = window_us.max(200_000) as f64;
            self.cpu_percent_recent = ((self.cpu_window_us as f64 / denom) * 100.0) as f32;
        }
    }

    fn has_registered_surface(&self) -> bool {
        !self.topbar_buttons.is_empty()
            || !self.playbar_buttons.is_empty()
            || !self.menu_items.is_empty()
            || !self.menu_submenus.is_empty()
            || !self.context_items.is_empty()
            || !self.context_submenus.is_empty()
            || !self.settings_sections.is_empty()
            || !self.shortcuts.is_empty()
            || self.playbar_status_text.is_some()
            || self.queue_header_badge.is_some()
    }

    fn push_diagnostic(&mut self, category: &str, detail: &str) {
        if category == "missing_dom_selector" {
            self.missing_probes_this_turn = self.missing_probes_this_turn.saturating_add(1);
            if self.missing_dom_selectors.len() < 64 && self.missing_dom_selectors.insert(detail.to_string()) {
                self.ui_dirty = true;
            }
            return;
        }
        if category == "missing_api" {
            self.missing_probes_this_turn = self.missing_probes_this_turn.saturating_add(1);
            if self.missing_apis.len() < 32 && self.missing_apis.insert(detail.to_string()) {
                self.ui_dirty = true;
            }
            return;
        }
        let entry = format!("[{category}] {detail}");
        if !self.diagnostics.contains(&entry) {
            if self.diagnostics.len() >= 48 {
                self.diagnostics.pop_front();
            }
            self.diagnostics.push_back(entry);
            self.ui_dirty = true;
        }
    }

    fn emit_host_event(&mut self, ev: ExtensionHostEvent) -> bool {
        if self.events_emitted_this_turn >= self.limits.max_events_per_turn {
            self.push_diagnostic(
                "security:event-rate-limit",
                &format!(
                    "Dropped host event after exceeding {} events/turn cap",
                    self.limits.max_events_per_turn
                ),
            );
            return false;
        }
        self.events_emitted_this_turn += 1;
        self.record_productive_op();
        let _ = self.event_tx.send(ev);
        self.event_sent.store(true, Ordering::Release);
        true
    }
}

struct ExtensionInstance {
    id: String,
    path: PathBuf,
    source_override: Option<String>,
    metadata: ExtensionMetadata,
    enabled: bool,
    status: ExtensionStatus,
    fault_count: u32,
    runtime: Option<Runtime>,
    context: Option<Context>,
    deadline_us: Arc<AtomicU64>,
    epoch: Instant,
    dispatches_since_gc: u32,
    shared: Arc<Mutex<ExtensionSharedState>>,
}

impl ExtensionInstance {
    #[allow(clippy::too_many_arguments)]
    fn new_placeholder(
        id: String,
        path: PathBuf,
        source_override: Option<String>,
        enabled: bool,
        granted_permissions: BTreeSet<String>,
        denied_permissions: BTreeSet<String>,
        config: &ExtensionConfig,
        storage: LocalStorageService,
        cmd_tx: Sender<ExtensionCommand>,
        cosmos_transport: Arc<dyn CosmosTransport>,
        cosmos_gatekeeper: Arc<CosmosGatekeeper>,
        event_tx: Sender<ExtensionHostEvent>,
        event_sent: Arc<AtomicBool>,
    ) -> Self {
        let shared = Arc::new(Mutex::new(ExtensionSharedState {
            ext_id: id.clone(),
            limits: config.limits.clone(),
            network_policy: config.network_policy.clone(),
            storage,
            cmd_tx,
            cosmos_transport,
            cosmos_gatekeeper,
            granted_permissions,
            denied_permissions,
            requested_permissions: BTreeSet::new(),
            in_flight_cancels: HashMap::new(),
            event_tx,
            event_sent,
            events_emitted_this_turn: 0,
            microtasks_this_turn: 0,
            missing_probes_this_turn: 0,
            productive_ops_this_turn: 0,
            total_productive_ops: 0,
            redundant_dom_poll_streak: 0,
            total_cpu_time_us: 0,
            cpu_window_start: Instant::now(),
            cpu_window_us: 0,
            cpu_percent_recent: 0.0,
            timer_fires: 0,
            timers: Vec::new(),
            ui_dirty: true,
            last_ui_json: String::new(),
            topbar_buttons: Vec::new(),
            playbar_buttons: Vec::new(),
            menu_items: Vec::new(),
            menu_submenus: Vec::new(),
            context_items: Vec::new(),
            context_submenus: Vec::new(),
            settings_sections: Vec::new(),
            shortcuts: Vec::new(),
            playbar_status_text: None,
            queue_header_badge: None,
            wants_progress_ticks: false,
            modal_update: None,
            missing_apis: BTreeSet::new(),
            missing_dom_selectors: BTreeSet::new(),
            diagnostics: VecDeque::new(),
            console_tail: VecDeque::new(),
        }));
        Self {
            id,
            path,
            source_override,
            metadata: ExtensionMetadata::default(),
            enabled,
            status: if enabled {
                ExtensionStatus::Running
            } else {
                ExtensionStatus::Disabled
            },
            fault_count: 0,
            runtime: None,
            context: None,
            deadline_us: Arc::new(AtomicU64::new(0)),
            epoch: Instant::now(),
            dispatches_since_gc: 0,
            shared,
        }
    }

    fn unload(&mut self) {
        self.context = None;
        self.runtime = None;
        if let Ok(mut s) = self.shared.lock() {
            for (_, cancel) in s.in_flight_cancels.drain() {
                cancel.store(true, Ordering::Release);
            }
            s.timers.clear();
            s.redundant_dom_poll_streak = 0;
            s.missing_probes_this_turn = 0;
            s.productive_ops_this_turn = 0;
            s.topbar_buttons.clear();
            s.playbar_buttons.clear();
            s.menu_items.clear();
            s.menu_submenus.clear();
            s.context_items.clear();
            s.context_submenus.clear();
            s.settings_sections.clear();
            s.shortcuts.clear();
            s.playbar_status_text = None;
            s.queue_header_badge = None;
            s.wants_progress_ticks = false;
            s.last_ui_json.clear();
            s.ui_dirty = true;
        }
    }

    fn boot(&mut self, config: &ExtensionConfig, initial_player_json: Option<&str>) {
        self.unload();
        self.fault_count = 0;

        let source_res = match &self.source_override {
            Some(src) => Ok(src.clone()),
            None => std::fs::read_to_string(&self.path),
        };
        if let Ok(ref src) = source_res {
            self.metadata = parse_extension_metadata(&self.path, src);
            if let Ok(mut s) = self.shared.lock() {
                for p in &self.metadata.declared_permissions {
                    s.requested_permissions.insert(p.clone());
                }
            }
        }

        if !self.enabled {
            self.status = ExtensionStatus::Disabled;
            return;
        }

        let source = match source_res {
            Ok(s) => s,
            Err(err) => {
                self.status = ExtensionStatus::Faulted(format!("read failed: {err}"));
                return;
            }
        };

        let runtime = match Runtime::new() {
            Ok(rt) => rt,
            Err(err) => {
                self.status = ExtensionStatus::Faulted(format!("QuickJS runtime init failed: {err}"));
                return;
            }
        };

        // Enforce hard heap, stack, GC threshold, and synchronous execution-time limits
        runtime.set_memory_limit(config.limits.max_memory_bytes);
        runtime.set_max_stack_size(config.limits.max_stack_bytes);
        runtime.set_gc_threshold(512 * 1024);
        let deadline_clone = Arc::clone(&self.deadline_us);
        let epoch = self.epoch;
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let dl = deadline_clone.load(Ordering::Relaxed);
            if dl == 0 {
                return false;
            }
            let now_us = epoch.elapsed().as_micros() as u64;
            now_us >= dl
        })));

        let context = match Context::full(&runtime) {
            Ok(ctx) => ctx,
            Err(err) => {
                self.status = ExtensionStatus::Faulted(format!("QuickJS context init failed: {err}"));
                return;
            }
        };

        // Bind host bridge functions & run sealed bootstrap.js
        let bind_result = self.with_deadline(config.limits.max_sync_exec, || {
            context.with(|ctx| -> Result<(), String> {
                install_host_bindings(&ctx, &self.id, &config.locale, Arc::clone(&self.shared))?;
                ctx.eval::<(), _>(BOOTSTRAP_JS)
                    .catch(&ctx)
                    .map_err(|e| format!("bootstrap error: {e:?}"))?;
                Ok(())
            })
        });
        if let Err(err) = bind_result {
            self.status = ExtensionStatus::Faulted(err);
            return;
        }

        self.runtime = Some(runtime);
        self.context = Some(context);
        self.status = ExtensionStatus::Running;

        // Seed initial player state before running extension code so polling loops resolve immediately
        if let Some(json) = initial_player_json {
            let _ = self.call_dispatch("syncPlayerState", (json.to_string(),), config.limits.max_sync_exec);
        }

        // Evaluate the unmodified extension JavaScript source
        let eval_res = self.eval_script(&source, config.limits.max_sync_exec);
        if let Err(err) = eval_res {
            self.record_fault(err, config.limits.max_consecutive_faults);
        }
    }

    fn with_deadline<T>(&self, limit: Duration, f: impl FnOnce() -> T) -> T {
        let dl = self.epoch.elapsed().as_micros() as u64 + limit.as_micros() as u64;
        self.deadline_us.store(dl.max(1), Ordering::Relaxed);
        let out = f();
        self.deadline_us.store(0, Ordering::Relaxed);
        out
    }

    fn reset_turn_budgets(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.events_emitted_this_turn = 0;
            s.microtasks_this_turn = 0;
        }
    }

    fn drain_jobs(&self, limit: Duration) -> Result<(), String> {
        let Some(ctx) = &self.context else {
            return Ok(());
        };
        let mt_limit = self
            .shared
            .lock()
            .map(|s| s.limits.max_microtask_exec)
            .unwrap_or(Duration::from_millis(25))
            .min(limit);
        let res = self.with_deadline(mt_limit, || {
            ctx.with(|c| {
                c.drain_jobs()
                    .map_err(|err| format!("microtask error: {err:?}"))
            })
        });
        if let Err(err) = res {
            let pending = self
                .runtime
                .as_ref()
                .is_some_and(Runtime::is_job_pending);
            if pending || err.contains("microtask-limit-exceeded") || err.contains("interrupted") {
                if let Ok(mut s) = self.shared.lock() {
                    s.push_diagnostic(
                        "security:microtask-limit-exceeded",
                        "Microtask/Promise drain aborted by budget or deadline",
                    );
                }
                return Err(format!("[security:microtask-limit-exceeded] {err}"));
            }
            return Err(err);
        }
        let budget_tripped = self
            .shared
            .lock()
            .is_ok_and(|s| s.microtasks_this_turn >= s.limits.max_microtasks_per_turn);
        if budget_tripped {
            return Err(
                "[security:microtask-limit-exceeded] Microtask/Promise per-turn budget exceeded"
                    .into(),
            );
        }
        Ok(())
    }

    fn eval_script(&mut self, source: &str, limit: Duration) -> Result<(), String> {
        let Some(ctx) = &self.context else {
            return Ok(());
        };
        let started = Instant::now();
        self.reset_turn_budgets();
        let res = self.with_deadline(limit, || {
            ctx.with(|c| {
                // Match browser <script> semantics (non-strict top-level script,
                // e.g. official spicetify/cli trashbin.js assigns undeclared `header = ...`),
                // while sealed bootstrap.js itself runs in strict mode inside its IIFE.
                let mut opts = rquickjs::context::EvalOptions::default();
                opts.global = true;
                opts.strict = false;
                c.eval_with_options::<(), _>(source, opts)
                    .catch(&c)
                    .map_err(|e| format!("{e:?}"))
            })
        });
        let out = res.and_then(|_| self.drain_jobs(limit));
        if let Ok(mut s) = self.shared.lock() {
            s.record_cpu_time(started.elapsed());
        }
        self.maybe_run_periodic_gc();
        out
    }

    fn maybe_run_periodic_gc(&mut self) {
        self.dispatches_since_gc = self.dispatches_since_gc.saturating_add(1);
        if self.dispatches_since_gc >= 128
            && let Some(rt) = &self.runtime
        {
            self.dispatches_since_gc = 0;
            rt.run_gc();
        }
    }

    fn call_dispatch<A>(&mut self, method: &str, args: A, limit: Duration) -> Result<Option<String>, String>
    where
        A: for<'js> rquickjs::function::IntoArgs<'js>,
    {
        let Some(ctx) = &self.context else {
            return Ok(None);
        };
        let started = Instant::now();
        self.reset_turn_budgets();
        let res = self.with_deadline(limit, || {
            ctx.with(|c| -> Result<Option<String>, String> {
                let globals = c.globals();
                let dispatch: Object = globals
                    .get("__spotifast_dispatch__")
                    .map_err(|e| format!("missing dispatch bridge: {e}"))?;
                let func: Function = dispatch
                    .get(method)
                    .map_err(|e| format!("missing dispatch.{method}: {e}"))?;
                let val: rquickjs::Value = func
                    .call(args)
                    .catch(&c)
                    .map_err(|e| format!("dispatch.{method} threw: {e:?}"))?;
                if let Some(s) = val.as_string() {
                    Ok(Some(s.to_string().unwrap_or_default()))
                } else {
                    Ok(None)
                }
            })
        });
        let out = res.and_then(|v| {
            self.drain_jobs(limit)?;
            Ok(v)
        });
        if let Ok(mut s) = self.shared.lock() {
            s.record_cpu_time(started.elapsed());
        }
        self.maybe_run_periodic_gc();
        out
    }

    fn record_fault(&mut self, err: String, max_faults: u32) {
        self.fault_count = self.fault_count.saturating_add(1);
        log::warn!("[ext:{}] runtime fault #{}: {}", self.id, self.fault_count, err);
        if let Ok(mut s) = self.shared.lock() {
            s.push_console(format!("[ERROR] {err}"));
            s.push_diagnostic("runtime_fault", &err);
        }
        if err.contains("out of memory")
            || err.contains("OutOfMemory")
            || self.fault_count >= max_faults
        {
            self.unload();
            self.status = ExtensionStatus::Quarantined(err);
        } else if matches!(self.status, ExtensionStatus::Running) {
            self.status = ExtensionStatus::Faulted(err);
        }
    }

    fn memory_bytes(&self) -> usize {
        self.runtime
            .as_ref()
            .map(|rt| rt.memory_usage().malloc_size.max(0) as usize)
            .unwrap_or(0)
    }

    fn descriptor(&self) -> ExtensionDescriptor {
        let mem = self.memory_bytes();
        let guard = self.shared.lock().ok();
        let (
            total_cpu_time_us,
            cpu_percent_recent,
            timer_fires,
            active_timers,
            backed_off_timers,
            redundant_dom_poll_streak,
            in_flight_requests,
            topbar_count,
            playbar_count,
            menu_count,
            context_menu_count,
            shortcut_count,
            granted_permissions,
            requested_permissions,
            missing_apis,
            missing_dom_selectors,
            diagnostics,
            console_tail,
        ) = if let Some(s) = guard {
            (
                s.total_cpu_time_us,
                s.cpu_percent_recent,
                s.timer_fires,
                s.timers.len(),
                s.timers.iter().filter(|t| t.backed_off).count(),
                s.redundant_dom_poll_streak,
                s.in_flight_cancels.len(),
                s.topbar_buttons.len(),
                s.playbar_buttons.len(),
                s.menu_items.len() + s.menu_submenus.len(),
                s.context_items.len() + s.context_submenus.len(),
                s.shortcuts.len(),
                s.granted_permissions.iter().cloned().collect(),
                s.requested_permissions.iter().cloned().collect(),
                s.missing_apis.iter().cloned().collect(),
                s.missing_dom_selectors.iter().cloned().collect(),
                s.diagnostics.iter().cloned().collect(),
                s.console_tail.iter().cloned().collect(),
            )
        } else {
            (
                0,
                0.0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        };

        ExtensionDescriptor {
            id: self.id.clone(),
            path: self.path.clone(),
            metadata: self.metadata.clone(),
            enabled: self.enabled,
            status: self.status.clone(),
            memory_bytes: mem,
            total_cpu_time_us,
            cpu_percent_recent,
            timer_fires,
            active_timers,
            backed_off_timers,
            redundant_dom_poll_streak,
            in_flight_requests,
            fault_count: self.fault_count,
            topbar_count,
            playbar_count,
            menu_count,
            context_menu_count,
            shortcut_count,
            granted_permissions,
            requested_permissions,
            missing_apis,
            missing_dom_selectors,
            diagnostics,
            console_tail,
        }
    }
}

fn install_host_bindings<'js>(
    ctx: &rquickjs::Ctx<'js>,
    ext_id: &str,
    locale: &str,
    shared: Arc<Mutex<ExtensionSharedState>>,
) -> Result<(), String> {
    let globals = ctx.globals();
    globals
        .set("__sf_ext_id", ext_id)
        .map_err(|e| e.to_string())?;
    globals
        .set("__sf_locale", locale)
        .map_err(|e| e.to_string())?;

    // __sf_now_ms() -> f64
    let f_now = Function::new(ctx.clone(), || -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0)
    })
    .map_err(|e| e.to_string())?;
    globals.set("__sf_now_ms", f_now).map_err(|e| e.to_string())?;

    // __sf_log(level, message)
    let sh = Arc::clone(&shared);
    let f_log = Function::new(ctx.clone(), move |level: String, msg: String| {
        if let Ok(mut s) = sh.lock() {
            match level.as_str() {
                "error" => log::warn!("[ext:{}][error] {}", s.ext_id, msg),
                "warn" => log::warn!("[ext:{}][warn] {}", s.ext_id, msg),
                _ => log::debug!("[ext:{}][{}] {}", s.ext_id, level, msg),
            }
            s.push_console(format!("[{}] {}", level.to_uppercase(), msg));
        }
    })
    .map_err(|e| e.to_string())?;
    globals.set("__sf_log", f_log).map_err(|e| e.to_string())?;

    // __sf_diag(category, detail)
    let sh = Arc::clone(&shared);
    let f_diag = Function::new(ctx.clone(), move |category: String, detail: String| {
        if let Ok(mut s) = sh.lock() {
            s.push_diagnostic(&category, &detail);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_diag", f_diag)
        .map_err(|e| e.to_string())?;

    // __sf_schedule_timer(id, delay_ms, repeat) -> bool
    let sh = Arc::clone(&shared);
    let f_sched = Function::new(ctx.clone(), move |id: u64, delay_ms: f64, repeat: bool| -> bool {
        let Ok(mut s) = sh.lock() else { return false };
        if s.timers.len() >= s.limits.max_active_timers {
            return false;
        }
        let mut ms = delay_ms.max(0.0).min(86_400_000.0) as u64;
        if repeat {
            ms = ms.max(s.limits.min_interval_ms);
        }
        let base_dur = Duration::from_millis(ms);
        let eff_ms = adaptive_backoff_ms(ms, s.redundant_dom_poll_streak);
        let backed_off = eff_ms > ms;
        let eff_dur = Duration::from_millis(eff_ms);
        s.timers.push(ScheduledTimer {
            id,
            next_fire: Instant::now() + eff_dur,
            interval: repeat.then_some(base_dur),
            effective_interval: repeat.then_some(eff_dur),
            backed_off,
        });
        true
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_schedule_timer", f_sched)
        .map_err(|e| e.to_string())?;

    // __sf_cancel_timer(id)
    let sh = Arc::clone(&shared);
    let f_cancel = Function::new(ctx.clone(), move |id: u64| {
        if let Ok(mut s) = sh.lock() {
            s.timers.retain(|t| t.id != id);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_cancel_timer", f_cancel)
        .map_err(|e| e.to_string())?;

    // __sf_count_microtask() -> bool
    let sh = Arc::clone(&shared);
    let f_mt = Function::new(ctx.clone(), move || -> bool {
        let Ok(mut s) = sh.lock() else { return false };
        if s.microtasks_this_turn >= s.limits.max_microtasks_per_turn {
            let cap = s.limits.max_microtasks_per_turn;
            s.push_diagnostic(
                "security:microtask-limit-exceeded",
                &format!("Microtask/Promise limit ({cap}/turn) exceeded"),
            );
            return false;
        }
        s.microtasks_this_turn += 1;
        true
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_count_microtask", f_mt)
        .map_err(|e| e.to_string())?;

    // __sf_storage_* (strictly namespaced by ext_id)
    let sh = Arc::clone(&shared);
    let f_sget = Function::new(ctx.clone(), move |key: String| -> Option<String> {
        sh.lock().ok().and_then(|s| s.storage.get(&s.ext_id, &key))
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_storage_get", f_sget)
        .map_err(|e| e.to_string())?;

    let sh = Arc::clone(&shared);
    let f_sset = Function::new(ctx.clone(), move |key: String, value: String| -> Option<String> {
        let Ok(mut s) = sh.lock() else {
            return Some("storage unavailable".into());
        };
        let id = s.ext_id.clone();
        match s.storage.set(&id, key, value) {
            Ok(()) => {
                s.record_productive_op();
                None
            }
            Err(err) => {
                s.push_diagnostic("storage_quota", &err.0);
                Some(err.0)
            }
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_storage_set", f_sset)
        .map_err(|e| e.to_string())?;

    let sh = Arc::clone(&shared);
    let f_srem = Function::new(ctx.clone(), move |key: String| {
        if let Ok(s) = sh.lock() {
            s.storage.remove(&s.ext_id, &key);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_storage_remove", f_srem)
        .map_err(|e| e.to_string())?;

    let sh = Arc::clone(&shared);
    let f_sclr = Function::new(ctx.clone(), move || {
        if let Ok(s) = sh.lock() {
            s.storage.clear_for_extension(&s.ext_id);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_storage_clear", f_sclr)
        .map_err(|e| e.to_string())?;

    let sh = Arc::clone(&shared);
    let f_skeys = Function::new(ctx.clone(), move || -> String {
        let keys = sh
            .lock()
            .map(|s| s.storage.keys(&s.ext_id))
            .unwrap_or_default();
        serde_json::to_string(&keys).unwrap_or_else(|_| "[]".into())
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_storage_keys", f_skeys)
        .map_err(|e| e.to_string())?;

    // __sf_player_command(json)
    let sh = Arc::clone(&shared);
    let f_player = Function::new(ctx.clone(), move |json: String| {
        let Ok(cmd) = serde_json::from_str::<JsPlayerCommand>(&json) else {
            return;
        };
        let Ok(mut s) = sh.lock() else { return };
        let ev = match cmd.action.as_str() {
            "play" => Some(ExtensionHostEvent::Play),
            "pause" => Some(ExtensionHostEvent::Pause),
            "next" => Some(ExtensionHostEvent::Next),
            "previous" => Some(ExtensionHostEvent::Previous),
            "seek" => Some(ExtensionHostEvent::Seek(cmd.position_ms)),
            "set_volume" => Some(ExtensionHostEvent::SetVolume(cmd.volume.clamp(0.0, 1.0))),
            "set_mute" => Some(ExtensionHostEvent::SetMute(cmd.muted)),
            "set_shuffle" => Some(ExtensionHostEvent::SetShuffle(cmd.enabled)),
            "set_repeat" => Some(ExtensionHostEvent::SetRepeat(cmd.mode % 3)),
            "set_heart" => Some(ExtensionHostEvent::SetHeart {
                saved: cmd.saved,
                uri: cmd.uri,
            }),
            "play_uri" if !cmd.uri.is_empty() => Some(ExtensionHostEvent::PlayUri(cmd.uri)),
            "add_to_queue" if !cmd.uris.is_empty() => {
                Some(ExtensionHostEvent::AddToQueue(cmd.uris))
            }
            "play_next" if !cmd.uris.is_empty() => {
                Some(ExtensionHostEvent::PlayNext(cmd.uris))
            }
            "clear_queue" => Some(ExtensionHostEvent::ClearQueue),
            "remove_from_queue" if !cmd.uris.is_empty() => {
                Some(ExtensionHostEvent::RemoveFromQueue(cmd.uris))
            }
            _ => None,
        };
        if let Some(ev) = ev {
            s.emit_host_event(ev);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_player_command", f_player)
        .map_err(|e| e.to_string())?;

    // __sf_clipboard_copy(text)
    let sh = Arc::clone(&shared);
    let f_clip = Function::new(ctx.clone(), move |text: String| {
        if let Ok(mut s) = sh.lock() {
            s.emit_host_event(ExtensionHostEvent::CopyToClipboard(text));
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_clipboard_copy", f_clip)
        .map_err(|e| e.to_string())?;

    // __sf_show_notification(message, is_error, timeout_ms)
    let sh = Arc::clone(&shared);
    let f_notif = Function::new(ctx.clone(), move |message: String, is_error: bool, timeout_ms: f64| {
        if let Ok(mut s) = sh.lock() {
            let ext_id = s.ext_id.clone();
            s.emit_host_event(ExtensionHostEvent::ShowNotification {
                ext_id,
                message,
                is_error,
                timeout_ms: timeout_ms.clamp(1000.0, 15_000.0) as u64,
            });
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_show_notification", f_notif)
        .map_err(|e| e.to_string())?;

    // __sf_sync_ui(json)
    let sh = Arc::clone(&shared);
    let f_sync = Function::new(ctx.clone(), move |json: String| {
        let Ok(mut s) = sh.lock() else { return };
        if s.last_ui_json == json {
            return;
        }
        let Ok(payload) = serde_json::from_str::<JsUiPayload>(&json) else {
            return;
        };
        s.last_ui_json = json;
        let ext_id = s.ext_id.clone();
        s.topbar_buttons = payload
            .topbar_buttons
            .into_iter()
            .map(|b| UiTopbarButton {
                ext_id: ext_id.clone(),
                id: b.id,
                label: b.label,
                icon: b.icon,
                disabled: b.disabled,
                is_right: b.is_right,
                hidden: b.hidden,
            })
            .collect();
        s.playbar_buttons = payload
            .playbar_buttons
            .into_iter()
            .map(|b| UiPlaybarButton {
                ext_id: ext_id.clone(),
                id: b.id,
                label: b.label,
                icon: b.icon,
                disabled: b.disabled,
                active: b.active,
                is_widget: b.is_widget,
            })
            .collect();
        s.menu_items = payload
            .menu_items
            .into_iter()
            .map(|m| UiMenuItem {
                ext_id: ext_id.clone(),
                id: m.id,
                name: m.name,
                is_enabled: m.is_enabled,
                icon: m.icon,
            })
            .collect();
        s.menu_submenus = payload
            .menu_submenus
            .into_iter()
            .map(|sub| UiMenuSubMenu {
                ext_id: ext_id.clone(),
                id: sub.id,
                name: sub.name,
                icon: sub.icon,
                items: sub
                    .items
                    .into_iter()
                    .map(|m| UiMenuItem {
                        ext_id: ext_id.clone(),
                        id: m.id,
                        name: m.name,
                        is_enabled: m.is_enabled,
                        icon: m.icon,
                    })
                    .collect(),
            })
            .collect();
        s.context_items = payload
            .context_items
            .into_iter()
            .map(|c| UiContextMenuItem {
                ext_id: ext_id.clone(),
                id: c.id,
                name: c.name,
                icon: c.icon,
                disabled: c.disabled,
                uri_types: c.uri_types,
            })
            .collect();
        s.context_submenus = payload
            .context_submenus
            .into_iter()
            .map(|sub| UiContextMenuSubMenu {
                ext_id: ext_id.clone(),
                id: sub.id,
                name: sub.name,
                icon: sub.icon,
                disabled: sub.disabled,
                uri_types: sub.uri_types,
                items: sub
                    .items
                    .into_iter()
                    .map(|c| UiContextMenuItem {
                        ext_id: ext_id.clone(),
                        id: c.id,
                        name: c.name,
                        icon: c.icon,
                        disabled: c.disabled,
                        uri_types: c.uri_types,
                    })
                    .collect(),
            })
            .collect();
        s.settings_sections = payload
            .settings_sections
            .into_iter()
            .map(|sec| UiSettingsSection {
                ext_id: ext_id.clone(),
                settings_id: sec.settings_id,
                name: sec.name,
                fields: sec.fields,
            })
            .collect();
        s.shortcuts = payload.shortcuts;
        s.playbar_status_text = payload
            .playbar_status_text
            .map(|t| t.trim().chars().take(40).collect::<String>())
            .filter(|t| !t.is_empty());
        s.queue_header_badge = payload
            .queue_header_badge
            .map(|t| t.trim().chars().take(48).collect::<String>())
            .filter(|t| !t.is_empty());
        s.wants_progress_ticks = payload.wants_progress_ticks;
        s.record_productive_op();
        s.ui_dirty = true;
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_sync_ui", f_sync)
        .map_err(|e| e.to_string())?;

    // __sf_modal_display(json) & __sf_modal_hide()
    let sh = Arc::clone(&shared);
    let f_mdisp = Function::new(ctx.clone(), move |json: String| {
        if let Ok(payload) = serde_json::from_str::<JsModalPayload>(&json)
            && let Ok(mut s) = sh.lock()
        {
            s.modal_update = Some(Some(UiModalState {
                ext_id: s.ext_id.clone(),
                title: payload.title,
                body_text: payload.body_text,
                is_large: payload.is_large,
                widgets: payload.widgets,
            }));
            s.record_productive_op();
            s.ui_dirty = true;
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_modal_display", f_mdisp)
        .map_err(|e| e.to_string())?;

    let sh = Arc::clone(&shared);
    let f_mhide = Function::new(ctx.clone(), move || {
        if let Ok(mut s) = sh.lock() {
            s.modal_update = Some(None);
            s.ui_dirty = true;
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_modal_hide", f_mhide)
        .map_err(|e| e.to_string())?;

    // __sf_check_network(url) -> reason string
    let sh = Arc::clone(&shared);
    let f_net = Function::new(ctx.clone(), move |url: String| -> String {
        let policy = sh
            .lock()
            .map(|s| s.network_policy.clone())
            .unwrap_or(NetworkPolicy::DenyByDefault);
        match validate_network_url(&url, &policy) {
            NetworkDecision::Allowed => "allowed (outbound fetch transport disabled in Phase 0.1)".into(),
            NetworkDecision::Denied(reason) => reason,
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_check_network", f_net)
        .map_err(|e| e.to_string())?;

    // __sf_history_navigate(path)
    let sh = Arc::clone(&shared);
    let f_nav = Function::new(ctx.clone(), move |path: String| {
        if let Ok(mut s) = sh.lock() {
            let ev = match path.as_str() {
                "__back__" => ExtensionHostEvent::NavigateHistory(-1),
                "__forward__" => ExtensionHostEvent::NavigateHistory(1),
                _ => ExtensionHostEvent::Navigate(path),
            };
            s.emit_host_event(ev);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_history_navigate", f_nav)
        .map_err(|e| e.to_string())?;

    // __sf_cosmos_request(req_id, method, url, body_json) -> immediate status JSON or "" if dispatched async
    let sh = Arc::clone(&shared);
    let f_cosmos = Function::new(
        ctx.clone(),
        move |req_id: u64, method_str: String, url: String, body_json: String| -> String {
            let Some(method) = CosmosMethod::parse(&method_str) else {
                let err = CosmosError::new(
                    405,
                    "cosmos:method-not-allowed",
                    format!("Unsupported CosmosAsync HTTP method '{method_str}'"),
                );
                if let Ok(mut s) = sh.lock() {
                    s.push_diagnostic(&err.code, &err.message);
                }
                return serde_json::to_string(&err).unwrap_or_default();
            };

            let target = classify_cosmos_endpoint(method, &url);
            match &target {
                EndpointTarget::Denied {
                    status,
                    code,
                    reason,
                } => {
                    let err = CosmosError::new(*status, code.clone(), reason.clone());
                    if let Ok(mut s) = sh.lock() {
                        s.push_diagnostic(&err.code, &err.message);
                    }
                    return serde_json::to_string(&err).unwrap_or_default();
                }
                EndpointTarget::LocalQueueSnapshot => {
                    return "__LOCAL_QUEUE__".into();
                }
                EndpointTarget::SpotifyWebApi {
                    required_permission, ..
                }
                | EndpointTarget::ExternalHttps {
                    required_permission, ..
                } => {
                    let Ok(mut s) = sh.lock() else {
                        return serde_json::to_string(&CosmosError::new(
                            500,
                            "cosmos:lock",
                            "Host state unavailable",
                        ))
                        .unwrap_or_default();
                    };
                    let perm_key = required_permission.as_key();
                    if s.requested_permissions.insert(perm_key.clone()) {
                        s.ui_dirty = true;
                    }
                    let explicitly_denied = s.denied_permissions.contains(&perm_key);
                    let explicitly_granted = s.granted_permissions.contains(&perm_key);
                    let permitted = !explicitly_denied
                        && (explicitly_granted || required_permission.is_default_allowed());
                    if !permitted {
                        let err = CosmosError::permission_denied(required_permission, &url);
                        s.push_diagnostic(&err.code, &err.message);
                        return serde_json::to_string(&err).unwrap_or_default();
                    }
                    if let Err(err) = s.cosmos_gatekeeper.try_acquire(&s.ext_id) {
                        s.push_diagnostic(&err.code, &err.message);
                        return serde_json::to_string(&err).unwrap_or_default();
                    }

                    let granted_external_hosts: BTreeSet<String> = s
                        .granted_permissions
                        .iter()
                        .filter_map(|k| ExtensionPermission::parse_key(k))
                        .filter_map(|p| match p {
                            ExtensionPermission::ExternalHttps(h) => Some(h),
                            _ => None,
                        })
                        .collect();

                    let cancel = Arc::new(AtomicBool::new(false));
                    s.in_flight_cancels.insert(req_id, Arc::clone(&cancel));
                    s.record_productive_op();
                    let ext_id = s.ext_id.clone();
                    let cmd_tx = s.cmd_tx.clone();
                    let transport = Arc::clone(&s.cosmos_transport);
                    let gatekeeper = Arc::clone(&s.cosmos_gatekeeper);
                    let sh_bg = Arc::clone(&sh);
                    drop(s);

                    let validated = ValidatedCosmosRequest {
                        ext_id: ext_id.clone(),
                        method,
                        target,
                        body_json: (!body_json.is_empty()).then_some(body_json),
                        granted_external_hosts,
                    };

                    let _ = std::thread::Builder::new()
                        .name(format!("spotifast-cosmos-{req_id}"))
                        .spawn(move || {
                            let outcome = transport.execute(&validated, &cancel);
                            gatekeeper.release(&ext_id);
                            if let Ok(mut s) = sh_bg.lock() {
                                s.in_flight_cancels.remove(&req_id);
                                if let Err(ref err) = outcome {
                                    s.push_diagnostic(&err.code, &err.message);
                                }
                            }
                            let (ok, payload_json) = match outcome {
                                Ok(resp) => (
                                    true,
                                    serde_json::to_string(&resp).unwrap_or_else(|_| "{}".into()),
                                ),
                                Err(err) => (
                                    false,
                                    serde_json::to_string(&err).unwrap_or_else(|_| "{}".into()),
                                ),
                            };
                            let _ = cmd_tx.send(ExtensionCommand::CompleteAsyncRequest {
                                ext_id,
                                req_id,
                                ok,
                                payload_json,
                            });
                        });

                    String::new()
                }
            }
        },
    )
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_cosmos_request", f_cosmos)
        .map_err(|e| e.to_string())?;

    // __sf_cosmos_cancel(req_id)
    let sh = Arc::clone(&shared);
    let f_cosmos_cancel = Function::new(ctx.clone(), move |req_id: u64| {
        if let Ok(mut s) = sh.lock()
            && let Some(cancel) = s.in_flight_cancels.remove(&req_id)
        {
            cancel.store(true, Ordering::Release);
        }
    })
    .map_err(|e| e.to_string())?;
    globals
        .set("__sf_cosmos_cancel", f_cosmos_cancel)
        .map_err(|e| e.to_string())?;

    Ok(())
}

/// Main background loop for `spotifast-ext-host`.
pub(crate) fn run_host_loop(
    config: ExtensionConfig,
    cmd_tx: Sender<ExtensionCommand>,
    cmd_rx: Receiver<ExtensionCommand>,
    event_tx: Sender<ExtensionHostEvent>,
    snapshot_slot: Arc<RwLock<Arc<ExtensionUiSnapshot>>>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let storage = LocalStorageService::open(
        config.storage_path.clone(),
        config.limits.max_storage_bytes_per_ext,
        config.limits.max_storage_bytes_total,
    );
    let cosmos_transport: Arc<dyn CosmosTransport> = config
        .cosmos_transport
        .clone()
        .unwrap_or_else(|| Arc::new(LiveCosmosTransport::new(None)));
    let cosmos_gatekeeper = Arc::new(CosmosGatekeeper::new(
        config.limits.max_in_flight_requests_per_ext,
    ));
    let mut reg_cfg = ExtensionRegistryConfig::load(&config.registry_config_path);
    let sentinel_path = config
        .storage_path
        .parent()
        .map(|p| p.join("extensions_boot.sentinel"))
        .unwrap_or_else(|| PathBuf::from("extensions_boot.sentinel"));
    let mut safe_mode_reason: Option<String> = None;
    let mut crash_sentinel_triggered = false;
    if config.safe_mode_override {
        safe_mode_reason = Some("Started with --extensions-safe-mode".into());
    } else if sentinel_path.exists() {
        crash_sentinel_triggered = true;
        safe_mode_reason = Some(
            "Previous session terminated unexpectedly during extension startup; Safe Mode enabled automatically."
                .into(),
        );
        let _ = std::fs::remove_file(&sentinel_path);
    } else if reg_cfg.safe_mode {
        safe_mode_reason = Some("Safe Mode is enabled in Extensions Manager".into());
    }
    let mut effective_safe_mode =
        config.safe_mode_override || reg_cfg.safe_mode || crash_sentinel_triggered;

    let event_sent = Arc::new(AtomicBool::new(false));
    let mut extensions: Vec<ExtensionInstance> = Vec::new();
    let mut latest_player_snap: Option<crate::extensions::PlayerSnapshot> = None;
    let mut latest_player_json: Option<String> = None;
    let mut active_modal: Option<UiModalState> = None;
    let mut context_eval: Option<ContextMenuEvalCache> = None;
    let mut revision: u64 = 0;

    let discover_and_boot = |exts: &mut Vec<ExtensionInstance>,
                             reg: &ExtensionRegistryConfig,
                             safe_mode: bool,
                             player_json: Option<&str>| {
        exts.clear();
        let will_run_any = reg.global_enabled && !safe_mode;
        if will_run_any {
            if let Some(parent) = sentinel_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&sentinel_path, b"booting");
        }
        for path in discover_extension_files(&config.extensions_dir) {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("extension.js");
            let id = sanitize_extension_id(file_name);
            let enabled = will_run_any && !reg.disabled_ids.contains(&id);
            let granted = reg.granted_permissions.get(&id).cloned().unwrap_or_default();
            let denied = reg.denied_permissions.get(&id).cloned().unwrap_or_default();
            let mut inst = ExtensionInstance::new_placeholder(
                id,
                path,
                None,
                enabled,
                granted,
                denied,
                &config,
                storage.clone(),
                cmd_tx.clone(),
                Arc::clone(&cosmos_transport),
                Arc::clone(&cosmos_gatekeeper),
                event_tx.clone(),
                Arc::clone(&event_sent),
            );
            inst.boot(&config, player_json);
            exts.push(inst);
        }
        if will_run_any {
            let _ = std::fs::remove_file(&sentinel_path);
        }
    };

    let build_watcher = |enabled: bool| -> Option<RecommendedWatcher> {
        if !enabled {
            return None;
        }
        let dir = config.extensions_dir.clone();
        if !dir.exists() {
            return None;
        }
        let tx = cmd_tx.clone();
        let last_fire = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10)));
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            let relevant_kind = matches!(
                ev.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            );
            if !relevant_kind {
                return;
            }
            let touches_js = ev.paths.iter().any(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("js"))
            });
            if !touches_js {
                return;
            }
            if let Ok(mut last) = last_fire.lock() {
                if last.elapsed() < Duration::from_millis(300) {
                    return;
                }
                *last = Instant::now();
            }
            let _ = tx.send(ExtensionCommand::ReloadAll);
        })
        .ok()?;
        if watcher.watch(&dir, RecursiveMode::NonRecursive).is_err() {
            return None;
        }
        Some(watcher)
    };

    let mut _watcher = build_watcher(reg_cfg.hot_reload && reg_cfg.global_enabled && !effective_safe_mode);

    discover_and_boot(
        &mut extensions,
        &reg_cfg,
        effective_safe_mode,
        latest_player_json.as_deref(),
    );
    publish_snapshot(
        &config,
        &reg_cfg,
        effective_safe_mode,
        safe_mode_reason.as_deref(),
        &extensions,
        &mut active_modal,
        &context_eval,
        &mut revision,
        &snapshot_slot,
        &wake,
    );

    loop {
        // True zero-wakeup blocking when no extension timers are scheduled.
        let recv_res = match earliest_timer(&extensions) {
            Some(next_deadline) => {
                let wait = next_deadline.saturating_duration_since(Instant::now());
                cmd_rx.recv_timeout(wait)
            }
            None => cmd_rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };

        let mut force_snapshot = false;
        match recv_res {
            Ok(cmd) => {
                let is_state_cmd = matches!(
                    cmd,
                    ExtensionCommand::SetGlobalEnabled(_)
                        | ExtensionCommand::SetSafeMode(_)
                        | ExtensionCommand::SetAutoSuspend(_)
                        | ExtensionCommand::SetHotReload(_)
                        | ExtensionCommand::ResetExtension(_)
                        | ExtensionCommand::InstallLocalFile { .. }
                        | ExtensionCommand::ReloadAll
                );
                let prev_hot_reload = reg_cfg.hot_reload && reg_cfg.global_enabled && !effective_safe_mode;
                if handle_command(
                    cmd,
                    &config,
                    &storage,
                    &cmd_tx,
                    &cosmos_transport,
                    &cosmos_gatekeeper,
                    &event_tx,
                    &event_sent,
                    &mut reg_cfg,
                    &mut effective_safe_mode,
                    &mut safe_mode_reason,
                    &mut extensions,
                    &mut latest_player_snap,
                    &mut latest_player_json,
                    &mut active_modal,
                    &mut context_eval,
                    &discover_and_boot,
                ) {
                    break;
                }
                if is_state_cmd {
                    force_snapshot = true;
                }
                let next_hot_reload = reg_cfg.hot_reload && reg_cfg.global_enabled && !effective_safe_mode;
                if next_hot_reload != prev_hot_reload {
                    _watcher = build_watcher(next_hot_reload);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        // Fire due timers across all running extensions with adaptive DOM-poll backoff
        // and optional auto-suspension of incompatible polling scripts.
        let mut any_dirty = force_snapshot;
        let now = Instant::now();
        for ext in &mut extensions {
            if !matches!(ext.status, ExtensionStatus::Running) {
                continue;
            }
            let due_ids: Vec<u64> = {
                let Ok(mut s) = ext.shared.lock() else { continue };
                let mut due = Vec::new();
                let mut kept = Vec::with_capacity(s.timers.len());
                for mut t in s.timers.drain(..) {
                    if t.next_fire <= now {
                        due.push(t.id);
                        if let Some(base_iv) = t.interval {
                            let eff_iv = t.effective_interval.unwrap_or(base_iv);
                            t.next_fire = now + eff_iv;
                            kept.push(t);
                        }
                    } else {
                        kept.push(t);
                    }
                }
                s.timers = kept;
                due
            };
            for timer_id in due_ids {
                if let Ok(mut s) = ext.shared.lock() {
                    s.missing_probes_this_turn = 0;
                    s.productive_ops_this_turn = 0;
                    s.timer_fires = s.timer_fires.saturating_add(1);
                }
                if let Err(err) = ext.call_dispatch("fireTimer", (timer_id,), config.limits.max_sync_exec) {
                    ext.record_fault(err, config.limits.max_consecutive_faults);
                    any_dirty = true;
                    break;
                }
                let mut suspend_reason: Option<String> = None;
                if let Ok(mut s) = ext.shared.lock() {
                    if s.productive_ops_this_turn > 0 {
                        if s.redundant_dom_poll_streak > 0 {
                            s.redundant_dom_poll_streak = 0;
                            for t in &mut s.timers {
                                if t.backed_off {
                                    t.effective_interval = t.interval;
                                    t.backed_off = false;
                                }
                            }
                            s.ui_dirty = true;
                        }
                    } else if s.missing_probes_this_turn > 0 {
                        s.redundant_dom_poll_streak = s.redundant_dom_poll_streak.saturating_add(1);
                        let streak = s.redundant_dom_poll_streak;
                        if streak >= BACKOFF_STREAK_THRESHOLD {
                            let mut backoff_changed = false;
                            for t in &mut s.timers {
                                if let Some(base) = t.interval {
                                    let eff_ms = adaptive_backoff_ms(base.as_millis() as u64, streak);
                                    let eff = Duration::from_millis(eff_ms);
                                    if !t.backed_off || t.effective_interval != Some(eff) {
                                        t.effective_interval = Some(eff);
                                        t.next_fire = Instant::now() + eff;
                                        t.backed_off = true;
                                        backoff_changed = true;
                                    }
                                }
                            }
                            if backoff_changed {
                                s.ui_dirty = true;
                            }
                            if streak == BACKOFF_STREAK_THRESHOLD {
                                s.push_diagnostic(
                                    "scheduler:backoff",
                                    "Applied exponential backoff to redundant missing-DOM/API polling timer",
                                );
                            }
                        }
                        if streak >= AUTO_SUSPEND_STREAK_THRESHOLD
                            && reg_cfg.auto_suspend_incompatible
                            && !s.has_registered_surface()
                            && s.total_productive_ops == 0
                        {
                            s.timers.clear();
                            let reason = format!(
                                "Auto-suspended after {streak} consecutive redundant missing-DOM/API poll ticks with zero registered UI hooks"
                            );
                            s.push_diagnostic("scheduler:auto-suspended", &reason);
                            suspend_reason = Some(reason);
                        }
                    }
                }
                if let Some(reason) = suspend_reason {
                    ext.status = ExtensionStatus::SuspendedIncompatible(reason);
                    any_dirty = true;
                    break;
                }
            }
        }

        // Check if any extension mutated UI state, diagnostics, or modal
        for ext in &extensions {
            if let Ok(mut s) = ext.shared.lock()
                && s.ui_dirty
            {
                s.ui_dirty = false;
                any_dirty = true;
            }
        }

        if any_dirty {
            event_sent.store(false, Ordering::Release);
            publish_snapshot(
                &config,
                &reg_cfg,
                effective_safe_mode,
                safe_mode_reason.as_deref(),
                &extensions,
                &mut active_modal,
                &context_eval,
                &mut revision,
                &snapshot_slot,
                &wake,
            );
        } else if event_sent.swap(false, Ordering::AcqRel)
            && let Some(w) = &wake
        {
            w();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_command(
    cmd: ExtensionCommand,
    config: &ExtensionConfig,
    storage: &LocalStorageService,
    cmd_tx: &Sender<ExtensionCommand>,
    cosmos_transport: &Arc<dyn CosmosTransport>,
    cosmos_gatekeeper: &Arc<CosmosGatekeeper>,
    event_tx: &Sender<ExtensionHostEvent>,
    event_sent: &Arc<AtomicBool>,
    reg_cfg: &mut ExtensionRegistryConfig,
    effective_safe_mode: &mut bool,
    safe_mode_reason: &mut Option<String>,
    extensions: &mut Vec<ExtensionInstance>,
    latest_player_snap: &mut Option<crate::extensions::PlayerSnapshot>,
    latest_player_json: &mut Option<String>,
    active_modal: &mut Option<UiModalState>,
    context_eval: &mut Option<ContextMenuEvalCache>,
    discover_and_boot: &impl Fn(&mut Vec<ExtensionInstance>, &ExtensionRegistryConfig, bool, Option<&str>),
) -> bool {
    let limit = config.limits.max_sync_exec;
    let max_faults = config.limits.max_consecutive_faults;

    match cmd {
        ExtensionCommand::Shutdown => return true,
        ExtensionCommand::SyncPlayerState(snap) => {
            // Detect whether ONLY playback position ticked forward steadily (no track, pause,
            // volume, seek jump, shuffle, repeat, queue, like, page, or theme change).
            // `Spicetify.Player.getProgress()` already interpolates position in JS, so extensions
            // without an `onprogress` / `update` listener can skip redundant 2.5 Hz JSON parses!
            let progress_only = latest_player_snap.as_ref().is_some_and(|prev| {
                prev.track == snap.track
                    && prev.context_uri == snap.context_uri
                    && prev.is_paused == snap.is_paused
                    && prev.shuffle == snap.shuffle
                    && prev.repeat == snap.repeat
                    && prev.muted == snap.muted
                    && (prev.volume - snap.volume).abs() <= 0.005
                    && prev.next_tracks == snap.next_tracks
                    && prev.prev_tracks == snap.prev_tracks
                    && prev.liked_uris == snap.liked_uris
                    && prev.current_page_path == snap.current_page_path
                    && prev.theme_colors == snap.theme_colors
                    && snap.position_ms >= prev.position_ms
                    && snap.position_ms.saturating_sub(prev.position_ms) <= 2_500
            });
            *latest_player_snap = Some(snap.clone());
            if let Ok(json) = serde_json::to_string(&snap) {
                *latest_player_json = Some(json.clone());
                for ext in extensions.iter_mut() {
                    if !matches!(ext.status, ExtensionStatus::Running) {
                        continue;
                    }
                    if progress_only {
                        let wants_ticks = ext
                            .shared
                            .lock()
                            .is_ok_and(|s| s.wants_progress_ticks);
                        if !wants_ticks {
                            continue;
                        }
                    }
                    if let Err(err) = ext.call_dispatch("syncPlayerState", (json.clone(),), limit) {
                        ext.record_fault(err, max_faults);
                    }
                }
            }
        }
        ExtensionCommand::TriggerTopbar { ext_id, id } => {
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running | ExtensionStatus::Faulted(_))
                && let Err(err) = ext.call_dispatch("triggerTopbar", (id,), limit)
            {
                ext.record_fault(err, max_faults);
            }
        }
        ExtensionCommand::TriggerPlaybar { ext_id, id } => {
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running | ExtensionStatus::Faulted(_))
                && let Err(err) = ext.call_dispatch("triggerPlaybar", (id,), limit)
            {
                ext.record_fault(err, max_faults);
            }
        }
        ExtensionCommand::TriggerMenu { ext_id, id } => {
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running | ExtensionStatus::Faulted(_))
                && let Err(err) = ext.call_dispatch("triggerMenu", (id,), limit)
            {
                ext.record_fault(err, max_faults);
            }
        }
        ExtensionCommand::EvaluateContextMenu { uris, context_uri } => {
            let uris_json = serde_json::to_string(&uris).unwrap_or_else(|_| "[]".into());
            let ctx_str = context_uri.clone().unwrap_or_default();
            let mut visible = HashSet::new();
            for ext in extensions.iter_mut() {
                if !matches!(ext.status, ExtensionStatus::Running) {
                    continue;
                }
                match ext.call_dispatch(
                    "evaluateContextMenu",
                    (uris_json.clone(), ctx_str.clone()),
                    limit,
                ) {
                    Ok(Some(json_ids)) => {
                        if let Ok(ids) = serde_json::from_str::<Vec<u64>>(&json_ids) {
                            for id in ids {
                                visible.insert((ext.id.clone(), id));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(err) => ext.record_fault(err, max_faults),
                }
            }
            *context_eval = Some(ContextMenuEvalCache {
                uris,
                context_uri,
                visible,
            });
            for ext in extensions.iter() {
                if let Ok(mut s) = ext.shared.lock() {
                    s.ui_dirty = true;
                }
            }
        }
        ExtensionCommand::TriggerContextMenu {
            ext_id,
            id,
            uris,
            context_uri,
        } => {
            let uris_json = serde_json::to_string(&uris).unwrap_or_else(|_| "[]".into());
            let ctx_str = context_uri.unwrap_or_default();
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running)
                && let Err(err) = ext.call_dispatch("triggerContextMenu", (id, uris_json, ctx_str), limit)
            {
                ext.record_fault(err, max_faults);
            }
            // Invalidate cached shouldAdd because clicks can mutate state (e.g. Trashbin add/remove)
            *context_eval = None;
        }
        ExtensionCommand::TriggerShortcut(combo) => {
            let normalized = combo.to_ascii_lowercase();
            for ext in extensions.iter_mut() {
                if !matches!(ext.status, ExtensionStatus::Running) {
                    continue;
                }
                let has_combo = ext
                    .shared
                    .lock()
                    .map(|s| s.shortcuts.iter().any(|c| c == &normalized))
                    .unwrap_or(false);
                if has_combo
                    && let Err(err) = ext.call_dispatch("triggerShortcut", (normalized.clone(),), limit)
                {
                    ext.record_fault(err, max_faults);
                }
            }
        }
        ExtensionCommand::TriggerModalWidget {
            ext_id,
            node_id,
            kind,
            payload_json,
        } => {
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running)
                && let Err(err) =
                    ext.call_dispatch("triggerModalWidget", (node_id, kind, payload_json), limit)
            {
                ext.record_fault(err, max_faults);
            }
        }
        ExtensionCommand::CloseModal => {
            *active_modal = None;
            for ext in extensions.iter_mut() {
                if matches!(ext.status, ExtensionStatus::Running) {
                    let _ = ext.call_dispatch("closeModal", (), limit);
                }
                if let Ok(mut s) = ext.shared.lock() {
                    s.ui_dirty = true;
                }
            }
        }
        ExtensionCommand::SemanticDomClick(selector) => {
            for ext in extensions.iter_mut() {
                if matches!(ext.status, ExtensionStatus::Running)
                    && let Err(err) = ext.call_dispatch("semanticDomClick", (selector.clone(),), limit)
                {
                    ext.record_fault(err, max_faults);
                }
            }
        }
        ExtensionCommand::UpdateSettingField {
            ext_id,
            settings_id,
            field_id,
            value_json,
        } => {
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running)
                && let Err(err) = ext.call_dispatch(
                    "updateSettingField",
                    (settings_id, field_id, value_json),
                    limit,
                )
            {
                ext.record_fault(err, max_faults);
            }
        }
        ExtensionCommand::SetExtensionEnabled { ext_id, enabled } => {
            if enabled {
                reg_cfg.disabled_ids.remove(&ext_id);
            } else {
                reg_cfg.disabled_ids.insert(ext_id.clone());
            }
            reg_cfg.save_atomic(&config.registry_config_path);
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id) {
                ext.enabled = enabled;
                ext.boot(config, latest_player_json.as_deref());
            }
        }
        ExtensionCommand::SetPermission {
            ext_id,
            permission,
            granted,
        } => {
            if let Some(parsed) = ExtensionPermission::parse_key(&permission) {
                let key = parsed.as_key();
                if granted {
                    reg_cfg
                        .denied_permissions
                        .entry(ext_id.clone())
                        .or_default()
                        .remove(&key);
                    reg_cfg
                        .granted_permissions
                        .entry(ext_id.clone())
                        .or_default()
                        .insert(key.clone());
                } else {
                    reg_cfg
                        .granted_permissions
                        .entry(ext_id.clone())
                        .or_default()
                        .remove(&key);
                    reg_cfg
                        .denied_permissions
                        .entry(ext_id.clone())
                        .or_default()
                        .insert(key.clone());
                }
                reg_cfg.save_atomic(&config.registry_config_path);
                if let Some(ext) = extensions.iter().find(|e| e.id == ext_id)
                    && let Ok(mut s) = ext.shared.lock()
                {
                    if granted {
                        s.denied_permissions.remove(&key);
                        s.granted_permissions.insert(key);
                    } else {
                        s.granted_permissions.remove(&key);
                        s.denied_permissions.insert(key);
                    }
                    s.ui_dirty = true;
                }
            }
        }
        ExtensionCommand::SetGlobalEnabled(enabled) => {
            reg_cfg.global_enabled = enabled;
            reg_cfg.save_atomic(&config.registry_config_path);
            *active_modal = None;
            *context_eval = None;
            discover_and_boot(
                extensions,
                reg_cfg,
                *effective_safe_mode,
                latest_player_json.as_deref(),
            );
        }
        ExtensionCommand::SetSafeMode(enabled) => {
            reg_cfg.safe_mode = enabled;
            reg_cfg.save_atomic(&config.registry_config_path);
            *effective_safe_mode = enabled;
            *safe_mode_reason = if enabled {
                Some("Safe Mode is enabled in Extensions Manager".into())
            } else {
                None
            };
            *active_modal = None;
            *context_eval = None;
            discover_and_boot(
                extensions,
                reg_cfg,
                *effective_safe_mode,
                latest_player_json.as_deref(),
            );
        }
        ExtensionCommand::SetAutoSuspend(enabled) => {
            reg_cfg.auto_suspend_incompatible = enabled;
            reg_cfg.save_atomic(&config.registry_config_path);
        }
        ExtensionCommand::SetHotReload(enabled) => {
            reg_cfg.hot_reload = enabled;
            reg_cfg.save_atomic(&config.registry_config_path);
        }
        ExtensionCommand::ResetExtension(ext_id) => {
            reg_cfg.disabled_ids.remove(&ext_id);
            reg_cfg.save_atomic(&config.registry_config_path);
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id) {
                ext.enabled = reg_cfg.global_enabled && !*effective_safe_mode;
                ext.boot(config, latest_player_json.as_deref());
            }
        }
        ExtensionCommand::InstallLocalFile { source_path } => {
            match super::inspect_local_extension_file(&source_path) {
                Ok(preview) => {
                    if std::fs::create_dir_all(&config.extensions_dir).is_ok() {
                        let dest = config.extensions_dir.join(&preview.file_name);
                        let tmp = config.extensions_dir.join(format!("{}.tmp", preview.file_name));
                        if let Ok(bytes) = std::fs::read(&source_path)
                            && std::fs::write(&tmp, &bytes).is_ok()
                            && std::fs::rename(&tmp, &dest).is_ok()
                        {
                            reg_cfg.disabled_ids.remove(&preview.file_name);
                            reg_cfg.save_atomic(&config.registry_config_path);
                            *active_modal = None;
                            *context_eval = None;
                            discover_and_boot(
                                extensions,
                                reg_cfg,
                                *effective_safe_mode,
                                latest_player_json.as_deref(),
                            );
                            let _ = event_tx.send(ExtensionHostEvent::ShowNotification {
                                ext_id: preview.file_name.clone(),
                                message: format!("Installed extension: {}", preview.file_name),
                                is_error: false,
                                timeout_ms: 3500,
                            });
                            event_sent.store(true, Ordering::Release);
                        }
                    }
                }
                Err(err) => {
                    let _ = event_tx.send(ExtensionHostEvent::ShowNotification {
                        ext_id: "extensions-manager".into(),
                        message: format!("Extension install rejected: {err}"),
                        is_error: true,
                        timeout_ms: 4500,
                    });
                    event_sent.store(true, Ordering::Release);
                }
            }
        }
        ExtensionCommand::CompleteAsyncRequest {
            ext_id,
            req_id,
            ok,
            payload_json,
        } => {
            if let Some(ext) = extensions.iter_mut().find(|e| e.id == ext_id)
                && matches!(ext.status, ExtensionStatus::Running)
                && let Err(err) = ext.call_dispatch(
                    "resolveCosmosRequest",
                    (req_id, ok, payload_json),
                    limit,
                )
            {
                ext.record_fault(err, max_faults);
            }
        }
        ExtensionCommand::ReloadAll => {
            *active_modal = None;
            *context_eval = None;
            discover_and_boot(
                extensions,
                reg_cfg,
                *effective_safe_mode,
                latest_player_json.as_deref(),
            );
        }
        ExtensionCommand::LoadInline { ext_id, source } => {
            let id = sanitize_extension_id(&ext_id);
            extensions.retain(|e| e.id != id);
            let granted = reg_cfg.granted_permissions.get(&id).cloned().unwrap_or_default();
            let denied = reg_cfg.denied_permissions.get(&id).cloned().unwrap_or_default();
            let mut inst = ExtensionInstance::new_placeholder(
                id.clone(),
                PathBuf::from(format!("<inline:{id}>")),
                Some(source),
                true,
                granted,
                denied,
                config,
                storage.clone(),
                cmd_tx.clone(),
                Arc::clone(cosmos_transport),
                Arc::clone(cosmos_gatekeeper),
                event_tx.clone(),
                Arc::clone(event_sent),
            );
            inst.boot(config, latest_player_json.as_deref());
            extensions.push(inst);
        }
        ExtensionCommand::Flush(tx) => {
            let _ = tx.send(());
        }
    }
    false
}

fn earliest_timer(extensions: &[ExtensionInstance]) -> Option<Instant> {
    extensions
        .iter()
        .filter(|e| matches!(e.status, ExtensionStatus::Running))
        .filter_map(|e| {
            e.shared
                .lock()
                .ok()
                .and_then(|s| s.timers.iter().map(|t| t.next_fire).min())
        })
        .min()
}

#[allow(clippy::too_many_arguments)]
fn publish_snapshot(
    config: &ExtensionConfig,
    reg_cfg: &ExtensionRegistryConfig,
    effective_safe_mode: bool,
    safe_mode_reason: Option<&str>,
    extensions: &[ExtensionInstance],
    active_modal: &mut Option<UiModalState>,
    context_eval: &Option<ContextMenuEvalCache>,
    revision: &mut u64,
    slot: &Arc<RwLock<Arc<ExtensionUiSnapshot>>>,
    wake: &Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let mut topbar_buttons = Vec::new();
    let mut playbar_buttons = Vec::new();
    let mut menu_items = Vec::new();
    let mut menu_submenus = Vec::new();
    let mut context_items = Vec::new();
    let mut context_submenus = Vec::new();
    let mut settings_sections = Vec::new();
    let mut shortcuts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut playbar_status_text: Option<String> = None;
    let mut queue_header_badge: Option<String> = None;
    let mut descriptors = Vec::with_capacity(extensions.len());

    for ext in extensions {
        descriptors.push(ext.descriptor());
        if let Ok(mut s) = ext.shared.lock() {
            if let Some(modal_upd) = s.modal_update.take() {
                *active_modal = modal_upd;
            }
            if matches!(ext.status, ExtensionStatus::Running) {
                topbar_buttons.extend(s.topbar_buttons.clone());
                playbar_buttons.extend(s.playbar_buttons.clone());
                menu_items.extend(s.menu_items.clone());
                menu_submenus.extend(s.menu_submenus.clone());
                context_items.extend(s.context_items.clone());
                context_submenus.extend(s.context_submenus.clone());
                settings_sections.extend(s.settings_sections.clone());
                if playbar_status_text.is_none() && s.playbar_status_text.is_some() {
                    playbar_status_text = s.playbar_status_text.clone();
                }
                if queue_header_badge.is_none() && s.queue_header_badge.is_some() {
                    queue_header_badge = s.queue_header_badge.clone();
                }
                for combo in &s.shortcuts {
                    shortcuts
                        .entry(combo.clone())
                        .or_default()
                        .push(ext.id.clone());
                }
            }
        }
    }

    *revision = revision.saturating_add(1);
    let snap = Arc::new(ExtensionUiSnapshot {
        revision: *revision,
        extensions_dir: config.extensions_dir.clone(),
        global_enabled: reg_cfg.global_enabled,
        safe_mode: effective_safe_mode,
        safe_mode_reason: safe_mode_reason.map(str::to_string),
        auto_suspend_incompatible: reg_cfg.auto_suspend_incompatible,
        hot_reload: reg_cfg.hot_reload,
        extensions: descriptors,
        topbar_buttons,
        playbar_buttons,
        menu_items,
        menu_submenus,
        context_items,
        context_submenus,
        settings_sections,
        shortcuts,
        playbar_status_text,
        queue_header_badge,
        active_modal: active_modal.clone(),
        context_eval: context_eval.clone(),
    });
    if let Ok(mut guard) = slot.write() {
        *guard = snap;
    }
    if let Some(w) = wake {
        w();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{ArtistSnapshot, ExtensionManager, PlayerSnapshot, TrackSnapshot};

    struct TestTempDir(PathBuf);
    impl TestTempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "spotifast-ext-test-{}-{}-{}",
                std::process::id(),
                tag,
                id
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_manager(dir: &std::path::Path) -> ExtensionManager {
        let cfg = ExtensionConfig {
            extensions_dir: dir.join("extensions"),
            registry_config_path: dir.join("extensions.json"),
            storage_path: dir.join("extensions_storage.json"),
            locale: "en".into(),
            limits: ResourceLimits {
                max_memory_bytes: 4 * 1024 * 1024,
                max_stack_bytes: 256 * 1024,
                max_sync_exec: Duration::from_millis(80),
                ..Default::default()
            },
            network_policy: NetworkPolicy::DenyByDefault,
            safe_mode_override: false,
            cosmos_transport: None,
        };
        ExtensionManager::start(cfg, None)
    }

    fn sample_player(uri: &str, name: &str, explicit: bool, liked: bool) -> PlayerSnapshot {
        PlayerSnapshot {
            track: Some(TrackSnapshot {
                kind: "track".into(),
                uri: uri.into(),
                uid: "uid1".into(),
                name: name.into(),
                duration_ms: 210_000,
                album_name: "Fragments".into(),
                album_uri: "spotify:album:alb0".into(),
                artists: vec![ArtistSnapshot {
                    name: "Bonobo".into(),
                    uri: "spotify:artist:art0".into(),
                }],
                image_url: "https://example.invalid/cover.jpg".into(),
                is_explicit: explicit,
                is_local: false,
                is_liked: liked,
                is_video: false,
            }),
            context_uri: "spotify:playlist:pl1".into(),
            is_paused: false,
            position_ms: 42_000,
            volume: 0.75,
            muted: false,
            shuffle: true,
            repeat: 0,
            next_tracks: Vec::new(),
            ..Default::default()
        }
    }

    #[test]
    fn spicetify_uri_localstorage_player_and_ui_registration_work() {
        let tmp = TestTempDir::new("smoke");
        let mgr = test_manager(tmp.path());
        mgr.send(ExtensionCommand::SyncPlayerState(sample_player(
            "spotify:track:4iV5W9uYEdYUVa79Axb7Rh",
            "Rosewood",
            false,
            true,
        )));

        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "api-smoke.js".into(),
            source: r#"
                const u = Spicetify.URI.fromString("https://open.spotify.com/track/4iV5W9uYEdYUVa79Axb7Rh");
                if (!Spicetify.URI.isTrack(u) || u.toURI() !== "spotify:track:4iV5W9uYEdYUVa79Axb7Rh") {
                    throw new Error("URI parse mismatch: " + u.toURI());
                }
                const hex = Spicetify.URI.idToHex(u.id);
                if (Spicetify.URI.hexToId(hex) !== u.id) throw new Error("base62 roundtrip failed");

                Spicetify.LocalStorage.set("smoke_key", Spicetify.Player.formatTime(125000));
                if (localStorage.getItem("smoke_key") !== "2:05") throw new Error("LocalStorage mismatch");

                // Legacy .track and modern .item both populated
                if (Spicetify.Player.data.item.name !== "Rosewood" || Spicetify.Player.data.track.metadata.title !== "Rosewood") {
                    throw new Error("Player.data mismatch");
                }

                const btn = new Spicetify.Topbar.Button("Ping", "play", () => {
                    Spicetify.Player.seek(0.5);
                    Spicetify.showNotification("Seeked halfway!");
                });
                const menu = new Spicetify.Menu.Item("Toggle Me", false, (self) => {
                    self.setState(!self.isEnabled);
                });
                menu.register();

                const ctxItem = new Spicetify.ContextMenu.Item(
                    "Track Only",
                    (uris) => Spicetify.Platform.ClipboardAPI.copy(uris[0]),
                    (uris) => Spicetify.URI.isTrack(uris[0]),
                    "copy"
                );
                ctxItem.register();

                Spicetify.Player.addEventListener("songchange", (ev) => {
                    if (ev.data.item.metadata.is_explicit === "true") {
                        Spicetify.Player.next();
                    }
                });
            "#
            .into(),
        });
        assert!(mgr.flush(Duration::from_secs(2)));

        let snap = mgr.snapshot();
        assert_eq!(snap.extensions.len(), 1);
        assert_eq!(snap.extensions[0].status, ExtensionStatus::Running);
        assert_eq!(snap.topbar_buttons.len(), 1);
        assert_eq!(snap.menu_items.len(), 1);
        assert!(!snap.menu_items[0].is_enabled);
        assert_eq!(snap.context_items.len(), 1);
        assert_eq!(snap.context_items[0].uri_types, vec!["track"]);

        // Trigger topbar button -> seek(0.5 of 210_000 = 105_000) + notification
        mgr.send(ExtensionCommand::TriggerTopbar {
            ext_id: "api-smoke.js".into(),
            id: snap.topbar_buttons[0].id,
        });
        // Trigger menu item -> toggles is_enabled to true
        mgr.send(ExtensionCommand::TriggerMenu {
            ext_id: "api-smoke.js".into(),
            id: snap.menu_items[0].id,
        });
        // Trigger context menu -> copies URI to clipboard
        mgr.send(ExtensionCommand::TriggerContextMenu {
            ext_id: "api-smoke.js".into(),
            id: snap.context_items[0].id,
            uris: vec!["spotify:track:abc123".into()],
            context_uri: None,
        });
        // Trigger songchange with explicit track -> fires Player.next()
        mgr.send(ExtensionCommand::SyncPlayerState(sample_player(
            "spotify:track:explicit999",
            "Explicit Track",
            true,
            false,
        )));
        assert!(mgr.flush(Duration::from_secs(2)));

        let snap2 = mgr.snapshot();
        assert!(snap2.menu_items[0].is_enabled);
        let events = mgr.drain_events();
        assert!(events.contains(&ExtensionHostEvent::Seek(105_000)));
        assert!(events.contains(&ExtensionHostEvent::CopyToClipboard("spotify:track:abc123".into())));
        assert!(events.contains(&ExtensionHostEvent::Next));
        assert!(events.iter().any(|e| matches!(
            e,
            ExtensionHostEvent::ShowNotification { message, .. } if message == "Seeked halfway!"
        )));
    }

    #[test]
    fn sandbox_enforces_infinite_loop_timeout_memory_cap_stack_cap_and_isolation() {
        let tmp = TestTempDir::new("smoke");
        let mgr = test_manager(tmp.path());

        // Healthy sibling extension
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "healthy.js".into(),
            source: r#"
                new Spicetify.Topbar.Button("Healthy", "check", () => {
                    Spicetify.showNotification("Still alive!");
                });
            "#
            .into(),
        });

        // Infinite loop DoS extension (must be interrupted within ~80ms)
        let t0 = Instant::now();
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "infinite-loop.js".into(),
            source: "while (true) {}".into(),
        });

        // Memory bomb extension (must fail at 4 MiB hard cap and quarantine without crashing host)
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "oom-bomb.js".into(),
            source: r#"
                const chunks = [];
                for (let i = 0; i < 64; i++) {
                    chunks.push("A".repeat(1024 * 1024));
                }
            "#
            .into(),
        });

        // Stack overflow extension
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "stack-bomb.js".into(),
            source: "function boom() { return boom() + 1; } boom();".into(),
        });

        // Security probes: no OS/FS/shell/process globals, credential denial, network denial
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "security-probe.js".into(),
            source: r#"
                const forbidden = ["std", "os", "process", "require", "Deno", "Bun", "child_process", "fs", "__sf_log"];
                for (const name of forbidden) {
                    if (typeof globalThis[name] !== "undefined") {
                        throw new Error("Forbidden global leaked: " + name);
                    }
                }
                const tok = Spicetify.Platform.AuthorizationAPI._tokenProvider._token.accessToken;
                if (tok !== undefined) throw new Error("Token leaked!");
                fetch("https://127.0.0.1:8080/secret").catch(() => {});
            "#
            .into(),
        });

        assert!(mgr.flush(Duration::from_secs(3)));
        assert!(t0.elapsed() < Duration::from_secs(2), "infinite loop stalled host");

        let snap = mgr.snapshot();
        let by_id = |id: &str| snap.extensions.iter().find(|e| e.id == id).unwrap();

        assert_eq!(by_id("healthy.js").status, ExtensionStatus::Running);
        assert!(matches!(
            by_id("infinite-loop.js").status,
            ExtensionStatus::Faulted(_) | ExtensionStatus::Quarantined(_)
        ));
        assert!(matches!(
            by_id("oom-bomb.js").status,
            ExtensionStatus::Quarantined(_) | ExtensionStatus::Faulted(_)
        ));
        assert!(matches!(
            by_id("stack-bomb.js").status,
            ExtensionStatus::Faulted(_) | ExtensionStatus::Quarantined(_)
        ));
        assert_eq!(by_id("security-probe.js").status, ExtensionStatus::Running);
        assert!(by_id("security-probe.js")
            .diagnostics
            .iter()
            .any(|d| d.contains("security:credential-access-denied")));
        assert!(by_id("security-probe.js")
            .diagnostics
            .iter()
            .any(|d| d.contains("network_blocked")));

        // Verify healthy sibling still responds after hostile extensions failed
        let healthy_btn = snap
            .topbar_buttons
            .iter()
            .find(|b| b.ext_id == "healthy.js")
            .unwrap();
        mgr.send(ExtensionCommand::TriggerTopbar {
            ext_id: "healthy.js".into(),
            id: healthy_btn.id,
        });
        assert!(mgr.flush(Duration::from_secs(2)));
        assert!(mgr.drain_events().iter().any(|e| matches!(
            e,
            ExtensionHostEvent::ShowNotification { message, .. } if message == "Still alive!"
        )));
    }

    #[test]
    fn popup_modal_virtual_dom_forms_roundtrip_events() {
        let tmp = TestTempDir::new("smoke");
        let mgr = test_manager(tmp.path());
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "modal-form.js".into(),
            source: r#"
                const box = document.createElement("div");
                box.innerHTML = '<label>Enable feature</label><button class="switch"></button><button class="reset">Reset Now</button>';
                const sw = box.querySelector("button.switch");
                sw.onclick = () => {
                    Spicetify.LocalStorage.set("flag", "toggled");
                };
                const reset = box.querySelector("button.reset");
                reset.onclick = () => {
                    Spicetify.showNotification("Reset clicked!");
                };
                Spicetify.PopupModal.display({ title: "Settings", content: box });
            "#
            .into(),
        });
        assert!(mgr.flush(Duration::from_secs(2)));
        let snap = mgr.snapshot();
        let modal = snap.active_modal.as_ref().expect("modal should be active");
        assert_eq!(modal.title, "Settings");
        let reset_id = modal
            .widgets
            .iter()
            .find_map(|w| match w {
                VirtualFormWidget::Button { node_id, label, .. } if label == "Reset Now" => {
                    Some(*node_id)
                }
                _ => None,
            })
            .expect("Reset Now button serialized");

        mgr.send(ExtensionCommand::TriggerModalWidget {
            ext_id: "modal-form.js".into(),
            node_id: reset_id,
            kind: "click".into(),
            payload_json: "{}".into(),
        });
        assert!(mgr.flush(Duration::from_secs(2)));
        assert!(mgr.drain_events().iter().any(|e| matches!(
            e,
            ExtensionHostEvent::ShowNotification { message, .. } if message == "Reset clicked!"
        )));
    }

    #[test]
    fn cosmos_async_and_graphql_respect_permissions_and_resolve_asynchronously() {
        let dir = TestTempDir::new("cosmos-async");
        let mock = crate::extensions::cosmos::MockCosmosTransport::new(false);
        mock.add_json(
            crate::extensions::cosmos::CosmosMethod::Get,
            "/v1/tracks/abc123",
            r#"{"id":"abc123","name":"Mock Track","uri":"spotify:track:abc123"}"#,
        );
        mock.add_json(
            crate::extensions::cosmos::CosmosMethod::Get,
            "https://en.wikipedia.org/w/api.php?action=query",
            r#"{"query":{"pages":{"1":{"extract":"Hello Wiki"}}}}"#,
        );

        let cfg = ExtensionConfig {
            extensions_dir: dir.path().join("extensions"),
            registry_config_path: dir.path().join("extensions.json"),
            storage_path: dir.path().join("extensions_storage.json"),
            locale: "en".into(),
            limits: ResourceLimits::default(),
            network_policy: NetworkPolicy::DenyByDefault,
            safe_mode_override: false,
            cosmos_transport: Some(mock),
        };
        let mgr = ExtensionManager::start(cfg, None);

        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "cosmos-test.js".into(),
            source: r#"
                // 1. Default-deny external host before permission is granted
                Spicetify.CosmosAsync.get("https://en.wikipedia.org/w/api.php?action=query")
                    .then(() => Spicetify.LocalStorage.set("wiki_denied", "unexpected_ok"))
                    .catch((e) => Spicetify.LocalStorage.set("wiki_denied", e.code || String(e)));

                // 2. Allowlisted Spotify Web API read
                Spicetify.CosmosAsync.get("https://api.spotify.com/v1/tracks/abc123")
                    .then((data) => Spicetify.LocalStorage.set("track_name", data.name))
                    .catch((e) => Spicetify.LocalStorage.set("track_name", "err:" + e.code));

                // 3. Dev-mode restricted endpoint returns explicit error
                Spicetify.CosmosAsync.get("https://api.spotify.com/v1/audio-features/abc123")
                    .then(() => Spicetify.LocalStorage.set("audio_feat", "unexpected_ok"))
                    .catch((e) => Spicetify.LocalStorage.set("audio_feat", e.code || String(e)));

                // 4. Mediated GraphQL getTrack
                Spicetify.GraphQL.Request(Spicetify.GraphQL.Definitions.getTrack, { uri: "spotify:track:abc123" })
                    .then((res) => Spicetify.LocalStorage.set("gql_name", res.data.trackUnion.name))
                    .catch((e) => Spicetify.LocalStorage.set("gql_name", "err:" + (e.code || e)));

                // 5. Menu item to retry Wikipedia once user grants permission
                new Spicetify.Menu.Item("Fetch Wiki", false, () => {
                    Spicetify.CosmosAsync.get("https://en.wikipedia.org/w/api.php?action=query")
                        .then((d) => Spicetify.showNotification("WIKI:" + d.query.pages["1"].extract))
                        .catch((e) => Spicetify.showNotification("WIKI_ERR:" + e.code));
                }).register();
            "#
            .into(),
        });

        // Wait for async mock transport threads to settle (bounded poll for CI/parallel-test load)
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut storage = LocalStorageService::open(
            dir.path().join("extensions_storage.json"),
            512 * 1024,
            4 * 1024 * 1024,
        );
        while Instant::now() < deadline {
            assert!(mgr.flush(Duration::from_secs(2)));
            storage = LocalStorageService::open(
                dir.path().join("extensions_storage.json"),
                512 * 1024,
                4 * 1024 * 1024,
            );
            if storage.get("cosmos-test.js", "wiki_denied").is_some()
                && storage.get("cosmos-test.js", "track_name").is_some()
                && storage.get("cosmos-test.js", "audio_feat").is_some()
                && storage.get("cosmos-test.js", "gql_name").is_some()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            storage.get("cosmos-test.js", "wiki_denied").as_deref(),
            Some("security:permission-denied")
        );
        assert_eq!(
            storage.get("cosmos-test.js", "track_name").as_deref(),
            Some("Mock Track")
        );
        assert_eq!(
            storage.get("cosmos-test.js", "audio_feat").as_deref(),
            Some("compat:spotify-dev-mode-restricted")
        );
        assert_eq!(
            storage.get("cosmos-test.js", "gql_name").as_deref(),
            Some("Mock Track")
        );

        // Grant external host permission and trigger menu item
        mgr.send(ExtensionCommand::SetPermission {
            ext_id: "cosmos-test.js".into(),
            permission: ExtensionPermission::ExternalHttps("en.wikipedia.org".into()).as_key(),
            granted: true,
        });
        assert!(mgr.flush(Duration::from_secs(2)));
        let snap = mgr.snapshot();
        let menu_id = snap.menu_items[0].id;
        mgr.send(ExtensionCommand::TriggerMenu {
            ext_id: "cosmos-test.js".into(),
            id: menu_id,
        });

        let notif_deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_wiki = false;
        while Instant::now() < notif_deadline {
            assert!(mgr.flush(Duration::from_secs(2)));
            if mgr.drain_events().iter().any(|e| matches!(
                e,
                ExtensionHostEvent::ShowNotification { message, .. } if message == "WIKI:Hello Wiki"
            )) {
                saw_wiki = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_wiki, "expected WIKI:Hello Wiki notification");
    }

    #[test]
    fn settings_section_semantic_vdom_mutation_observer_and_missing_api_proxy_work() {
        let dir = TestTempDir::new("vdom-settings");
        let mgr = test_manager(dir.path());
        let mut p = sample_player("spotify:track:t1", "Song One", false, true);
        p.liked_uris = vec!["spotify:track:t1".into(), "spotify:track:t2".into()];
        p.current_page_path = "/queue".into();
        p.theme_colors.insert("--spice-accent".into(), "#1ed760".into());
        mgr.send(ExtensionCommand::SyncPlayerState(p));

        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "vdom-test.js".into(),
            source: r##"
                // 1. SettingsSection
                const sec = new Spicetify.SettingsSection("My Ext", "my-ext");
                sec.addToggle("auto", "Auto skip", true, (v) => {
                    Spicetify.LocalStorage.set("auto_cb", String(v));
                });
                sec.addInput("tag", "Tag", "init", (v) => {
                    Spicetify.LocalStorage.set("tag_cb", v);
                });
                sec.pushSettings();

                // 2. Semantic skip-back anchor click
                const skipBtn = document.querySelector('[data-testid="control-button-skip-back"]');
                skipBtn.addEventListener("click", () => {
                    Spicetify.LocalStorage.set("skip_back_clicked", "yes");
                });

                // 3. Semantic volume bar projection + MutationObserver
                const volBar = document.querySelector(".main-nowPlayingBar-volumeBar");
                let observed = 0;
                const obs = new MutationObserver((recs) => {
                    observed += recs.length;
                    Spicetify.LocalStorage.set("obs_count", String(observed));
                });
                obs.observe(volBar, { childList: true, subtree: true });
                const badge = document.createElement("span");
                badge.textContent = "75%";
                volBar.appendChild(badge);

                // 4. Queue remaining CSS variable projection
                document.documentElement.style.setProperty("--queue-remaining", '"12m left"');

                // 5. PopupModal with textarea + table + mounted DOM lookup
                const modalDiv = document.createElement("div");
                modalDiv.innerHTML = '<textarea id="note-box">hello</textarea><table><tr><th>Key</th><th>Val</th></tr><tr><td>BPM</td><td>124</td></tr></table><button id="save-btn">Save</button>';
                modalDiv.querySelector("#save-btn").onclick = () => {
                    const box = document.getElementById("note-box");
                    Spicetify.LocalStorage.set("saved_note", box ? box.value : "missing");
                };
                Spicetify.PopupModal.display({ title: "Note & Stats", content: modalDiv });

                // 6. Missing API diagnostic proxy + styleSheets palette + LibraryAPI.contains
                const _missing = Spicetify.React;
                const accent = document.styleSheets[0].cssRules[0].style.getPropertyValue("--spice-accent");
                Spicetify.LocalStorage.set("accent_hex", accent);
                Spicetify.Platform.LibraryAPI.contains("spotify:track:t2", "spotify:track:t9")
                    .then((res) => Spicetify.LocalStorage.set("lib_contains", JSON.stringify(res)));
            "##
            .into(),
        });
        assert!(mgr.flush(Duration::from_secs(2)));

        let snap = mgr.snapshot();
        assert_eq!(snap.settings_sections.len(), 1);
        assert_eq!(snap.settings_sections[0].name, "My Ext");
        assert_eq!(snap.playbar_status_text.as_deref(), Some("75%"));
        assert_eq!(snap.queue_header_badge.as_deref(), Some("12m left"));

        let ext_desc = snap.extensions.iter().find(|e| e.id == "vdom-test.js").unwrap();
        assert!(
            ext_desc.missing_apis.iter().any(|a| a == "Spicetify.React"),
            "missing_apis should record Spicetify.React, got {:?}",
            ext_desc.missing_apis
        );

        let modal = snap.active_modal.as_ref().expect("modal active");
        assert!(modal.widgets.iter().any(|w| matches!(w, VirtualFormWidget::TextInput { multiline: true, .. })));
        assert!(modal.widgets.iter().any(|w| matches!(w, VirtualFormWidget::Table { rows, .. } if rows.len() == 2)));
        let textarea_id = modal.widgets.iter().find_map(|w| match w {
            VirtualFormWidget::TextInput { node_id, multiline: true, .. } => Some(*node_id),
            _ => None,
        }).unwrap();
        let save_id = modal.widgets.iter().find_map(|w| match w {
            VirtualFormWidget::Button { node_id, label, .. } if label == "Save" => Some(*node_id),
            _ => None,
        }).unwrap();

        // Edit textarea, click Save, trigger SettingsSection toggle, and trigger semantic skip-back click
        mgr.send(ExtensionCommand::TriggerModalWidget {
            ext_id: "vdom-test.js".into(),
            node_id: textarea_id,
            kind: "value".into(),
            payload_json: r#"{"value":"updated note"}"#.into(),
        });
        mgr.send(ExtensionCommand::TriggerModalWidget {
            ext_id: "vdom-test.js".into(),
            node_id: save_id,
            kind: "click".into(),
            payload_json: "{}".into(),
        });
        mgr.send(ExtensionCommand::UpdateSettingField {
            ext_id: "vdom-test.js".into(),
            settings_id: "my-ext".into(),
            field_id: "auto".into(),
            value_json: "false".into(),
        });
        mgr.send(ExtensionCommand::SemanticDomClick("control-button-skip-back".into()));
        assert!(mgr.flush(Duration::from_secs(2)));

        let storage = LocalStorageService::open(
            dir.path().join("extensions_storage.json"),
            512 * 1024,
            4 * 1024 * 1024,
        );
        assert_eq!(storage.get("vdom-test.js", "saved_note").as_deref(), Some("updated note"));
        assert_eq!(storage.get("vdom-test.js", "auto_cb").as_deref(), Some("false"));
        assert_eq!(storage.get("vdom-test.js", "skip_back_clicked").as_deref(), Some("yes"));
        assert_eq!(storage.get("vdom-test.js", "obs_count").as_deref(), Some("1"));
        assert_eq!(storage.get("vdom-test.js", "accent_hex").as_deref(), Some("#1ed760"));
        assert_eq!(storage.get("vdom-test.js", "lib_contains").as_deref(), Some("[true,false]"));
    }

    #[test]
    fn adaptive_timer_backs_off_and_auto_suspends_missing_dom_pollers() {
        let dir = TestTempDir::new("adaptive-timer");
        let mgr = test_manager(dir.path());

        // 1. Incompatible DOM-poller using rapid 15ms setInterval with zero UI hooks
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "dom-poller.js".into(),
            source: r#"
                setInterval(() => {
                    document.querySelector(".nonexistent-spotify-react-widget");
                }, 15);
            "#
            .into(),
        });

        // 2. Legitimate timer that performs productive LocalStorage work (zero missing DOM probes)
        mgr.send(ExtensionCommand::LoadInline {
            ext_id: "legit-timer.js".into(),
            source: r#"
                let ticks = 0;
                setInterval(() => {
                    ticks++;
                    if (ticks <= 5) Spicetify.LocalStorage.set("ticks", String(ticks));
                }, 20);
            "#
            .into(),
        });

        // Wait long enough for dom-poller to hit backoff threshold (>= 4 ticks)
        let start = Instant::now();
        let mut backed_off = false;
        while start.elapsed() < Duration::from_secs(3) {
            let _ = mgr.flush(Duration::from_millis(200));
            let snap = mgr.snapshot();
            if let Some(d) = snap.extensions.iter().find(|e| e.id == "dom-poller.js")
                && (d.backed_off_timers > 0
                    || d.redundant_dom_poll_streak >= BACKOFF_STREAK_THRESHOLD
                    || matches!(d.status, ExtensionStatus::SuspendedIncompatible(_)))
            {
                backed_off = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(backed_off, "DOM poller should enter adaptive backoff");

        let snap = mgr.snapshot();
        let legit = snap.extensions.iter().find(|e| e.id == "legit-timer.js").unwrap();
        assert_eq!(legit.status, ExtensionStatus::Running);
        assert_eq!(legit.backed_off_timers, 0, "legitimate timer must not be backed off");
        assert_eq!(legit.redundant_dom_poll_streak, 0);
    }

    #[test]
    fn safe_mode_crash_sentinel_and_local_js_install_work() {
        let dir = TestTempDir::new("safe-mode-install");
        let ext_dir = dir.path().join("extensions");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("existing.js"),
            r#"Spicetify.LocalStorage.set("ran", "yes");"#,
        )
        .unwrap();

        // Simulate unclean crash during previous extension boot by leaving sentinel file
        std::fs::write(dir.path().join("extensions_boot.sentinel"), b"booting").unwrap();

        let mgr = test_manager(dir.path());
        assert!(mgr.flush(Duration::from_secs(2)));
        let snap = mgr.snapshot();
        assert!(snap.safe_mode, "pre-existing boot sentinel must trigger Safe Mode");
        assert!(snap.safe_mode_reason.is_some());
        let existing = snap.extensions.iter().find(|e| e.id == "existing.js").unwrap();
        assert_eq!(existing.status, ExtensionStatus::Disabled);
        assert_eq!(existing.memory_bytes, 0);

        // Exit Safe Mode -> existing.js boots and runs
        mgr.send(ExtensionCommand::SetSafeMode(false));
        assert!(mgr.flush(Duration::from_secs(2)));
        let snap2 = mgr.snapshot();
        assert!(!snap2.safe_mode);
        let existing2 = snap2.extensions.iter().find(|e| e.id == "existing.js").unwrap();
        assert_eq!(existing2.status, ExtensionStatus::Running);

        // Install a local .js file from outside extensions_dir
        let external_file = dir.path().join("custom_hello.js");
        std::fs::write(
            &external_file,
            "// @name Custom Hello\nnew Spicetify.Menu.Item('Hello Installed', false, () => {}).register();",
        )
        .unwrap();
        let preview = super::super::inspect_local_extension_file(&external_file).unwrap();
        assert_eq!(preview.file_name, "custom_hello.js");
        assert_eq!(preview.metadata.name, "Custom Hello");

        mgr.send(ExtensionCommand::InstallLocalFile {
            source_path: external_file,
        });
        assert!(mgr.flush(Duration::from_secs(2)));
        let snap3 = mgr.snapshot();
        assert!(
            snap3.extensions.iter().any(|e| e.id == "custom_hello.js" && e.status == ExtensionStatus::Running),
            "installed local .js should be copied and running: {:?}",
            snap3.extensions
        );
        assert!(snap3.menu_items.iter().any(|m| m.name == "Hello Installed"));
    }
}
